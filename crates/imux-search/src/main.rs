//! `imux-search`: an extension finding what panes show by meaning, not
//! by the words alone ("the build broke" finds `error[E0308]: mismatched
//! types`).
//!
//! What it keeps is vectors, never the text: each pane's screen and
//! scrollback is cut into chunks of lines where their content says
//! (so a chunk is the same chunk when the scrollback moves), and each
//! chunk kept as its hash and its embedding, in memory. A search reads
//! the panes it found again and shows the chunk's lines as they are now:
//! a chunk gone from the scrollback is gone from the index.
//!
//! Embeddings come from a Model2Vec model run here (default
//! `minishlab/potion-base-8M`, fetched once into the Hugging Face cache,
//! or a local folder: `--model DIR`); `--model hash` uses hashed words
//! and no model at all. Nothing is sent anywhere.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::Parser;
use imux_kernel::client::{Session, imux_program};
use imux_kernel::{FromKernel, Role, ToKernel};
use serde_json::{Value, json};

/// How often the panes that wrote are read again.
const EVERY: Duration = Duration::from_secs(3);

/// Lines of scrollback read with a pane's screen.
const SCROLLBACK: usize = 5000;

/// The most lines a chunk holds; it ends sooner where its content says.
const MOST: usize = 12;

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
        model2vec_rs::model::StaticModel::from_pretrained(name, None, Some(true), None)
            .map(|model| Self::Model(Box::new(model)))
            .map_err(|err| format!("model {name}: {err:#}"))
    }

    /// Each of `texts` as a vector of length one.
    fn embed(&self, texts: &[String]) -> Vec<Vec<f32>> {
        match self {
            Self::Model(model) => model.encode(texts).into_iter().map(unit).collect(),
            Self::Hash => texts.iter().map(|text| unit(hashed(text))).collect(),
        }
    }
}

/// `text`'s words and their character trigrams, hashed into [`HASHED`]
/// dimensions with a sign each.
fn hashed(text: &str) -> Vec<f32> {
    let mut vector = vec![0.0; HASHED];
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
        let chars: Vec<char> = format!(" {word} ").chars().collect();
        for gram in chars.windows(3) {
            add(&gram.iter().collect::<String>(), 0.3);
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

/// A pane's chunks: each one's hash and vector, never its text.
#[derive(Default)]
struct Indexed {
    /// The bytes it had written when it was last read.
    bytes: u64,
    vectors: HashMap<u64, Vec<f32>>,
}

/// The extension.
struct Search {
    session: Session,
    embedder: Embedder,
    panes: HashMap<u32, Indexed>,
    indexed_at: Instant,
}

impl Search {
    /// Reads again each pane that wrote since it was last read, embeds
    /// its new chunks and forgets those gone; forgets panes gone.
    fn index(&mut self) -> Result<(), String> {
        let metrics = self.session.call("session.metrics", json!({}))?;
        let mut alive = HashSet::new();
        for pane in metrics["panes"].as_array().into_iter().flatten() {
            let (Some(number), Some(bytes)) = (
                pane["pane"].as_u64().and_then(|n| u32::try_from(n).ok()),
                pane["bytes_in"].as_u64(),
            ) else {
                continue;
            };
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
            let now = chunks(read["text"].as_str().unwrap_or_default());
            let indexed = self.panes.entry(number).or_default();
            indexed.bytes = bytes;
            let new: Vec<&Chunk> = now
                .iter()
                .filter(|chunk| !indexed.vectors.contains_key(&chunk.hash))
                .collect();
            let texts: Vec<String> = new.iter().map(|chunk| chunk.text.clone()).collect();
            let vectors = self.embedder.embed(&texts);
            let keep: HashSet<u64> = now.iter().map(|chunk| chunk.hash).collect();
            indexed.vectors.retain(|hash, _| keep.contains(hash));
            for (chunk, vector) in new.into_iter().zip(vectors) {
                indexed.vectors.insert(chunk.hash, vector);
            }
        }
        self.panes.retain(|pane, _| alive.contains(pane));
        Ok(())
    }

    /// The chunks nearest `text` in meaning, best first: each with its
    /// pane, title, score and lines as the pane shows them now.
    fn search(&mut self, text: &str, limit: usize, only: Option<u32>) -> Result<Value, String> {
        if text.trim().is_empty() {
            return Err("search what?".to_owned());
        }
        self.index()?;
        let query = self
            .embedder
            .embed(&[text.to_owned()])
            .pop()
            .unwrap_or_default();
        let mut scored: Vec<(f32, u32, u64)> = self
            .panes
            .iter()
            .filter(|(pane, _)| only.is_none_or(|only| only == **pane))
            .flat_map(|(pane, indexed)| {
                indexed.vectors.iter().map(|(hash, vector)| {
                    let score = vector.iter().zip(&query).map(|(a, b)| a * b).sum();
                    (score, *pane, *hash)
                })
            })
            .filter(|(score, _, _)| *score > 0.0)
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        scored.truncate(limit);
        let titles: HashMap<u64, Value> = self
            .session
            .call("pane.list", json!({}))?
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|pane| Some((pane["pane"].as_u64()?, pane["title"].clone())))
            .collect();
        // The lines, read now: a chunk gone since is left out.
        let mut shown: HashMap<u32, HashMap<u64, String>> = HashMap::new();
        let mut hits = Vec::new();
        for (score, pane, hash) in scored {
            if let std::collections::hash_map::Entry::Vacant(slot) = shown.entry(pane) {
                let read = self.session.call(
                    "pane.read",
                    json!({ "pane": pane, "scrollback": SCROLLBACK }),
                )?;
                slot.insert(
                    chunks(read["text"].as_str().unwrap_or_default())
                        .into_iter()
                        .map(|chunk| (chunk.hash, chunk.text))
                        .collect(),
                );
            }
            if let Some(text) = shown.get(&pane).and_then(|chunks| chunks.get(&hash)) {
                hits.push(json!({
                    "pane": pane,
                    "title": titles.get(&u64::from(pane)).cloned().unwrap_or(Value::Null),
                    "score": (f64::from(score) * 1000.0).round() / 1000.0,
                    "lines": text.lines().collect::<Vec<_>>(),
                }));
            }
        }
        Ok(Value::Array(hits))
    }

    /// Answers a call to one of its methods.
    fn call(&mut self, method: &str, params: &Value, _role: Role) -> Result<Value, String> {
        let limit = params["limit"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(10);
        match method {
            "search.semantic" => {
                let pane = params["pane"].as_u64().and_then(|n| u32::try_from(n).ok());
                self.search(params["text"].as_str().unwrap_or_default(), limit, pane)
            }
            "search.status" => Ok(json!({
                "model": match self.embedder {
                    Embedder::Model(_) => "model2vec",
                    Embedder::Hash => "hash",
                },
                "panes": self.panes.len(),
                "chunks": self.panes.values().map(|pane| pane.vectors.len()).sum::<usize>(),
            })),
            "command.like" => {
                let text = params["args"].as_str().unwrap_or_default();
                let hits = self.search(text, 5, None)?;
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
                Ok(Value::from(if said.is_empty() {
                    format!("nothing shown is like {text:?}")
                } else {
                    said.join("  |  ")
                }))
            }
            _ => Err(format!("no method {method}")),
        }
    }

    /// Serves calls and keeps the index until the session ends.
    fn serve(&mut self) -> Result<(), String> {
        self.session.send(&ToKernel::Provide {
            methods: ["search.semantic", "search.status", "command.like"]
                .map(str::to_owned)
                .to_vec(),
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
            if self.indexed_at.elapsed() >= EVERY {
                self.indexed_at = Instant::now();
                let _ = self.index();
            }
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let run = || -> Result<(), String> {
        let embedder = Embedder::load(&cli.model).unwrap_or_else(|err| {
            eprintln!("imux-search: {err}; searching by hashed words instead");
            Embedder::Hash
        });
        let target = cli
            .session
            .clone()
            .or_else(|| std::env::var("IMUX_SESSION").ok());
        let imux = imux_program(cli.imux.clone());
        let session = Session::join(&imux, target.as_deref(), "search", &["pane.closed"])?;
        Search {
            session,
            embedder,
            panes: HashMap::new(),
            indexed_at: Instant::now(),
        }
        .serve()
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("imux-search: {err}");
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
