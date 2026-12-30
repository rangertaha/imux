//! The plugin's commands: each runs the imux program, its answer made a
//! nu value. `--session` (`-t`) names the session; left out, the one this
//! nu runs in (`IMUX_SESSION`), else 0, as imux's own commands take it.

use std::io::BufRead as _;
use std::process::Stdio;
use std::sync::mpsc::RecvTimeoutError;

use nu_plugin::{EngineInterface, EvaluatedCall, PluginCommand, SimplePluginCommand};
use nu_protocol::{
    Category, Example, LabeledError, ListStream, PipelineData, Signature, Span, SyntaxShape, Type,
    Value,
};

use crate::{Imux, json, program};

/// Every command the plugin gives nu.
pub(crate) fn all() -> Vec<Box<dyn PluginCommand<Plugin = Imux>>> {
    let mut commands: Vec<Box<dyn PluginCommand<Plugin = Imux>>> = SIMPLE
        .iter()
        .map(|command| Box::new(*command) as Box<dyn PluginCommand<Plugin = Imux>>)
        .collect();
    commands.push(Box::new(Sub));
    commands
}

/// A command whose answer is one value.
#[derive(Clone, Copy)]
struct Simple {
    name: &'static str,
    description: &'static str,
    signature: fn(Signature) -> Signature,
    examples: &'static [(&'static str, &'static str)],
    run: fn(&EvaluatedCall, &Value) -> Result<Value, LabeledError>,
}

impl SimplePluginCommand for Simple {
    type Plugin = Imux;

    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        self.description
    }

    fn signature(&self) -> Signature {
        (self.signature)(Signature::build(self.name).category(category()))
    }

    fn examples(&self) -> Vec<Example<'_>> {
        examples(self.examples)
    }

    fn run(
        &self,
        _: &Imux,
        engine: &EngineInterface,
        call: &EvaluatedCall,
        input: &Value,
    ) -> Result<Value, LabeledError> {
        // In nu's folder (`cd` since the plugin started): `imux open`'s
        // pane starts there, a relative --cwd is read from there.
        let folder = engine.get_current_dir().ok().map(std::path::PathBuf::from);
        program::in_folder(folder, || (self.run)(call, input))
    }
}

const SIMPLE: [Simple; 13] = [
    Simple {
        name: "imux sessions",
        description: "The imux sessions: running ones, and those saved that `imux new` restores.",
        signature: |s| s.input_output_type(Type::Nothing, Type::table()),
        examples: &[(
            "imux sessions | where state == running",
            "The sessions running",
        )],
        run: sessions,
    },
    Simple {
        name: "imux new",
        description: "Starts a session, detached (attach with `imux attach -t NAME`); its name.",
        signature: |s| {
            s.optional(
                "name",
                SyntaxShape::String,
                "Its name [default: the first free number]",
            )
            .rest(
                "command",
                SyntaxShape::String,
                "What its first pane runs; the shell when none",
            )
            .input_output_type(Type::Nothing, Type::String)
        },
        examples: &[(
            "imux new build cargo watch",
            "A session `build` running cargo watch",
        )],
        run: new,
    },
    Simple {
        name: "imux kill",
        description: "Ends a session and every program in it.",
        signature: |s| {
            session_flag(s)
                .switch(
                    "keep",
                    "Keep its layout, for `imux new` to bring back",
                    None,
                )
                .input_output_type(Type::Nothing, Type::Nothing)
        },
        examples: &[("imux kill -t build", "Ends session build")],
        run: kill,
    },
    Simple {
        name: "imux panes",
        description: "A session's panes: number, title, kind, its program's status.",
        signature: |s| session_flag(s).input_output_type(Type::Nothing, Type::table()),
        examples: &[(
            "imux panes | where status.exit_code? != null",
            "The panes whose program ended",
        )],
        run: panes,
    },
    Simple {
        name: "imux open",
        description: "Opens a terminal beside the focused pane, running a command (the shell when none); its pane number.",
        signature: |s| {
            session_flag(s)
                .rest(
                    "command",
                    SyntaxShape::String,
                    "The program and its arguments",
                )
                .named("cwd", SyntaxShape::Directory, "Where it starts", Some('c'))
                .switch("hold", "The pane stays when its program ends", None)
                .input_output_type(Type::Nothing, Type::Int)
        },
        examples: &[("imux open htop", "A pane running htop")],
        run: open,
    },
    Simple {
        name: "imux run",
        description: "Runs a line of imux's command line in a session: `split v`, `workspace 2`, `layout tabbed`.",
        signature: |s| {
            session_flag(s)
                .required("line", SyntaxShape::String, "The line")
                .input_output_type(Type::Nothing, Type::Nothing)
        },
        examples: &[("imux run 'layout tabbed'", "The focused container tabbed")],
        run: run_line,
    },
    Simple {
        name: "imux send",
        description: "Types text into a pane's program, as given (a newline runs a line): the text given, or what is piped in.",
        signature: |s| {
            session_flag(s)
                .optional(
                    "text",
                    SyntaxShape::String,
                    "The text [default: what is piped in]",
                )
                .named(
                    "pane",
                    SyntaxShape::Int,
                    "The pane [default: the focused one]",
                    Some('p'),
                )
                .switch("enter", "Press Enter after it", Some('e'))
                .input_output_types(vec![
                    (Type::Nothing, Type::Nothing),
                    (Type::String, Type::Nothing),
                ])
        },
        examples: &[
            (
                "imux send -p 2 -e 'cargo test'",
                "Runs cargo test in pane 2",
            ),
            (
                "open notes.txt | imux send",
                "Types a file into the focused pane",
            ),
        ],
        run: send,
    },
    Simple {
        name: "imux keys",
        description: "Presses keys in a pane by name: Enter, C-c, Ctrl+c, Up, F5, M-x.",
        signature: |s| {
            session_flag(s)
                .rest("keys", SyntaxShape::String, "The keys")
                .named(
                    "pane",
                    SyntaxShape::Int,
                    "The pane [default: the focused one]",
                    Some('p'),
                )
                .input_output_type(Type::Nothing, Type::Nothing)
        },
        examples: &[("imux keys -p 2 C-c", "Interrupts pane 2's program")],
        run: keys,
    },
    Simple {
        name: "imux read",
        description: "What a pane shows, as text, with lines of scrollback before it.",
        signature: |s| {
            session_flag(s)
                .named(
                    "pane",
                    SyntaxShape::Int,
                    "The pane [default: the focused one]",
                    Some('p'),
                )
                .named(
                    "scrollback",
                    SyntaxShape::Int,
                    "Lines of scrollback before the screen",
                    Some('S'),
                )
                .input_output_type(Type::Nothing, Type::String)
        },
        examples: &[(
            "imux read -p 2 -S 200 | lines | where $it =~ error",
            "Pane 2's lines that say error",
        )],
        run: read,
    },
    Simple {
        name: "imux focus",
        description: "Focuses a pane, showing its workspace.",
        signature: |s| {
            session_flag(s)
                .required("pane", SyntaxShape::Int, "The pane")
                .input_output_type(Type::Nothing, Type::Nothing)
        },
        examples: &[("imux focus 3", "Pane 3 focused")],
        run: focus,
    },
    Simple {
        name: "imux call",
        description: "Calls a method of the session's kernel (`imux api` lists them) with a record of parameters; its answer.",
        signature: |s| {
            session_flag(s)
                .required(
                    "method",
                    SyntaxShape::String,
                    "The method: pane.list, pane.read, a service's own",
                )
                .optional(
                    "params",
                    SyntaxShape::Record(nu_protocol::CollectionColumns::default()),
                    "Its parameters [default: what is piped in, else none]",
                )
                .input_output_types(vec![
                    (Type::Nothing, Type::Any),
                    (Type::record(), Type::Any),
                ])
        },
        examples: &[
            (
                "imux call pane.read {pane: 1, scrollback: 50}",
                "Pane 1's text, 50 lines of scrollback before it",
            ),
            (
                "{name: work} | imux call session.rename",
                "The session renamed work",
            ),
        ],
        run: call_method,
    },
    Simple {
        name: "imux pub",
        description: "Publishes a message under a topic, for the session's programs subscribed to it: text as it is, anything else as JSON.",
        signature: |s| {
            session_flag(s)
                .required("topic", SyntaxShape::String, "The topic: build.done, chat")
                .optional(
                    "message",
                    SyntaxShape::Any,
                    "The message [default: what is piped in]",
                )
                .input_output_type(Type::Any, Type::Nothing)
        },
        examples: &[(
            "imux pub build.done {crate: imux, ok: true}",
            "A record published under build.done",
        )],
        run: publish,
    },
    Simple {
        name: "imux notify",
        description: "Posts a notice: counted on the session's bar, and told to the desktop when no one is looking.",
        signature: |s| {
            session_flag(s)
                .required("text", SyntaxShape::String, "What it says")
                .named(
                    "level",
                    SyntaxShape::String,
                    "info, warn or error [default: info]",
                    Some('l'),
                )
                .named("title", SyntaxShape::String, "Its title", None)
                .named("pane", SyntaxShape::Int, "The pane it is about", Some('p'))
                .input_output_type(Type::Nothing, Type::Nothing)
        },
        examples: &[("imux notify -l warn 'disk almost full'", "A warning notice")],
        run: notify,
    },
];

/// The category nu lists the commands under.
fn category() -> Category {
    Category::Custom("imux".to_owned())
}

fn examples(given: &'static [(&'static str, &'static str)]) -> Vec<Example<'static>> {
    given
        .iter()
        .map(|(example, description)| Example {
            example,
            description,
            result: None,
        })
        .collect()
}

/// `--session` (`-t`) added to `signature`.
fn session_flag(signature: Signature) -> Signature {
    signature.named(
        "session",
        SyntaxShape::String,
        "The session [default: the one this runs in, else 0]",
        Some('t'),
    )
}

/// The imux arguments of a call's `--session`: `-t NAME`, or none.
fn session(call: &EvaluatedCall) -> Result<Vec<String>, LabeledError> {
    Ok(call
        .get_flag::<String>("session")?
        .map(|name| vec!["-t".to_owned(), name])
        .unwrap_or_default())
}

/// imux run with `args`, `input` on its stdin: what it printed, its
/// failure said at the command.
fn imux(
    call: &EvaluatedCall,
    args: &[String],
    input: Option<&str>,
) -> Result<String, LabeledError> {
    program::run(args, input).map_err(|why| failed(call, why))
}

/// [`imux`], its answer read as JSON and made a nu value.
fn imux_json(
    call: &EvaluatedCall,
    args: &[String],
    input: Option<&str>,
) -> Result<Value, LabeledError> {
    let answer = program::json(args, input).map_err(|why| failed(call, why))?;
    Ok(json::to_nu(answer, call.head))
}

fn failed(call: &EvaluatedCall, why: String) -> LabeledError {
    LabeledError::new(why).with_label("imux said so", call.head)
}

/// `words` as owned arguments.
fn args<const N: usize>(words: [&str; N]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// Kernel method `method` called with `params`.
fn kernel(
    call: &EvaluatedCall,
    method: &str,
    params: &serde_json::Value,
) -> Result<Value, LabeledError> {
    let mut words = args(["call"]);
    words.extend(session(call)?);
    // The parameters on stdin, never on a command line `ps` shows.
    words.extend([method.to_owned(), "-".to_owned()]);
    imux_json(call, &words, Some(&params.to_string()))
}

fn sessions(call: &EvaluatedCall, _: &Value) -> Result<Value, LabeledError> {
    imux_json(call, &args(["list", "--json"]), None)
}

fn new(call: &EvaluatedCall, _: &Value) -> Result<Value, LabeledError> {
    let name: Option<String> = call.opt(0)?;
    let command: Vec<String> = call.rest(1)?;
    let mut words = args(["new", "-d"]);
    if let Some(name) = &name {
        words.extend(["-s".to_owned(), name.clone()]);
    }
    if !command.is_empty() {
        words.push("--".to_owned());
        words.extend(command);
    }
    let before: Vec<String> = names(call)?;
    imux(call, &words, None)?;
    // Unnamed, it took the first free number: the session not there before.
    let started = name.or_else(|| {
        names(call)
            .ok()?
            .into_iter()
            .find(|name| !before.contains(name))
    });
    Ok(Value::string(started.unwrap_or_default(), call.head))
}

/// The names of the sessions running or saved.
fn names(call: &EvaluatedCall) -> Result<Vec<String>, LabeledError> {
    let listed = program::json(&args(["list", "--json"]), None).map_err(|why| failed(call, why))?;
    Ok(listed
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|session| session["name"].as_str().map(str::to_owned))
        .collect())
}

fn kill(call: &EvaluatedCall, _: &Value) -> Result<Value, LabeledError> {
    let mut words = args(["kill"]);
    words.extend(session(call)?);
    if call.has_flag("keep")? {
        words.push("--keep".to_owned());
    }
    imux(call, &words, None)?;
    Ok(Value::nothing(call.head))
}

fn panes(call: &EvaluatedCall, _: &Value) -> Result<Value, LabeledError> {
    let mut words = args(["panes", "--json"]);
    words.extend(session(call)?);
    imux_json(call, &words, None)
}

fn open(call: &EvaluatedCall, _: &Value) -> Result<Value, LabeledError> {
    let mut words = args(["open"]);
    words.extend(session(call)?);
    if let Some(cwd) = call.get_flag::<String>("cwd")? {
        words.extend(["--cwd".to_owned(), cwd]);
    }
    if call.has_flag("hold")? {
        words.push("--hold".to_owned());
    }
    let command: Vec<String> = call.rest(0)?;
    if !command.is_empty() {
        words.push("--".to_owned());
        words.extend(command);
    }
    let said = imux(call, &words, None)?;
    let pane = said.trim();
    pane.parse::<i64>()
        .map(|pane| Value::int(pane, call.head))
        .map_err(|_| failed(call, format!("imux said no pane number: {pane}")))
}

fn run_line(call: &EvaluatedCall, _: &Value) -> Result<Value, LabeledError> {
    let line: String = call.req(0)?;
    let mut words = args(["run"]);
    words.extend(session(call)?);
    words.extend(["--".to_owned(), line]);
    let said = imux(call, &words, None)?;
    let said = said.trim();
    Ok(if said.is_empty() {
        Value::nothing(call.head)
    } else {
        Value::string(said, call.head)
    })
}

/// Pane `--pane` as the parameter a kernel method takes, when given.
fn pane_param(
    call: &EvaluatedCall,
    params: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<(), LabeledError> {
    if let Some(pane) = call.get_flag::<i64>("pane")? {
        params.insert("pane".to_owned(), serde_json::Value::from(pane));
    }
    Ok(())
}

fn send(call: &EvaluatedCall, input: &Value) -> Result<Value, LabeledError> {
    let text = match call.opt::<String>(0)? {
        Some(text) => text,
        None => match input {
            Value::Nothing { .. } => {
                return Err(LabeledError::new("nothing to send")
                    .with_label("give the text, or pipe it in", call.head));
            }
            piped => piped.coerce_string()?,
        },
    };
    let enter = if call.has_flag("enter")? { "\r" } else { "" };
    let mut params = serde_json::Map::new();
    pane_param(call, &mut params)?;
    params.insert(
        "text".to_owned(),
        serde_json::Value::String(format!("{text}{enter}")),
    );
    kernel(call, "pane.type", &serde_json::Value::Object(params))?;
    Ok(Value::nothing(call.head))
}

fn keys(call: &EvaluatedCall, _: &Value) -> Result<Value, LabeledError> {
    let keys: Vec<String> = call.rest(0)?;
    if keys.is_empty() {
        return Ok(Value::nothing(call.head));
    }
    // With no pane named the focused one, as `send`'s is: `imux
    // send-keys` alone means the pane it runs in.
    let pane = match call.get_flag::<i64>("pane")? {
        Some(pane) => pane,
        None => kernel(call, "pane.read", &serde_json::json!({}))?
            .into_record()?
            .get("pane")
            .ok_or_else(|| failed(call, "imux said no pane".to_owned()))?
            .as_int()?,
    };
    let mut words = args(["send-keys"]);
    words.extend(session(call)?);
    words.extend(["-p".to_owned(), pane.to_string(), "--".to_owned()]);
    words.extend(keys);
    imux(call, &words, None)?;
    Ok(Value::nothing(call.head))
}

fn read(call: &EvaluatedCall, _: &Value) -> Result<Value, LabeledError> {
    let mut params = serde_json::Map::new();
    pane_param(call, &mut params)?;
    if let Some(back) = call.get_flag::<i64>("scrollback")? {
        params.insert("scrollback".to_owned(), serde_json::Value::from(back));
    }
    let read = kernel(call, "pane.read", &serde_json::Value::Object(params))?;
    read.into_record()?
        .remove("text")
        .ok_or_else(|| failed(call, "imux said no text".to_owned()))
}

fn focus(call: &EvaluatedCall, _: &Value) -> Result<Value, LabeledError> {
    let pane: i64 = call.req(0)?;
    kernel(call, "pane.focus", &serde_json::json!({ "pane": pane }))?;
    Ok(Value::nothing(call.head))
}

fn call_method(call: &EvaluatedCall, input: &Value) -> Result<Value, LabeledError> {
    let method: String = call.req(0)?;
    let params = match call.opt::<Value>(1)? {
        Some(params) => json::from_nu(&params)?,
        None if !matches!(input, Value::Nothing { .. }) => json::from_nu(input)?,
        None => serde_json::json!({}),
    };
    kernel(call, &method, &params)
}

fn publish(call: &EvaluatedCall, input: &Value) -> Result<Value, LabeledError> {
    let topic: String = call.req(0)?;
    let message = call.opt::<Value>(1)?.unwrap_or_else(|| input.clone());
    let mut words = args(["publish"]);
    words.extend(session(call)?);
    // As JSON, on one line of stdin: `imux publish` takes each line for
    // a message, so text sent as it is would go as one message a line.
    // A string goes as a JSON string, read back as the same text.
    words.push("--json".to_owned());
    let body = match &message {
        Value::String { val, .. } => serde_json::Value::String(val.clone()).to_string(),
        other => json::from_nu(other)?.to_string(),
    };
    words.push(topic);
    imux(call, &words, Some(&format!("{body}\n")))?;
    Ok(Value::nothing(call.head))
}

fn notify(call: &EvaluatedCall, _: &Value) -> Result<Value, LabeledError> {
    let text: String = call.req(0)?;
    let mut words = args(["notify"]);
    words.extend(session(call)?);
    for (flag, short) in [("level", "-l"), ("title", "--title")] {
        if let Some(value) = call.get_flag::<String>(flag)? {
            words.extend([short.to_owned(), value]);
        }
    }
    if let Some(pane) = call.get_flag::<i64>("pane")? {
        words.extend(["-p".to_owned(), pane.to_string()]);
    }
    words.extend(["--".to_owned(), text]);
    imux(call, &words, None)?;
    Ok(Value::nothing(call.head))
}

/// `imux sub`: a topic's messages as a stream of records, as they come.
struct Sub;

impl PluginCommand for Sub {
    type Plugin = Imux;

    fn name(&self) -> &str {
        "imux sub"
    }

    fn description(&self) -> &str {
        "The messages published under topics, as they come, a record each ({topic, data}): \
         `build.*`, `chat`, or `*` (the session's own events too: `pane.*`)."
    }

    fn signature(&self) -> Signature {
        session_flag(Signature::build(self.name()).category(category()))
            .rest("topics", SyntaxShape::String, "The topics")
            .named(
                "count",
                SyntaxShape::Int,
                "Stop after this many messages",
                Some('n'),
            )
            .input_output_type(Type::Nothing, Type::list(Type::record()))
    }

    fn examples(&self) -> Vec<Example<'_>> {
        examples(&[
            (
                "imux sub pane.failed | first",
                "Waits for a pane's command to fail",
            ),
            (
                "imux sub 'build.*' -n 3 | get data",
                "The next three build messages",
            ),
        ])
    }

    fn run(
        &self,
        _: &Imux,
        engine: &EngineInterface,
        call: &EvaluatedCall,
        _: PipelineData,
    ) -> Result<PipelineData, LabeledError> {
        let topics: Vec<String> = call.rest(0)?;
        if topics.is_empty() {
            return Err(LabeledError::new("no topics")
                .with_label("name one or more: build.*, chat, *", call.head));
        }
        let mut words = args(["subscribe", "--json"]);
        words.extend(session(call)?);
        if let Some(count) = call.get_flag::<i64>("count")? {
            words.extend(["-n".to_owned(), count.to_string()]);
        }
        words.extend(topics);
        let program = program::imux();
        let folder = engine.get_current_dir().ok().map(std::path::PathBuf::from);
        // Its stderr kept: a session not there (or any failure) is said
        // once the messages end, never an empty list.
        let mut child = program::in_folder(folder, program::command)
            .args(&words)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| failed(call, format!("{}: {err}", program.display())))?;
        let Some(out) = child.stdout.take() else {
            return Err(failed(call, "imux subscribe gave no output".to_owned()));
        };
        let (said, lines) = std::sync::mpsc::sync_channel(64);
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                if said.send(line).is_err() {
                    return;
                }
            }
        });
        let messages = Messages {
            lines,
            signals: engine.signals().clone(),
            child,
            span: call.head,
            ended: false,
        };
        Ok(PipelineData::list_stream(
            ListStream::new(messages, call.head, engine.signals().clone()),
            None,
        ))
    }
}

/// How often a Ctrl+C is looked for while no message comes.
const SIGNALS_EVERY: std::time::Duration = std::time::Duration::from_millis(200);

/// The messages `imux subscribe --json` prints, as nu records; its
/// program ended once they are no longer read (the stream dropped, a
/// `first` satisfied).
struct Messages {
    lines: std::sync::mpsc::Receiver<String>,
    /// Ctrl+C, looked for while no message comes.
    signals: nu_protocol::Signals,
    child: std::process::Child,
    span: Span,
    /// Whether its end was said.
    ended: bool,
}

impl Iterator for Messages {
    type Item = Value;

    fn next(&mut self) -> Option<Value> {
        loop {
            let line = match self.lines.recv_timeout(SIGNALS_EVERY) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) if self.signals.interrupted() => return None,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return self.end(),
            };
            if line.trim().is_empty() {
                continue;
            }
            return Some(match serde_json::from_str(&line) {
                Ok(message) => json::to_nu(message, self.span),
                Err(_) => Value::string(line, self.span),
            });
        }
    }
}

impl Messages {
    /// Its program's end, once: why it failed as an error value (what it
    /// said on stderr), nothing when it ended well.
    fn end(&mut self) -> Option<Value> {
        if std::mem::replace(&mut self.ended, true) {
            return None;
        }
        let status = self.child.wait().ok()?;
        if status.success() {
            return None;
        }
        let mut said = String::new();
        if let Some(mut err) = self.child.stderr.take() {
            let _ = std::io::Read::read_to_string(&mut err, &mut said);
        }
        let said = said.trim();
        let why = if said.is_empty() {
            format!("imux subscribe {status}")
        } else {
            said.strip_prefix("imux: ").unwrap_or(said).to_owned()
        };
        Some(Value::error(
            LabeledError::new(why)
                .with_label("imux subscribe", self.span)
                .into(),
            self.span,
        ))
    }
}

impl Drop for Messages {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
