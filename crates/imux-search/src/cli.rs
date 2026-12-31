//! `imux search`: an extension finding what panes show by meaning, not
//! by the words alone ("the build broke" finds `error[E0308]: mismatched
//! types`).
//!
//! Each pane's screen and scrollback is cut into chunks of lines where
//! their content says (so a chunk is the same chunk when the scrollback
//! moves), and each chunk kept in memory, nowhere else, as its hash, its
//! embedding, its words hashed with how often each comes, and its lines
//! as last read (what a hit shows: a pane's scrollback at most, never
//! written down). A search ranks the chunks by
//! meaning (the embeddings) and by the words (BM25) and fuses the two
//! rankings by reciprocal rank: a chunk with the very words comes up
//! even when a model ranks it low, and one only like the query in
//! meaning must be near enough ([`NEAR`]). It shows each chunk's lines as
//! the pane shows them now: a chunk gone from the scrollback is gone from
//! the index.
//!
//! Embeddings come from a Model2Vec model run here (default
//! `minishlab/potion-base-8M`, fetched once into the Hugging Face cache,
//! or a local folder: `--model DIR`); `--model hash` uses hashed words
//! and no model at all. Nothing is sent anywhere.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::Parser;
use imux_kernel::client::{Session, imux_program};
use imux_kernel::{FromKernel, Role, ToKernel};
use serde_json::{Value, json};

/// The most hits a search answers with.
const MOST_HITS: usize = 200;

/// How often the panes that wrote are read again.
const EVERY: Duration = Duration::from_secs(3);

/// Lines of scrollback read with a pane's screen.
const SCROLLBACK: usize = 5000;

/// The most lines a chunk holds; it ends sooner where its content says.
const MOST: usize = 12;

/// The most of a query read, in bytes, and the most distinct words of
/// it ranked by: a search's work is the words times the chunks, so a
/// megabyte asked for never holds the index (and every other call).
const QUERY_BYTES: usize = 4096;
const QUERY_WORDS: usize = 64;

/// How near in meaning a chunk with none of the query's words must be
/// to be found at all (the cosine of their vectors).
const NEAR: f32 = 0.25;

/// BM25's saturation of a word's count, and its weight of a chunk's
/// length.
const K1: f32 = 1.2;
const B: f32 = 0.75;

/// Reciprocal rank fusion's constant: how much the first few places of
/// each ranking count above the rest.
const FUSE: f32 = 60.0;

/// Search what imux panes show by meaning, keeping only vectors
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// The session [default: the one this runs in, else 0]
    #[arg(short = 't', long = "target")]
    session: Option<String>,
    /// The Model2Vec model: a Hugging Face repo or a local folder; `hash`
    /// for hashed words and no model
    #[arg(long, default_value = "minishlab/potion-base-8M")]
    model: String,
    /// The imux program [default: beside this one, else imux on PATH]
    #[arg(long, env = "IMUX_BIN")]
    imux: Option<PathBuf>,
}

/// What turns text into vectors.
enum Embedder {
    /// A Model2Vec model.
    #[cfg(feature = "models")]
    Model(Box<model2vec_rs::model::StaticModel>),
    /// Hashed words and character trigrams, no model: lexical, offline.
    Hash,
}

/// The dimensions of a hashed vector.
const HASHED: usize = 256;

impl Embedder {
    /// `name`'s embedder: `hash`, or a Model2Vec model.
    fn load(name: &str) -> Result<Self, String> {
        if name == "hash" {
            return Ok(Self::Hash);
        }
        #[cfg(feature = "models")]
        return model2vec_rs::model::StaticModel::from_pretrained(name, None, Some(true), None)
            .map(|model| Self::Model(Box::new(model)))
            .map_err(|err| format!("model {name}: {err:#}"));
        #[cfg(not(feature = "models"))]
        Err(format!("model {name}: built without Model2Vec models"))
    }

    /// Each of `texts` as a vector of length one.
    fn embed(&self, texts: &[String]) -> Vec<Vec<f32>> {
        match self {
            #[cfg(feature = "models")]
            Self::Model(model) => model.encode(texts).into_iter().map(unit).collect(),
            Self::Hash => texts.iter().map(|text| unit(hashed(text))).collect(),
        }
    }
}

/// `text`'s words and their character trigrams, hashed into [`HASHED`]
/// dimensions with a sign each.
fn hashed(text: &str) -> Vec<f32> {
    let mut vector = vec![0.0; HASHED];
    let (mut chars, mut gram): (Vec<char>, String) = (Vec::new(), String::new());
    let mut add = |feature: &str, weight: f32| {
        let hash = hash_of(feature);
        #[expect(clippy::cast_possible_truncation, reason = "a bucket")]
        let at = (hash % HASHED as u64) as usize;
        vector[at] += if hash & (1 << 63) == 0 {
            weight
        } else {
            -weight
        };
    };
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        let word = word.to_lowercase();
        add(&word, 1.0);
        // Its trigrams, the word set off by spaces, each built in one
        // buffer: no string a trigram.
        chars.clear();
        chars.push(' ');
        chars.extend(word.chars());
        chars.push(' ');
        for window in chars.windows(3) {
            gram.clear();
            gram.extend(window);
            add(&gram, 0.3);
        }
    }
    vector
}

/// `vector` scaled to length one (as it is, when zero).
fn unit(mut vector: Vec<f32>) -> Vec<f32> {
    let length = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
    if length > 0.0 {
        for x in &mut vector {
            *x /= length;
        }
    }
    vector
}

fn hash_of(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// A chunk of a pane's lines: its hash, and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Chunk {
    hash: u64,
    text: String,
}

/// `text` cut into chunks of lines: one ends after a line whose own hash
/// says so (one in four) once it holds two, or at [`MOST`]; chunks with
/// nothing to read are left out. Cut by content, a chunk stays the same
/// when lines are added after it or dropped before it.
fn chunks(text: &str) -> Vec<Chunk> {
    let mut found = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    let mut end = |lines: &mut Vec<&str>| {
        let text = lines.join("\n");
        if text.chars().filter(|c| c.is_alphanumeric()).count() >= 3 {
            found.push(Chunk {
                hash: hash_of(&text),
                text,
            });
        }
        lines.clear();
    };
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        lines.push(line);
        if lines.len() >= MOST || (lines.len() >= 2 && hash_of(line).is_multiple_of(4)) {
            end(&mut lines);
        }
    }
    end(&mut lines);
    found
}

/// `text`'s words, lower case and hashed, with how often each comes.
fn terms(text: &str) -> HashMap<u64, u32> {
    let mut counts = HashMap::new();
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        *counts.entry(hash_of(&word.to_lowercase())).or_insert(0) += 1;
    }
    counts
}

/// What of query `text` is searched for: its first [`QUERY_BYTES`],
/// and of those its first [`QUERY_WORDS`] distinct words, hashed and
/// counted; and whether any was left out.
fn query_of(text: &str) -> (&str, HashMap<u64, u32>, bool) {
    let mut end = text.len().min(QUERY_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let kept = &text[..end];
    let mut cut = end < text.len();
    let mut counts: HashMap<u64, u32> = HashMap::new();
    for word in kept
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        let hash = hash_of(&word.to_lowercase());
        if counts.len() == QUERY_WORDS && !counts.contains_key(&hash) {
            cut = true;
            continue;
        }
        *counts.entry(hash).or_insert(0) += 1;
    }
    (kept, counts, cut)
}

/// A chunk as kept: its text, its vector, and its words hashed with
/// their counts.
struct Kept {
    /// Its lines, as the pane showed them when it was last read: a hit
    /// is shown from here, never by reading the pane again.
    text: String,
    vector: Vec<f32>,
    terms: HashMap<u64, u32>,
    /// Its words, counted.
    length: u32,
    /// Read off the alternate screen (vim, less): gone once that screen
    /// no longer shows it, never kept for the scrollback's sake.
    alternate: bool,
}

impl Kept {
    fn new(text: &str, vector: Vec<f32>) -> Self {
        let terms = terms(text);
        let length = terms.values().sum();
        Self {
            text: text.to_owned(),
            vector,
            terms,
            length,
            alternate: false,
        }
    }
}

/// A found chunk: its key, the fused score, whether it holds a word of
/// the query, and its cosine.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Ranked<K> {
    key: K,
    score: f32,
    words: bool,
    near: f32,
}

/// `kept` ranked for a query (its vector, its words hashed): by meaning
/// and by BM25 over the query's words, the two places fused by
/// reciprocal rank; a chunk with none of the words and not [`NEAR`] is
/// left out.
fn rank<K: Copy>(vector: &[f32], words: &HashMap<u64, u32>, kept: &[(K, &Kept)]) -> Vec<Ranked<K>> {
    #[expect(clippy::cast_precision_loss, reason = "counts as weights")]
    let count = kept.len() as f32;
    if kept.is_empty() {
        return Vec::new();
    }
    #[expect(clippy::cast_precision_loss, reason = "counts as weights")]
    let average = kept
        .iter()
        .map(|(_, chunk)| chunk.length as f32)
        .sum::<f32>()
        / count;
    let rarity: Vec<(u64, f32)> = words
        .keys()
        .map(|word| {
            #[expect(clippy::cast_precision_loss, reason = "counts as weights")]
            let holding = kept
                .iter()
                .filter(|(_, chunk)| chunk.terms.contains_key(word))
                .count() as f32;
            (
                *word,
                (1.0 + (count - holding + 0.5) / (holding + 0.5)).ln(),
            )
        })
        .collect();
    let scored: Vec<(f32, f32)> = kept
        .iter()
        .map(|(_, chunk)| {
            #[expect(clippy::cast_precision_loss, reason = "counts as weights")]
            let length = chunk.length as f32 / average.max(1.0);
            let bm25 = rarity
                .iter()
                .filter_map(|(word, rare)| {
                    #[expect(clippy::cast_precision_loss, reason = "counts as weights")]
                    let times = *chunk.terms.get(word)? as f32;
                    Some(rare * times * (K1 + 1.0) / (times + K1 * (1.0 - B + B * length)))
                })
                .sum::<f32>();
            let near = chunk.vector.iter().zip(vector).map(|(a, b)| a * b).sum();
            (bm25, near)
        })
        .collect();
    let places = |key: &dyn Fn(usize) -> Option<f32>| -> HashMap<usize, usize> {
        let mut order: Vec<(usize, f32)> = (0..kept.len())
            .filter_map(|at| Some((at, key(at)?)))
            .collect();
        order.sort_by(|a, b| b.1.total_cmp(&a.1));
        order
            .into_iter()
            .enumerate()
            .map(|(place, (at, _))| (at, place))
            .collect()
    };
    let by_words = places(&|at| Some(scored[at].0).filter(|bm25| *bm25 > 0.0));
    let by_meaning = places(&|at| {
        let (bm25, near) = scored[at];
        Some(near).filter(|near| *near >= NEAR || (bm25 > 0.0 && *near > 0.0))
    });
    #[expect(clippy::cast_precision_loss, reason = "places as weights")]
    let fused =
        |place: Option<&usize>| place.map_or(0.0, |place| 1.0 / (FUSE + 1.0 + *place as f32));
    let mut found: Vec<Ranked<K>> = (0..kept.len())
        .filter(|at| by_words.contains_key(at) || by_meaning.contains_key(at))
        .map(|at| Ranked {
            key: kept[at].0,
            score: fused(by_words.get(&at)) + fused(by_meaning.get(&at)),
            words: by_words.contains_key(&at),
            near: scored[at].1,
        })
        .collect();
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    found
}

/// A pane's chunks: each one's hash, vector and hashed words, never its
/// text.
#[derive(Default)]
struct Indexed {
    /// The bytes it had written and its screen's epoch (bumped as its
    /// scrollback is cleared, writing nothing) when it was last read.
    bytes: (u64, u64),
    chunks: HashMap<u64, Kept>,
}

impl Indexed {
    /// The pane as read now (`now`, its chunks; `alternate`, read off
    /// the alternate screen): its new chunks embedded by `embed` and
    /// kept, those gone forgotten. While a program has the alternate
    /// screen (vim, less, htop) the read holds that screen alone, not
    /// the scrollback, which is still there: what was read off the main
    /// screen stays, and only the alternate screen's own chunks come and
    /// go with it.
    fn update(
        &mut self,
        now: &[Chunk],
        alternate: bool,
        embed: impl FnOnce(&[String]) -> Vec<Vec<f32>>,
    ) {
        // Each new chunk once, though the pane shows it twice.
        let mut seen = HashSet::new();
        let new: Vec<&Chunk> = now
            .iter()
            .filter(|chunk| !self.chunks.contains_key(&chunk.hash) && seen.insert(chunk.hash))
            .collect();
        let texts: Vec<String> = new.iter().map(|chunk| chunk.text.clone()).collect();
        let vectors = embed(&texts);
        let keep: HashSet<u64> = now.iter().map(|chunk| chunk.hash).collect();
        self.chunks
            .retain(|hash, kept| (alternate && !kept.alternate) || keep.contains(hash));
        if !alternate {
            // Read off the main screen: its own now, whatever showed it
            // first.
            for kept in self.chunks.values_mut() {
                kept.alternate = false;
            }
        }
        for (chunk, vector) in new.into_iter().zip(vectors) {
            let mut kept = Kept::new(&chunk.text, vector);
            kept.alternate = alternate;
            self.chunks.insert(chunk.hash, kept);
        }
    }
}

/// The extension.
struct Search {
    session: Session,
    embedder: Embedder,
    panes: HashMap<u32, Indexed>,
    indexed_at: Instant,
    /// The model wanted, not had yet: hashed words meanwhile.
    wanted: Option<Wanted>,
}

/// A model that could not be loaded, tried again ([`MODEL_AGAIN`]): a
/// session begun with no network has it once there is one.
struct Wanted {
    model: String,
    tried: Instant,
    /// A try under way, on a thread of its own.
    loading: Option<std::sync::mpsc::Receiver<Result<Embedder, String>>>,
}

/// How long after a model could not be loaded it is tried again.
const MODEL_AGAIN: Duration = Duration::from_mins(5);

impl Search {
    /// The model wanted tried again when it is time, and once it is had,
    /// every chunk kept given its vector anew.
    fn want_model(&mut self) {
        let Some(wanted) = self.wanted.as_mut() else {
            return;
        };
        let Some(loading) = &wanted.loading else {
            if wanted.tried.elapsed() >= MODEL_AGAIN {
                let (send, loading) = std::sync::mpsc::channel();
                let model = wanted.model.clone();
                wanted.tried = Instant::now();
                let begun = std::thread::Builder::new()
                    .name("imux-search-model".to_owned())
                    .spawn(move || {
                        let _ = send.send(Embedder::load(&model));
                    });
                wanted.loading = begun.is_ok().then_some(loading);
            }
            return;
        };
        match loading.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Ok(Ok(embedder)) => {
                self.embedder = embedder;
                self.wanted = None;
                for pane in self.panes.values_mut() {
                    let (mut kept, mut texts) = (Vec::new(), Vec::new());
                    for chunk in pane.chunks.values_mut() {
                        texts.push(chunk.text.clone());
                        kept.push(chunk);
                    }
                    for (chunk, vector) in kept.into_iter().zip(self.embedder.embed(&texts)) {
                        chunk.vector = vector;
                    }
                }
            }
            Ok(Err(_)) | Err(_) => {
                wanted.loading = None;
                wanted.tried = Instant::now();
            }
        }
    }

    /// Reads again each pane that wrote since it was last read, embeds
    /// its new chunks and forgets those gone; forgets panes gone. It
    /// keeps each chunk's text, for a search to show without reading
    /// the pane again.
    fn index(&mut self) -> Result<(), String> {
        let metrics = self.session.call("session.metrics", json!({}))?;
        // A reply with no panes listed is no list: nothing is forgotten
        // for it (an empty list forgets every pane).
        let Some(listed) = metrics["panes"].as_array() else {
            return Ok(());
        };
        let mut alive = HashSet::new();
        for pane in listed {
            let (Some(number), Some(written)) = (
                pane["pane"].as_u64().and_then(|n| u32::try_from(n).ok()),
                pane["bytes_in"].as_u64(),
            ) else {
                continue;
            };
            let bytes = (written, pane["epoch"].as_u64().unwrap_or(0));
            alive.insert(number);
            if self
                .panes
                .get(&number)
                .is_some_and(|pane| pane.bytes == bytes)
            {
                continue;
            }
            let Ok(read) = self.session.call(
                "pane.read",
                json!({ "pane": number, "scrollback": SCROLLBACK }),
            ) else {
                continue;
            };
            // A reply with no text is no reading: what was indexed stays.
            let Some(text) = read["text"].as_str() else {
                continue;
            };
            let now = chunks(text);
            let alternate = read["alternate"].as_bool().unwrap_or(false);
            let indexed = self.panes.entry(number).or_default();
            indexed.bytes = bytes;
            let embedder = &self.embedder;
            indexed.update(&now, alternate, |texts| embedder.embed(texts));
        }
        self.panes.retain(|pane, _| alive.contains(pane));
        Ok(())
    }

    /// The chunks best for `text`, by meaning and by its words, best
    /// first: each with its pane, title, score, whether it holds a word
    /// of the query, and its lines as the pane shows them now.
    fn search(&mut self, text: &str, limit: usize, only: Option<u32>) -> Result<Value, String> {
        if text.trim().is_empty() {
            return Err("search what?".to_owned());
        }
        self.index()?;
        let (text, words, cut) = query_of(text);
        let query = self
            .embedder
            .embed(&[text.to_owned()])
            .pop()
            .unwrap_or_default();
        let kept: Vec<((u32, u64), &Kept)> = self
            .panes
            .iter()
            .flat_map(|(pane, indexed)| {
                indexed
                    .chunks
                    .iter()
                    .map(|(hash, chunk)| ((*pane, *hash), chunk))
            })
            .collect();
        // In one order every time, so equal scores keep their places
        // (the maps' own order is not the same from one run to the next).
        let mut kept = kept;
        kept.sort_unstable_by_key(|(key, _)| *key);
        // Ranked among every pane's chunks, as an all-pane search ranks
        // them (rarity and length are the whole index's), then those of
        // the one pane asked for kept.
        let mut found = rank(&query, &words, &kept);
        found.retain(|ranked| only.is_none_or(|only| only == ranked.key.0));
        // The titles only name the hits: without them, the search goes on.
        let titles: HashMap<u64, Value> = self
            .session
            .call("pane.list", json!({}))
            .unwrap_or_default()
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|pane| Some((pane["pane"].as_u64()?, pane["title"].clone())))
            .collect();
        // The lines as the pane shows them now: indexing has just read
        // every pane that wrote since, so what it keeps is what shows.
        let hits: Vec<Value> = found
            .into_iter()
            .filter_map(
                |Ranked {
                     key: (pane, hash),
                     score,
                     words,
                     near,
                 }| {
                    let text = &self.panes.get(&pane)?.chunks.get(&hash)?.text;
                    let round = |x: f32| (f64::from(x) * 1000.0).round() / 1000.0;
                    let mut hit = json!({
                        "pane": pane,
                        "title": titles.get(&u64::from(pane)).cloned().unwrap_or(Value::Null),
                        "score": round(score),
                        "words": words,
                        "near": round(near),
                        "lines": text.lines().collect::<Vec<_>>(),
                    });
                    // Searched for less than asked: said on each hit.
                    if cut {
                        hit["query_cut"] = Value::Bool(true);
                    }
                    Some(hit)
                },
            )
            .take(limit)
            .collect();
        Ok(Value::Array(hits))
    }

    /// Answers a call to one of its methods.
    fn call(&mut self, method: &str, params: &Value, _role: Role) -> Result<Value, String> {
        use imux_kernel::params::text;
        let limit = imux_kernel::params::limit(params, "limit", 10, MOST_HITS)?;
        match method {
            "search.semantic" => {
                let pane = imux_kernel::params::pane(params.get("pane"))?;
                self.search(&text(params, "text")?.unwrap_or_default(), limit, pane)
            }
            "search.status" => Ok(json!({
                "model": match self.embedder {
                    #[cfg(feature = "models")]
                    Embedder::Model(_) => "model2vec",
                    Embedder::Hash => "hash",
                },
                "panes": self.panes.len(),
                "chunks": self.panes.values().map(|pane| pane.chunks.len()).sum::<usize>(),
            })),
            "command.like" => {
                let text = text(params, "args")?.unwrap_or_default();
                let hits = self.search(&text, 5, None)?;
                let said: Vec<String> = hits
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|hit| {
                        let first = hit["lines"][0].as_str().unwrap_or_default().trim();
                        format!(
                            "{} {}: {first}",
                            hit["pane"],
                            hit["title"].as_str().unwrap_or_default()
                        )
                    })
                    .collect();
                let cut = if query_of(&text).2 {
                    format!(" (searched by its first {QUERY_WORDS} words, {QUERY_BYTES} bytes)")
                } else {
                    String::new()
                };
                Ok(Value::from(if said.is_empty() {
                    format!("nothing shown is like {:?}{cut}", query_of(&text).0)
                } else {
                    format!("{}{cut}", said.join("  |  "))
                }))
            }
            _ => Err(format!("no method {method}")),
        }
    }

    /// Serves calls and keeps the index until the session ends.
    fn serve(&mut self) -> Result<(), String> {
        let methods = ["search.semantic", "search.status", "command.like"];
        // Every one only reads.
        self.session.send(&ToKernel::Provide {
            methods: methods.map(str::to_owned).to_vec(),
            roles: methods
                .iter()
                .map(|&method| (method.to_owned(), Role::Viewer))
                .collect(),
        })?;
        self.session.call(
            "command.register",
            json!({ "name": "like", "help": "finds panes' output by meaning: like TEXT" }),
        )?;
        loop {
            match self.session.next(Duration::from_millis(500)) {
                Some(FromKernel::Call {
                    id,
                    method,
                    params,
                    role,
                }) => {
                    let result = self.call(&method, &params, role);
                    self.session.send(&ToKernel::Reply { id, result })?;
                }
                Some(FromKernel::Event { topic, data }) if topic == "pane.closed" => {
                    if let Some(pane) = data["pane"].as_u64().and_then(|n| u32::try_from(n).ok()) {
                        self.panes.remove(&pane);
                    }
                }
                None if self.session.gone() => return Err("the session ended".to_owned()),
                Some(_) | None => {}
            }
            self.want_model();
            if self.indexed_at.elapsed() >= EVERY {
                self.indexed_at = Instant::now();
                let _ = self.index();
            }
        }
    }
}

/// `imux search ARGS` (`args` its words, the first the program's name).
pub fn main(args: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    let cli = Cli::parse_from(args);
    let run = || -> Result<(), String> {
        let mut wanted = None;
        let embedder = Embedder::load(&cli.model).unwrap_or_else(|err| {
            imux_kernel::complain!("imux search: {err}; searching by hashed words until it is had");
            wanted = cfg!(feature = "models").then(|| Wanted {
                model: cli.model.clone(),
                tried: Instant::now(),
                loading: None,
            });
            Embedder::Hash
        });
        let target = cli.session.clone();
        let imux = imux_program(cli.imux.clone());
        let session = Session::join(&imux, target.as_deref(), "search", &["pane.closed"])?;
        Search {
            session,
            embedder,
            panes: HashMap::new(),
            indexed_at: Instant::now(),
            wanted,
        }
        .serve()
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            imux_kernel::complain!("imux search: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_stay_the_same_as_the_scrollback_moves() {
        let lines: Vec<String> = (0..200)
            .map(|n| format!("line {n} of the build log"))
            .collect();
        let before = chunks(&lines[..150].join("\n"));
        let after = chunks(&lines[40..].join("\n"));
        let kept: HashSet<u64> = after.iter().map(|chunk| chunk.hash).collect();
        // Every chunk wholly inside lines 40..150 is found again.
        let inside = before
            .iter()
            .filter(|chunk| {
                let first: usize = chunk
                    .text
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("0")
                    .parse()
                    .unwrap_or(0);
                (60..130).contains(&first)
            })
            .collect::<Vec<_>>();
        assert_ne!(inside.len(), 0);
        for chunk in inside {
            assert!(kept.contains(&chunk.hash), "{:?} moved", chunk.text);
        }
        assert!(chunks("\n\n  \n--\n").is_empty(), "nothing to read");
        assert!(
            chunks(&lines.join("\n"))
                .iter()
                .all(|chunk| chunk.text.lines().count() <= MOST)
        );
    }

    #[test]
    fn a_pane_on_the_alternate_screen_keeps_its_scrollback_indexed() {
        let embed = |texts: &[String]| Embedder::Hash.embed(texts);
        let hashes = |indexed: &Indexed| {
            let mut kept: Vec<u64> = indexed.chunks.keys().copied().collect();
            kept.sort_unstable();
            kept
        };
        let main = chunks("zebra crossing at noon\nthe build finished\n");
        let editor = chunks("fn main() {}\n~\n~\n");
        let other = chunks("pager page two\n");
        let mut indexed = Indexed::default();
        indexed.update(&main, false, embed);
        let before = hashes(&indexed);
        assert_ne!(before.len(), 0);
        // vim: the read holds its screen alone; the scrollback stays.
        indexed.update(&editor, true, embed);
        for hash in &before {
            assert!(indexed.chunks.contains_key(hash), "the scrollback dropped");
        }
        assert!(
            editor
                .iter()
                .all(|chunk| indexed.chunks.contains_key(&chunk.hash))
        );
        // Its screen changed: what it showed before goes, the main
        // screen's stays.
        indexed.update(&other, true, embed);
        assert!(
            editor
                .iter()
                .all(|chunk| !indexed.chunks.contains_key(&chunk.hash))
        );
        for hash in &before {
            assert!(indexed.chunks.contains_key(hash));
        }
        // Back on the main screen: what it reads now, alone.
        indexed.update(&main, false, embed);
        assert_eq!(hashes(&indexed), before);
    }

    #[test]
    fn the_very_words_and_the_meaning_both_rank_and_far_chunks_are_left_out() {
        let embedder = Embedder::Hash;
        let texts = [
            "error[E0308]: mismatched types in src/parser.rs",
            "compiling serde v1.0 finished in 2.3s",
            "the weather today is sunny and warm",
            "error: could not compile imux due to 2 previous errors",
        ];
        let vectors = embedder.embed(&texts.map(str::to_owned));
        let kept: Vec<Kept> = texts
            .iter()
            .zip(vectors)
            .map(|(text, vector)| Kept::new(text, vector))
            .collect();
        let keyed: Vec<(usize, &Kept)> = kept.iter().enumerate().collect();
        let ask = |query: &str| {
            let vector = embedder.embed(&[query.to_owned()]).remove(0);
            rank(&vector, &terms(query), &keyed)
        };
        let found = ask("compile error");
        assert_eq!(found[0].key, 3, "both words: first {found:?}");
        assert!(found[0].words);
        assert!(
            found.iter().any(|hit| hit.key == 0),
            "error alone: found too"
        );
        assert!(
            found.iter().all(|hit| hit.key != 2),
            "nothing like it: left out"
        );
        assert_eq!(ask("zebra"), Vec::new(), "no word, nothing near: nothing");
        assert_eq!(
            rank(&[], &HashMap::new(), &Vec::<(usize, &Kept)>::new()),
            Vec::new()
        );
    }

    #[test]
    fn a_huge_query_is_searched_by_its_first_words_and_says_so() {
        let huge = (0..300_000)
            .map(|n| format!("w{n}"))
            .collect::<Vec<_>>()
            .join(" ");
        let (kept, words, cut) = query_of(&huge);
        assert!(cut);
        assert!(kept.len() <= QUERY_BYTES);
        assert_eq!(words.len(), QUERY_WORDS);
        assert_eq!(words.get(&hash_of("w0")), Some(&1));
        // A long query of few words: cut in bytes only, its words kept.
        let (_, words, cut) = query_of(&"a b ".repeat(2000));
        assert!(cut);
        assert_eq!(words.len(), 2);
        let (kept, words, cut) = query_of("Disk full, disk");
        assert_eq!((kept, cut), ("Disk full, disk", false));
        assert_eq!(words.get(&hash_of("disk")), Some(&2));
        assert_eq!(words, terms("Disk full, disk"));
    }

    #[test]
    fn hashed_vectors_find_the_nearer_text() {
        let embedder = Embedder::Hash;
        let texts = [
            "error: connection refused while connecting to postgres".to_owned(),
            "compiling serde v1.0 finished in 2.3s".to_owned(),
        ];
        let vectors = embedder.embed(&texts);
        let query = embedder
            .embed(&["postgres connection refused".to_owned()])
            .remove(0);
        let score = |v: &[f32]| v.iter().zip(&query).map(|(a, b)| a * b).sum::<f32>();
        assert!(score(&vectors[0]) > score(&vectors[1]));
        let length: f32 = vectors[0].iter().map(|x| x * x).sum();
        assert!((length - 1.0).abs() < 1e-4, "unit length");
    }
}
