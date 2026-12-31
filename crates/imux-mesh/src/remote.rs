//! What runs from a shell: `imux mesh run`, a command on another node as
//! ssh runs one, `imux mesh stream` and `imux mesh channel`. Each reaches
//! the mesh through its session's node, at its door ([`crate::door`]),
//! over the connections that node holds; only when no session's node of
//! this machine's key answers there, as a node of its own for the while
//! (listening on nothing, leaving as it ends).

use imux_kernel::Role;
use std::path::PathBuf;
use std::time::Duration;

use crate::identity::Keypair;
use crate::node::OLDER;
use crate::stream::Stream;
use crate::wire;
use crate::{Ask, Audit, Config, Here, LEAVE_WAIT, Node};
use futures::{AsyncReadExt as _, AsyncWriteExt as _};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{mpsc, oneshot};

/// Bytes both ways: a stream between nodes, or one through a door.
pub(crate) use crate::files::Duplex;

/// A stream opened on another node, however it was reached.
pub(crate) type Pipe = Box<dyn Duplex>;

/// The key a command runs with.
pub(crate) enum RunKey {
    /// The node's.
    Node(Keypair),
    /// One made for this command, the node's on a token: no peer knows it,
    /// so only the session's node will do.
    StandIn(Keypair),
}

impl RunKey {
    pub(crate) fn key(self) -> Keypair {
        match self {
            Self::Node(key) | Self::StandIn(key) => key,
        }
    }

    pub(crate) fn id(&self) -> String {
        match self {
            Self::Node(key) | Self::StandIn(key) => key.public().to_peer_id().to_string(),
        }
    }

    const fn stands_in(&self) -> bool {
        matches!(self, Self::StandIn(_))
    }
}

/// How a shell command reaches the mesh.
pub(crate) struct Reach {
    /// This machine's key.
    pub(crate) key: RunKey,
    /// The mesh's configuration.
    pub(crate) path: PathBuf,
    /// Whether a session's node of this key may be used.
    pub(crate) door: bool,
    /// Whether the configuration was named: a session's node of another is
    /// not used, nor what the store keeps.
    pub(crate) named: bool,
    /// Whether the key was named: its own node reads the file at `path`.
    pub(crate) keyed: bool,
    /// The session whose node to use (none: any of this key's).
    pub(crate) session: Option<String>,
    /// The imux program: the store asked through it (the configuration,
    /// the doors).
    pub(crate) imux: PathBuf,
}

/// The way to the mesh a shell command took.
pub(crate) enum Link {
    /// A session's node, at its door.
    #[cfg(unix)]
    Door(crate::door::Knock),
    /// A node of its own.
    Own(mpsc::Sender<Ask>),
}

impl Link {
    /// Calls `method` on `node`.
    pub(crate) async fn call(
        &self,
        node: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        self.call_as(node, method, params, None).await
    }

    /// Calls `method` on `node` as a viewer: a look, which changes
    /// nothing there and is counted among its reads, not its acts.
    pub(crate) async fn look(
        &self,
        node: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        self.call_as(node, method, params, Some(Role::Viewer)).await
    }

    async fn call_as(
        &self,
        node: &str,
        method: &str,
        params: Value,
        role: Option<Role>,
    ) -> Result<Value, String> {
        match self {
            #[cfg(unix)]
            Self::Door(knock) => {
                let mut call = json!({ "node": node, "method": method, "params": params });
                if let Some(role) = role {
                    call["role"] = role.name().into();
                }
                knock
                    .ask(&json!({ "call": call }))
                    .await
                    .map(|(answer, _)| answer)
            }
            Self::Own(asks) => ask_call(asks, node, method, params, role).await,
        }
    }

    /// Opens a stream of `kind` on `node` ([`Ask::Open`]).
    pub(crate) async fn open(&self, node: &str, kind: &str, params: Value) -> Result<Pipe, String> {
        match self {
            #[cfg(unix)]
            Self::Door(knock) => {
                let (_, conn) = knock
                    .ask(&json!({ "open": { "node": node, "kind": kind, "params": params } }))
                    .await?;
                Ok(Box::new(
                    tokio_util::compat::TokioAsyncReadCompatExt::compat(conn),
                ))
            }
            Self::Own(asks) => Ok(Box::new(ask_open(asks, node, kind, params).await?)),
        }
    }
}

/// `work` with a way to the mesh: a session's node of this key when one
/// answers at its door, else a node of its own, which leaves as `work`
/// ends (its connections closed, so its peers count them gone at once).
fn linked<T, Work>(reach: Reach, work: impl FnOnce(Link) -> Work) -> Result<T, String>
where
    Work: Future<Output = Result<T, String>>,
{
    linked_as(reach, false, work)
}

/// [`linked`]; `joins` with an enrollment code, whose key `reach` holds.
fn linked_as<T, Work>(
    reach: Reach,
    joins: bool,
    work: impl FnOnce(Link) -> Work,
) -> Result<T, String>
where
    Work: Future<Output = Result<T, String>>,
{
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    // This key's node and the store's word on its doors, asked before
    // the runtime (a call through imux): doors only Unix has.
    #[cfg(unix)]
    let id = reach.key.id();
    #[cfg(unix)]
    let known = if reach.door && !reach.key.stands_in() {
        crate::stored::doors(&reach.imux, reach.session.as_deref(), &id)
    } else {
        Vec::new()
    };
    let config = if reach.door && !reach.named && !reach.keyed {
        crate::stored::command_config(&reach.imux, reach.session.as_deref(), &reach.path)
    } else {
        Config::load(&reach.path)
    };
    // The machine's revocations, for a node of its own: a peer revoked
    // here is barred from it as from the sessions' nodes.
    let trust = crate::stored::command_trust(&reach.imux, reach.session.as_deref());
    let done = runtime.block_on(async {
        #[cfg(unix)]
        if reach.door
            && let Some(knock) = crate::door::find(
                reach.session.as_deref(),
                (!reach.key.stands_in()).then_some(id.as_str()),
                known,
                reach.named.then_some(reach.path.as_path()),
            )
            .await
        {
            return work(Link::Door(knock)).await;
        }
        if reach.key.stands_in() {
            return Err(format!(
                "{}, and no session's node runs with it: imux mesh unlock",
                crate::tokenkey::ON_TOKEN
            ));
        }
        let config = config?.ok_or_else(|| {
            format!(
                "the mesh is off: none in the store, no {}",
                reach.path.display()
            )
        })?;
        let trust = trust.map_err(|err| format!("the revocations: {err}"))?;
        let asks = own(reach.key.key(), config, trust, joins).await?;
        let done = work(Link::Own(asks.clone())).await;
        let (reply, left) = oneshot::channel();
        if asks.send(Ask::Leave { reply }).await.is_ok() {
            let _ = tokio::time::timeout(2 * LEAVE_WAIT, left).await;
        }
        done
    });
    // A read of stdin (a blocking thread) may still wait: not waited for.
    runtime.shutdown_background();
    done
}

/// `mesh.invited` with `params` on `node`, as the invitation's throwaway
/// key `reach` holds ([`crate::invite`]): a node of its own, never a
/// session's.
pub(crate) fn invited(reach: Reach, node: &str, params: Value) -> Result<Value, String> {
    linked(reach, |link| async move {
        link.call(node, "mesh.invited", params).await
    })
}

/// Calls `mesh.enroll` on `node` (the issuer), as `reach`'s key (an
/// enrollment code's throwaway one).
pub(crate) fn enrolled(reach: Reach, node: &str, params: Value) -> Result<Value, String> {
    linked_as(reach, true, |link| async move {
        link.call(node, "mesh.enroll", params).await
    })
}

/// A node of its own, with `key`, for the peers in `config`, listening on
/// nothing, holding the machine's revocations `trust`: none of those
/// peers reached.
async fn own(
    key: Keypair,
    mut config: Config,
    trust: crate::trust::Trust,
    joins: bool,
) -> Result<mpsc::Sender<Ask>, String> {
    config.joins = joins;
    config.listen.clear();
    config.relay = false;
    let (local, told) = mpsc::channel(1);
    tokio::spawn(no_session(told));
    let here = Here {
        trust,
        ..Here::default()
    };
    Ok(Node::start(config, key, here, local, Audit::open(None)?)
        .await?
        .asks)
}

/// What a node of its own tells its session, with none to tell: a call
/// for one (a peer's) refused, the rest let go, never counted as dropped
/// by a session not keeping up. Ends as the node does.
async fn no_session(mut told: mpsc::Receiver<crate::Local>) {
    while let Some(said) = told.recv().await {
        if let crate::Local::Call { method, reply, .. } = said {
            let _ = reply.send(Err(format!("{method}: no session on this node")));
        }
    }
}

/// Calls `method` on `node`, through the node `asks` reaches.
pub(crate) async fn ask_call(
    asks: &mpsc::Sender<Ask>,
    node: &str,
    method: &str,
    params: Value,
    role: Option<Role>,
) -> Result<Value, String> {
    let (reply, answer) = oneshot::channel();
    let ask = Ask::Call {
        node: node.to_owned(),
        method: method.to_owned(),
        params,
        role,
        reply,
    };
    asks.send(ask)
        .await
        .map_err(|_| "the node stopped".to_owned())?;
    answer.await.map_err(|_| "the node stopped".to_owned())?
}

/// Opens a stream of `kind` on `node` ([`Ask::Open`]), through the node
/// `asks` reaches.
pub(crate) async fn ask_open(
    asks: &mpsc::Sender<Ask>,
    node: &str,
    kind: &str,
    params: Value,
) -> Result<Stream, String> {
    let (reply, opened) = oneshot::channel();
    let ask = Ask::Open {
        node: node.to_owned(),
        kind: kind.to_owned(),
        params,
        reply,
    };
    asks.send(ask)
        .await
        .map_err(|_| "the node stopped".to_owned())?;
    opened.await.map_err(|_| "the node stopped".to_owned())?
}

/// `imux mesh channel`: stdin and stdout to a channel of `topics` on
/// `node`, as JSON lines (`{"topic", "data"}`), until either ends.
pub(crate) fn channel(reach: Reach, node: &str, topics: &[String]) -> Result<(), String> {
    linked(reach, |link| async move {
        let stream = link
            .open(node, "channel", json!({ "topics": topics }))
            .await?;
        let (mut reader, mut writer) = futures::AsyncReadExt::split(stream);
        let inbound = async {
            lines_in(&mut writer).await?;
            let _ = writer.close().await;
            Ok::<(), String>(())
        };
        let outbound = copy_out(&mut reader, None);
        // Stdin ended: what is still coming is read to its end.
        tokio::pin!(outbound);
        tokio::select! {
            ended = inbound => { ended?; outbound.await }
            ended = &mut outbound => ended,
        }
    })
}

/// `imux mesh stream`: stdin and stdout to stream `kind` of `pane` on
/// `node`.
pub(crate) fn stream(
    reach: Reach,
    node: &str,
    kind: &str,
    pane: Option<u64>,
) -> Result<(), String> {
    linked(reach, |link| async move {
        let mut stream = link.open(node, kind, json!({ "pane": pane })).await?;
        if matches!(kind, "input" | "gate") {
            copy_in(&mut stream).await?;
            stream.close().await.map_err(|err| err.to_string())?;
            // Gone only once the node has closed its side, the pane given
            // all of it: going at once could drop what the connection
            // still held, and the node reads at the peer's typing pace,
            // so no clock bounds the wait. It ends with the stream or its
            // connection however they end: then not all of it was taken.
            let said: wire::Response = wire::receive(&mut stream, wire::MOST_REQUEST)
                .await
                .map_err(|_| "it ended before all was taken".to_owned())?;
            if said.ok { Ok(()) } else { Err(said.result) }
        } else {
            copy_out(&mut stream, None).await
        }
    })
}

/// Stdin's lines to `to`, until stdin ends: one longer than a peer takes
/// is said and passed over, the rest go on.
async fn lines_in(to: &mut (impl futures::AsyncWrite + Unpin)) -> Result<(), String> {
    use tokio::io::AsyncBufReadExt as _;
    let mut stdin = tokio::io::BufReader::new(tokio::io::stdin());
    let (mut line, mut skipping) = (Vec::new(), false);
    loop {
        let most = wire::MOST_LINE as u64 - line.len() as u64;
        let read = (&mut stdin)
            .take(most)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|err| err.to_string())?;
        let ended = line.last() == Some(&b'\n');
        if !ended && read > 0 && line.len() < wire::MOST_LINE {
            continue;
        }
        let long = !ended && line.len() >= wire::MOST_LINE;
        if long && !skipping {
            imux_kernel::complain!(
                "imux mesh: channel: a message past {} KiB is not sent",
                wire::MOST_LINE >> 10
            );
        }
        if !long && !skipping {
            to.write_all(&line).await.map_err(|err| err.to_string())?;
            to.flush().await.map_err(|err| err.to_string())?;
        }
        skipping = long;
        line.clear();
        if read == 0 {
            return Ok(());
        }
    }
}

/// Stdin to `to`, until stdin ends.
async fn copy_in(to: &mut (impl futures::AsyncWrite + Unpin)) -> Result<(), String> {
    let (mut stdin, mut buffer) = (tokio::io::stdin(), vec![0; 16 * 1024]);
    loop {
        let read = stdin
            .read(&mut buffer)
            .await
            .map_err(|err| err.to_string())?;
        if read == 0 {
            return Ok(());
        }
        to.write_all(&buffer[..read])
            .await
            .map_err(|err| err.to_string())?;
        to.flush().await.map_err(|err| err.to_string())?;
    }
}

/// `from` to stdout, until it ends: a terminal's output as its program
/// wrote it when `plain` ([`Unterminal`]).
async fn copy_out(
    from: &mut (impl futures::AsyncRead + Unpin),
    mut plain: Option<Unterminal>,
) -> Result<(), String> {
    let (mut stdout, mut buffer) = (tokio::io::stdout(), vec![0; 16 * 1024]);
    loop {
        let read = from
            .read(&mut buffer)
            .await
            .map_err(|err| err.to_string())?;
        if read == 0 {
            if let Some(plain) = &mut plain {
                let _ = stdout.write_all(plain.end()).await;
                let _ = stdout.flush().await;
            }
            return Ok(());
        }
        let undone;
        let bytes = match &mut plain {
            Some(plain) => {
                undone = plain.undo(&buffer[..read]);
                &undone[..]
            }
            None => &buffer[..read],
        };
        stdout
            .write_all(bytes)
            .await
            .map_err(|err| err.to_string())?;
        stdout.flush().await.map_err(|err| err.to_string())?;
    }
}

/// `spec` as `NODE:PATH`, when it names a node: a name before the first
/// `:` with no `/` or `\` in it (on Windows, a lone letter there is a
/// drive: `C:\x`).
fn node_path(spec: &str) -> Option<(&str, &str)> {
    let (node, path) = spec.split_once(':')?;
    let drive = cfg!(windows) && node.len() == 1 && node.bytes().all(|b| b.is_ascii_alphabetic());
    let named = !node.is_empty()
        && !drive
        && !node.contains(['/', '\\'])
        && !node.starts_with(['.', '~'])
        && !path.is_empty();
    named.then_some((node, path))
}

/// `imux cp`: files from `from` to `to`, one of them `NODE:PATH`; a
/// file there with other content replaced only when `force`. Pulled or
/// pushed, the side that receives asks for the chunks it lacks.
pub(crate) fn copy(
    reach: Reach,
    from: &str,
    to: &str,
    force: bool,
    also: &[String],
) -> Result<crate::files::Done, String> {
    let index: crate::files::Indexed = Some(std::sync::Arc::new(crate::files::StoreIndex::new(
        reach.imux.clone(),
        reach.session.clone(),
    )));
    let shown = Shown::new();
    let tally = shown.as_ref().map(Shown::tally);
    let copied = copying(reach, from, to, force, also, index, tally);
    if let Some(shown) = shown {
        shown.end(copied.is_ok());
    }
    copied
}

/// How long a forward waits after an accept fails before the next.
const ACCEPT_PAUSE: std::time::Duration = std::time::Duration::from_millis(100);

/// `imux forward`: `here` (a port or a socket) reaching `asked`'s
/// service through its node, each connection a stream of its own, until
/// Ctrl+C.
pub(crate) fn forward(
    reach: Reach,
    asked: &crate::forward::Asked,
    here: &crate::forward::Service,
) -> Result<(), String> {
    linked(reach, |link| async move {
        let listener = here.listen().await?;
        imux_kernel::complain!(
            "{} reaches {}:{} (Ctrl+C to stop)",
            listener.at(),
            asked.node,
            asked.service.said()
        );
        let one = |conn| forward_one(&link, asked, conn);
        tokio::select! {
            () = each(&listener, "imux forward", usize::MAX, one) => {}
            () = say_unknown(&link, "imux forward", &asked.node) => {}
        }
        Ok(())
    })
}

/// `imux mesh proxy`: a SOCKS5 proxy at `here` (a port or a socket) into
/// the mesh, each connection a forward of its own, until Ctrl+C.
pub(crate) fn proxy(
    reach: Reach,
    here: &crate::forward::Service,
    via: Option<&str>,
) -> Result<(), String> {
    linked(reach, |link| async move {
        let listener = here.listen().await?;
        imux_kernel::complain!(
            "SOCKS5 at {} reaches NODE.mesh:PORT{} (Ctrl+C to stop)",
            listener.at(),
            via.map(|via| format!(", and the rest through {via}"))
                .unwrap_or_default()
        );
        let one = |conn| proxy_one(&link, via, conn);
        let serving = each(
            &listener,
            "imux mesh proxy",
            crate::forward::socks::MOST,
            one,
        );
        match via {
            Some(via) => tokio::select! {
                () = serving => {}
                () = say_unknown(&link, "imux mesh proxy", via) => {}
            },
            None => serving.await,
        }
        Ok(())
    })
}

/// Says, as `name`, that no peer is called `node`, when none is: a
/// mistyped name shows before the first connection fails. Goes on
/// waiting, never an end: one may become known yet.
async fn say_unknown(link: &Link, name: &str, node: &str) {
    if let Err(why) = link.look(node, "mesh.peers", json!({})).await
        && why.contains("no such peer")
    {
        imux_kernel::complain!("{name}: {why}");
    }
    std::future::pending::<()>().await;
}

/// One connection to the proxy: where it asks to go, its stream opened on
/// that node, then bytes both ways until either side ends.
async fn proxy_one(link: &Link, via: Option<&str>, mut conn: crate::forward::Conn) {
    use crate::forward::socks::{self, Answer};
    let asked = match socks::asked(&mut conn, via).await {
        Ok(asked) => asked,
        Err(why) => {
            imux_kernel::complain!("imux mesh proxy: {why}");
            return;
        }
    };
    match link
        .open(&asked.node, "forward", asked.service.params())
        .await
    {
        Ok(pipe) => {
            if socks::answer(&mut conn, Answer::Open).await.is_ok() {
                crate::forward::pipe(pipe, conn, |_| {}).await;
            }
        }
        Err(why) => {
            imux_kernel::complain!("imux mesh proxy: {}: {why}", asked.node);
            let _ = socks::answer(&mut conn, Answer::Failed).await;
        }
    }
}

/// Runs `one` on each connection made to `listener`, `most` at once (more
/// wait to be accepted), until Ctrl+C, its pane closed (a hangup) or a
/// kill: ended as one, so a socket listened on here is removed.
async fn each<Work: Future<Output = ()>>(
    listener: &crate::forward::Listener,
    name: &str,
    most: usize,
    one: impl Fn(crate::forward::Conn) -> Work,
) {
    use futures::StreamExt as _;
    let mut going = futures::stream::FuturesUnordered::new();
    let stop = interrupted();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            accepted = listener.accept(), if going.len() < most => match accepted {
                Ok(conn) => going.push(one(conn)),
                // Out of files, say: told once a pause, never a spin.
                Err(err) => {
                    imux_kernel::complain!("{name}: {err}");
                    tokio::time::sleep(ACCEPT_PAUSE).await;
                }
            },
            Some(()) = going.next(), if !going.is_empty() => {}
            _ = &mut stop => return,
        }
    }
}

/// `imux forward -R`: where `asked` says on its node reaching `here` (a
/// port or a socket), until Ctrl+C or the node stops listening. One
/// stream asks the node to listen and stays open while it does: it says
/// the listener's id, then a byte for each connection that came there,
/// each taken by a stream of its own.
pub(crate) fn forward_back(
    reach: Reach,
    asked: &crate::forward::Asked,
    here: &crate::forward::Service,
) -> Result<(), String> {
    use futures::{AsyncReadExt as _, StreamExt as _};
    linked(reach, |link| async move {
        let params = asked.service.params();
        let mut listening = link.open(&asked.node, "forward.listen", params).await?;
        let mut id = [0; 8];
        listening
            .read_exact(&mut id)
            .await
            .map_err(|err| format!("{}: {err}", asked.node))?;
        let id = u64::from_be_bytes(id);
        imux_kernel::complain!(
            "{}:{} reaches {} here (Ctrl+C to stop)",
            asked.node,
            asked.service.said(),
            here.said()
        );
        let mut going = futures::stream::FuturesUnordered::new();
        // Ctrl+C, its pane closed (a hangup) or a kill: ended as one, so
        // a socket listened on here is removed.
        let stop = interrupted();
        tokio::pin!(stop);
        let mut came = [0; 1];
        loop {
            tokio::select! {
                read = listening.read(&mut came) => match read {
                    Ok(1) => going.push(take_one(&link, &asked.node, id, here)),
                    _ => return Err(format!("{}: stopped listening", asked.node)),
                },
                Some(()) = going.next(), if !going.is_empty() => {}
                _ = &mut stop => return Ok(()),
            }
        }
    })
}

/// A connection that came to the node's port, taken: its stream, then
/// the service here connected, then bytes both ways. Taken first, so one
/// the service here refuses is closed there, not left waiting.
async fn take_one(link: &Link, node: &str, id: u64, here: &crate::forward::Service) {
    let pipe = match link
        .open(node, "forward.take", json!({ "listener": id }))
        .await
    {
        Ok(pipe) => pipe,
        Err(why) => {
            imux_kernel::complain!("imux forward: {node}: {why}");
            return;
        }
    };
    match here.connect().await {
        Ok(conn) => crate::forward::pipe(pipe, conn, |_| {}).await,
        Err(why) => imux_kernel::complain!("imux forward: {why}"),
    }
}

/// One connection made here, forwarded: its stream opened on the node,
/// then bytes both ways until either side ends.
async fn forward_one(link: &Link, asked: &crate::forward::Asked, conn: crate::forward::Conn) {
    match link
        .open(&asked.node, "forward", asked.service.params())
        .await
    {
        Ok(pipe) => crate::forward::pipe(pipe, conn, |_| {}).await,
        Err(why) => imux_kernel::complain!("imux forward: {}: {why}", asked.node),
    }
}

/// How far a copy is, shown on the terminal: a line on stderr, and in an
/// imux pane its progress (OSC 9;4: the pane's bar, the progress list).
struct Shown {
    pane: bool,
}

impl Shown {
    /// None when stderr is no terminal: nothing shown.
    fn new() -> Option<Self> {
        use std::io::IsTerminal as _;
        std::io::stderr().is_terminal().then(|| Self {
            pane: std::env::var_os("IMUX").is_some(),
        })
    }

    /// The tally that shows it, at most five times a second.
    fn tally(&self) -> std::sync::Arc<crate::files::Tally> {
        let pane = self.pane;
        let began = std::time::Instant::now();
        let last = std::sync::Mutex::new(None::<std::time::Instant>);
        std::sync::Arc::new(crate::files::Tally::new(move |done, total| {
            use std::io::Write as _;
            let now = std::time::Instant::now();
            let mut last = last
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if last.is_some_and(|at| now.duration_since(at).as_millis() < 200) && done < total {
                return;
            }
            *last = Some(now);
            let percent = (done.saturating_mul(100))
                .checked_div(total)
                .unwrap_or(0)
                .min(100);
            let secs = began.elapsed().as_secs_f64().max(0.001);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                clippy::cast_precision_loss,
                reason = "a rate, shown"
            )]
            let rate = (done as f64 / secs) as u64;
            let mut line = format!(
                "\r\x1b[K{percent:>3}% {} of {} ({}/s)",
                crate::files::bytes(done),
                crate::files::bytes(total),
                crate::files::bytes(rate)
            );
            if pane {
                let _ =
                    std::fmt::Write::write_fmt(&mut line, format_args!("\x1b]9;4;1;{percent}\x07"));
            }
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(line.as_bytes());
            let _ = err.flush();
        }))
    }

    /// The line taken away, and the pane's progress ended (or failed).
    fn end(&self, ok: bool) {
        use std::io::Write as _;
        let mut line = "\r\x1b[K".to_owned();
        if self.pane {
            line.push_str(if ok {
                "\x1b]9;4;0;0\x07"
            } else {
                "\x1b]9;4;2;0\x07"
            });
        }
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(line.as_bytes());
        let _ = err.flush();
    }
}

/// [`copy`]'s work, its index and tally made.
fn copying(
    reach: Reach,
    from: &str,
    to: &str,
    force: bool,
    also: &[String],
    index: crate::files::Indexed,
    tally: crate::files::Tallied,
) -> Result<crate::files::Done, String> {
    match (node_path(from), node_path(to)) {
        (Some(_), Some(_)) => {
            Err("one side here: from one node to another, copy through this machine".to_owned())
        }
        (None, None) => Err("one side a node's: NODE:PATH".to_owned()),
        (Some((node, path)), None) => {
            let params = json!({ "op": "get", "path": path });
            let landing = crate::files::Landing {
                dest: PathBuf::from(to),
                force,
                most: None,
                index,
                tally,
            };
            linked(reach, |link| async move {
                let mut pipe = link.open(node, "file", params).await?;
                let mut others: crate::files::Others = Vec::new();
                for other in also {
                    match link.open(other, "file", json!({ "op": "chunks" })).await {
                        Ok(pipe) => others.push(Some(Box::new(pipe))),
                        Err(why) => imux_kernel::complain!("imux cp: {other}: {why} (not asked)"),
                    }
                }
                crate::files::receive_with(&mut pipe, landing, others).await
            })
        }
        (None, Some(_)) if !also.is_empty() => {
            Err("--from only when pulling: NODE:PATH first".to_owned())
        }
        (None, Some((node, path))) => {
            let root = std::fs::canonicalize(from).map_err(|err| format!("{from}: {err}"))?;
            // A link named is what it leads to, by the name given.
            let named = crate::files::name_of(from);
            let params = json!({ "op": "put", "path": path, "force": force });
            linked(reach, |link| async move {
                let mut pipe = link.open(node, "file", params).await?;
                crate::files::send_tree(&mut pipe, (root, named), index, tally).await
            })
        }
    }
}

/// `imux mesh run`: `command` in a pane of its own on `node` (in `cwd`),
/// its output here, stdin to it when `tty` (the terminal raw meanwhile):
/// its exit code. One stream ([`wire::RUN`]), the node doing every step;
/// a step at a time, call by call, on a node too old to take it.
pub(crate) fn run(
    reach: Reach,
    node: &str,
    cwd: Option<&str>,
    tty: bool,
    command: &[String],
) -> Result<i32, String> {
    linked(reach, |link| async move {
        // Its program started by this side's go, once the answer is here:
        // a run opened again, or this side gone first, starts nothing.
        let mut params = json!({ "command": command, "tty": tty, "start": "go" });
        if let Some(cwd) = cwd {
            params["cwd"] = cwd.into();
        }
        // This terminal's size, for a node no client shows (its layout's,
        // when one does); none when it is not known.
        if tty
            && let Ok(size) = crossterm::terminal::size()
            && let Some(size) = run_size(size)
        {
            params["size"] = size;
        }
        // Interrupted (a signal), the run ends here: its pane there closed
        // (a held one, on an older node, by this side alone), its code the
        // signal's, as a shell's.
        let interrupted = interrupted();
        tokio::pin!(interrupted);
        let opening = async {
            match link.open(node, "run", params.clone()).await {
                Ok(pipe) => Ok(Ran::Stream(pipe)),
                Err(why) if why.contains(OLDER) => {
                    let mut open = params.clone();
                    if let Some(open) = open.as_object_mut() {
                        open.remove("tty");
                        open.remove("start");
                    }
                    open["gate"] = true.into();
                    open["hold"] = true.into();
                    let opened = link.call(node, "pane.open", open).await?;
                    Ok(Ran::Steps(
                        opened["pane"]
                            .as_u64()
                            .ok_or("pane.open answered no pane")?,
                    ))
                }
                Err(why) => Err(why),
            }
        };
        tokio::pin!(opening);
        let ran = tokio::select! {
            ran = &mut opening => ran?,
            code = &mut interrupted => {
                // What was being opened, closed once it is: a pane held
                // there (an older node's) would stay, waiting at its gate.
                if let Ok(Ok(Ran::Steps(pane))) = tokio::time::timeout(OPEN_WAIT, opening).await {
                    let _ = link.call(node, "pane.close", json!({ "pane": pane })).await;
                }
                return Ok(code);
            }
        };
        let raw = tty && crossterm::terminal::enable_raw_mode().is_ok();
        let code = match ran {
            Ran::Stream(pipe) => tokio::select! {
                code = ran_in(node, pipe, tty) => code,
                code = &mut interrupted => Ok(code),
            },
            Ran::Steps(pane) => {
                let code = tokio::select! {
                    code = by_steps(&link, node, pane, tty) => code,
                    code = &mut interrupted => Ok(code),
                };
                let _ = link.call(node, "pane.close", json!({ "pane": pane })).await;
                code
            }
        };
        if raw {
            let _ = crossterm::terminal::disable_raw_mode();
        }
        code
    })
}

/// This terminal's size to `frames` ([`wire::SIZE`]) each time it changes,
/// for as long as the run goes: told by SIGWINCH, looked at twice a
/// second where there is none.
async fn sizes(frames: tokio::sync::mpsc::Sender<(u8, Vec<u8>)>) {
    #[cfg(unix)]
    let mut changed =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::window_change()).ok();
    let mut last = crossterm::terminal::size().ok();
    loop {
        #[cfg(unix)]
        match changed.as_mut() {
            Some(changed) => {
                if changed.recv().await.is_none() {
                    return;
                }
            }
            None => tokio::time::sleep(Duration::from_millis(500)).await,
        }
        #[cfg(not(unix))]
        tokio::time::sleep(Duration::from_millis(500)).await;
        let now = crossterm::terminal::size().ok();
        if now == last {
            continue;
        }
        last = now;
        let Some(size) = now.and_then(run_size) else {
            continue;
        };
        if frames
            .send((wire::SIZE, size.to_string().into_bytes()))
            .await
            .is_err()
        {
            return;
        }
    }
}

/// A terminal's size, `(cols, rows)`, as a run asks for it (`[rows,
/// cols]`, rows 1 to 1000, columns 2 to 1000, as a pane takes it): none
/// when it is not known (0).
fn run_size((cols, rows): (u16, u16)) -> Option<Value> {
    (cols > 0 && rows > 0).then(|| json!([rows.clamp(1, 1000), cols.clamp(2, 1000)]))
}

/// The code a run ends with when this process is told to stop (Ctrl+C,
/// a hangup, a kill but -9), as a shell's: 128 and the signal.
async fn interrupted() -> i32 {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut kinds = Vec::new();
        for (kind, code) in [
            (SignalKind::interrupt(), 130),
            (SignalKind::terminate(), 143),
            (SignalKind::hangup(), 129),
        ] {
            if let Ok(listening) = signal(kind) {
                kinds.push((listening, code));
            }
        }
        if kinds.is_empty() {
            return std::future::pending().await;
        }
        let heard = kinds.iter_mut().map(|(listening, code)| {
            let code = *code;
            Box::pin(async move {
                listening.recv().await;
                code
            })
        });
        futures::future::select_all(heard).await.0
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        130
    }
}

/// How a run went on: one stream, or a step at a time on pane `pane`.
enum Ran {
    Stream(Pipe),
    Steps(u64),
}

/// How long a run interrupted waits for the pane it was opening, to
/// close it.
const OPEN_WAIT: Duration = Duration::from_secs(5);

/// How long a run waits for a word from a node that keeps it alive
/// (an empty frame every [`crate::node::RUN_KEEPALIVE`], the first as it
/// starts) before it takes the node for gone: stopped, or its link lost
/// with nothing to say so (TCP, a relay).
const RUN_QUIET: Duration = crate::node::RUN_KEEPALIVE.saturating_mul(3);

/// A run's output as its program wrote it, with no terminal here to show
/// it: the far terminal's `\n` to `\r\n` undone (every `\n` came with a
/// `\r` before it, so each `\r\n` was a `\n`). A `\r` at the end of
/// a chunk is held for the next.
#[derive(Default)]
struct Unterminal {
    held: bool,
}

impl Unterminal {
    fn undo(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len() + 1);
        for &byte in bytes {
            if std::mem::take(&mut self.held) && byte != b'\n' {
                out.push(b'\r');
            }
            if byte == b'\r' {
                self.held = true;
            } else {
                out.push(byte);
            }
        }
        out
    }

    /// What is held, at the end.
    fn end(&mut self) -> &'static [u8] {
        if std::mem::take(&mut self.held) {
            b"\r"
        } else {
            b""
        }
    }
}

/// A run's frames from `pipe` to its exit: its output to stdout (as its
/// program wrote it, unless `tty`), stdin to it when `tty`.
async fn ran_in(node: &str, pipe: Pipe, tty: bool) -> Result<i32, String> {
    let (mut from, mut to) = futures::AsyncReadExt::split(pipe);
    // Its program started (a node that does not wait for this skips it).
    wire::send_frame(&mut to, wire::GO, &[])
        .await
        .map_err(|err| format!("{node}: {err}"))?;
    // This side stays open while it runs: its end is this one gone,
    // which closes the pane there. Its frames, typing and the terminal's
    // size as it changes, go by one writer.
    if tty {
        let (frames, mut sending) = tokio::sync::mpsc::channel::<(u8, Vec<u8>)>(16);
        tokio::spawn(async move {
            while let Some((tag, bytes)) = sending.recv().await {
                if wire::send_frame(&mut to, tag, &bytes).await.is_err() {
                    break;
                }
            }
            // Stdin ended: this side held open all the same.
            std::future::pending::<()>().await;
        });
        let typed = frames.clone();
        tokio::spawn(async move {
            let (mut stdin, mut buffer) = (tokio::io::stdin(), vec![0; 16 * 1024]);
            while let Ok(read) = stdin.read(&mut buffer).await {
                if read == 0
                    || typed
                        .send((wire::INPUT, buffer[..read].to_vec()))
                        .await
                        .is_err()
                {
                    break;
                }
            }
        });
        tokio::spawn(sizes(frames));
    }
    let mut stdout = tokio::io::stdout();
    let mut plain = (!tty).then(Unterminal::default);
    // Whether the node keeps the run alive (its first empty frame says
    // so; an older node never does): then one quiet too long is gone.
    let mut kept = false;
    loop {
        let next = wire::frame(&mut from);
        let said = if kept {
            tokio::time::timeout(RUN_QUIET, next).await.map_err(|_| {
                format!("{node}: no word from the node in {} s", RUN_QUIET.as_secs())
            })?
        } else {
            next.await
        };
        match said.map_err(|err| format!("{node}: {err}"))? {
            Some((wire::OUTPUT, bytes)) if bytes.is_empty() => kept = true,
            Some((wire::OUTPUT, bytes)) => {
                let bytes = match &mut plain {
                    Some(plain) => plain.undo(&bytes),
                    None => bytes,
                };
                stdout
                    .write_all(&bytes)
                    .await
                    .map_err(|err| err.to_string())?;
                stdout.flush().await.map_err(|err| err.to_string())?;
            }
            Some((wire::EXIT, bytes)) => {
                if let Some(plain) = &mut plain {
                    let _ = stdout.write_all(plain.end()).await;
                    let _ = stdout.flush().await;
                }
                let exit: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let code = exit["code"]
                    .as_i64()
                    .ok_or("the pane closed before its program ended")?;
                return Ok(i32::try_from(code).unwrap_or(1));
            }
            Some(_) => {}
            None => return Err(format!("{node}: the run ended before its program did")),
        }
    }
}

/// How long a step-at-a-time run's output is quiet, after its program's
/// exit, before its pane is closed (which ends its output).
const OUTPUT_QUIET_MS: u64 = 500;

/// The longest a step-at-a-time run's output is read after its exit.
const OUTPUT_DRAIN: Duration = Duration::from_secs(10);

/// A stream read, the time its bytes last came kept.
struct Heard<R> {
    inner: R,
    at_ms: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl<R: futures::AsyncRead + Unpin> futures::AsyncRead for Heard<R> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut [u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let polled = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
        if let std::task::Poll::Ready(Ok(read)) = &polled
            && *read > 0
        {
            self.at_ms
                .store(crate::node::now_ms(), std::sync::atomic::Ordering::Relaxed);
        }
        polled
    }
}

/// A run a step at a time, for a node that does not take one stream:
/// pane `pane`'s output read to its exit, after opening its gate.
async fn by_steps(link: &Link, node: &str, pane: u64, tty: bool) -> Result<i32, String> {
    let heard = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(crate::node::now_ms()));
    let mut output = Heard {
        inner: link.open(node, "output", json!({ "pane": pane })).await?,
        at_ms: std::sync::Arc::clone(&heard),
    };
    let events = link.open(node, "events", json!({ "pane": pane })).await?;
    // Both read there before the program starts: if they never are, an
    // error, not the gate opened on output nobody reads.
    let mut attached = false;
    for _ in 0..100 {
        let streams = link
            .look(node, "pane.streams", json!({ "pane": pane }))
            .await?;
        let reading = |name: &str| {
            streams["open"].as_array().is_some_and(|open| {
                open.iter().any(|stream| {
                    stream["stream"] == name && stream["readers"].as_u64().unwrap_or(0) > 0
                })
            })
        };
        if reading("output") && reading("events") {
            attached = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !attached {
        return Err(format!(
            "{node}: pane {pane}'s output was not read in time: not started"
        ));
    }
    let mut gate = link.open(node, "gate", json!({ "pane": pane })).await?;
    gate.write_all(b"go").await.map_err(|err| err.to_string())?;
    let _ = gate.close().await;
    if tty {
        let mut input = link.open(node, "input", json!({ "pane": pane })).await?;
        tokio::spawn(async move {
            let _ = copy_in(&mut input).await;
        });
    }
    // Its exit, from its events; the pane closed after it, which ends
    // its output once all of it is here.
    let (exited, code) = oneshot::channel();
    let mut events = futures::io::BufReader::new(events);
    let watched = async move {
        let mut text = Vec::new();
        while let Ok(Some(())) = wire::line(&mut events, &mut text).await {
            let said: Value = serde_json::from_slice(&text).unwrap_or(Value::Null);
            if said["event"] == "exit" {
                let _ = exited.send(said["code"].as_i64().unwrap_or(1));
                // Its output, on a slow link, may still be on its way:
                // the pane closed once none came for a while (at most
                // OUTPUT_DRAIN), never a fixed moment after its exit.
                let began = std::time::Instant::now();
                loop {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let quiet = crate::node::now_ms()
                        .saturating_sub(heard.load(std::sync::atomic::Ordering::Relaxed));
                    if quiet >= OUTPUT_QUIET_MS || began.elapsed() >= OUTPUT_DRAIN {
                        return;
                    }
                }
            }
        }
    };
    let closed = async {
        watched.await;
        let _ = link.call(node, "pane.close", json!({ "pane": pane })).await;
    };
    let plain = (!tty).then(Unterminal::default);
    let (read, ()) = futures::join!(copy_out(&mut output, plain), closed);
    read?;
    let code = code
        .await
        .map_err(|_| "the pane closed before its program ended")?;
    Ok(i32::try_from(code).unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_not_known_is_not_sent_and_one_too_large_is_cut() {
        assert_eq!(run_size((0, 0)), None);
        assert_eq!(run_size((80, 0)), None);
        assert_eq!(run_size((80, 24)), Some(json!([24, 80])));
        assert_eq!(run_size((1, 1)), Some(json!([1, 2])));
        assert_eq!(run_size((5000, 2000)), Some(json!([1000, 1000])));
    }

    #[test]
    fn a_terminal_s_line_ends_are_undone_byte_for_byte() {
        // What a program wrote, and its terminal's output of it (each
        // `\n` after a `\r`), cut anywhere.
        let wrote: &[u8] = b"one\ntwo\r\nthree\rfour\r\r\n\n\x1b[?1;2c\r";
        let shown: Vec<u8> = wrote
            .iter()
            .flat_map(|&byte| {
                if byte == b'\n' {
                    vec![b'\r', b'\n']
                } else {
                    vec![byte]
                }
            })
            .collect();
        for cut in 0..=shown.len() {
            let mut plain = Unterminal::default();
            let mut out = plain.undo(&shown[..cut]);
            out.extend(plain.undo(&shown[cut..]));
            out.extend_from_slice(plain.end());
            assert_eq!(out, wrote, "cut at {cut}");
        }
    }

    #[test]
    fn a_node_of_its_own_refuses_a_call_for_its_session_and_drops_nothing() -> Result<(), String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| err.to_string())?;
        let answer = runtime.block_on(async {
            let (local, told) = mpsc::channel(1);
            tokio::spawn(no_session(told));
            let (reply, answer) = oneshot::channel();
            let call = crate::Local::Call {
                method: "pane.open".to_owned(),
                params: json!({}),
                role: Role::Operator,
                reply,
            };
            let gone = |_| "no one took it".to_owned();
            local.send(call).await.map_err(gone)?;
            // Its queue taken as it comes: more never finds it full.
            for _ in 0..8 {
                local
                    .send(crate::Local::Audited(json!({})))
                    .await
                    .map_err(gone)?;
            }
            answer.await.map_err(|_| "no answer".to_owned())
        })?;
        assert_eq!(answer, Err("pane.open: no session on this node".to_owned()));
        Ok(())
    }

    #[test]
    fn a_node_of_its_own_never_reaches_a_peer_revoked_here() -> Result<(), String> {
        let bob = Keypair::generate_ed25519().public().to_peer_id();
        let config = Config::from_value(&json!({
            "peer": { "bob": { "id": bob.to_string(), "addr": ["/ip4/127.0.0.1/tcp/9"] } }
        }))?;
        let trust = crate::trust::Trust {
            revoked: std::collections::BTreeSet::from([bob]),
            revocations: Vec::new(),
            handovers: Vec::new(),
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|err| err.to_string())?;
        let called = runtime.block_on(async {
            let asks = own(Keypair::generate_ed25519(), config, trust, false).await?;
            let called = tokio::time::timeout(
                Duration::from_secs(5),
                ask_call(&asks, "bob", "pane.list", json!({}), None),
            )
            .await
            .map_err(|_| "no answer".to_owned());
            let (reply, _) = oneshot::channel();
            let _ = asks.send(Ask::Leave { reply }).await;
            Ok::<_, String>(called)
        })?;
        runtime.shutdown_background();
        match called {
            Ok(Err(err)) if err.contains("no such peer") => Ok(()),
            other => Err(format!("bob reached: {other:?}")),
        }
    }
}
