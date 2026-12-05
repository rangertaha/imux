//! `imux-search`: an extension finding what panes show by meaning, not
//! by the words alone ("the build broke" finds `error[E0308]: mismatched
//! types`).
//!
//! What it keeps is vectors and hashed words, never the text: each
//! pane's screen and scrollback is cut into chunks of lines where their
//! content says (so a chunk is the same chunk when the scrollback moves),
//! and each chunk kept as its hash, its embedding, and its words hashed
//! with how often each comes, in memory. A search ranks the chunks by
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

/// A chunk as kept: its vector, and its words hashed with their counts.
struct Kept {
    vector: Vec<f32>,
    terms: HashMap<u64, u32>,
    /// Its words, counted.
    length: u32,
}

impl Kept {
    fn new(text: &str, vector: Vec<f32>) -> Self {
        let terms = terms(text);
        let length = terms.values().sum();
        Self {
            vector,
            terms,
            length,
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
    /// The bytes it had written when it was last read.
    bytes: u64,
    chunks: HashMap<u64, Kept>,
}

/// The pane a call names: none when it names none; a pane given not as
/// a pane number is an error, never every pane.
fn pane_of(value: &Value) -> Result<Option<u32>, String> {
    match value {
        Value::Null => Ok(None),
        value => value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| format!("not a pane: {value}")),
    }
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
    /// its new chunks and forgets those gone; forgets panes gone. What it
    /// read, by pane, for a search to show without reading it again.
    fn index(&mut self) -> Result<HashMap<u32, String>, String> {
        let mut read_now = HashMap::new();
        let metrics = self.session.call("session.metrics", json!({}))?;
        // A reply with no panes listed is no list: nothing is forgotten
        // for it (an empty list forgets every pane).
        let Some(listed) = metrics["panes"].as_array() else {
            return Ok(read_now);
        };
        let mut alive = HashSet::new();
        for pane in listed {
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
            // A reply with no text is no reading: what was indexed stays.
            let Some(text) = read["text"].as_str().map(str::to_owned) else {
                continue;
            };
            let now = chunks(&text);
            read_now.insert(number, text);
            let indexed = self.panes.entry(number).or_default();
            indexed.bytes = bytes;
            // Each new chunk once, though the pane shows it twice.
            let mut seen = HashSet::new();
            let new: Vec<&Chunk> = now
                .iter()
                .filter(|chunk| {
                    !indexed.chunks.contains_key(&chunk.hash) && seen.insert(chunk.hash)
                })
                .collect();
            let texts: Vec<String> = new.iter().map(|chunk| chunk.text.clone()).collect();
            let vectors = self.embedder.embed(&texts);
            let keep: HashSet<u64> = now.iter().map(|chunk| chunk.hash).collect();
            indexed.chunks.retain(|hash, _| keep.contains(hash));
            for (chunk, vector) in new.into_iter().zip(vectors) {
                indexed
                    .chunks
                    .insert(chunk.hash, Kept::new(&chunk.text, vector));
            }
        }
        self.panes.retain(|pane, _| alive.contains(pane));
        Ok(read_now)
    }

    /// Whether pane `pane` is open (when the list cannot be had, it is
    /// taken as open).
    fn still_open(&mut self, pane: u32) -> bool {
        self.session
            .call("pane.list", json!({}))
            .map_or(true, |list| {
                list.as_array()
                    .into_iter()
                    .flatten()
                    .any(|open| open["pane"].as_u64() == Some(u64::from(pane)))
            })
    }

    /// The chunks best for `text`, by meaning and by its words, best
    /// first: each with its pane, title, score, whether it holds a word
    /// of the query, and its lines as the pane shows them now.
    fn search(&mut self, text: &str, limit: usize, only: Option<u32>) -> Result<Value, String> {
        if text.trim().is_empty() {
            return Err("search what?".to_owned());
        }
        let read_now = self.index()?;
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
        let mut found = rank(&query, &terms(text), &kept);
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
        // The lines as the pane shows them now: what indexing just read,
        // else read once a pane; a chunk gone since is left out.
        let mut shown: HashMap<u32, HashMap<u64, String>> = HashMap::new();
        let mut hits = Vec::new();
        // Best first, to `limit` of those still shown: a chunk gone from
        // its pane makes room for the next.
        for Ranked {
            key: (pane, hash),
            score,
            words,
            near,
        } in found
        {
            if hits.len() >= limit {
                break;
            }
            if let std::collections::hash_map::Entry::Vacant(slot) = shown.entry(pane) {
                // A pane closed since it was indexed: its chunks are
                // left out, the search goes on. One still open that
                // cannot be read is an error.
                let text = match read_now.get(&pane) {
                    Some(text) => text.clone(),
                    None => match self.session.call(
                        "pane.read",
                        json!({ "pane": pane, "scrollback": SCROLLBACK }),
                    ) {
                        // Its hits cannot be shown without the text (the
                        // index keeps none): an error, not hits gone.
                        Ok(read) => read["text"]
                            .as_str()
                            .ok_or_else(|| format!("pane {pane}: read with no text"))?
                            .to_owned(),
                        Err(err) if self.still_open(pane) => {
                            return Err(format!("pane {pane}: {err}"));
                        }
                        Err(_) => String::new(),
                    },
                };
                slot.insert(
                    chunks(&text)
                        .into_iter()
                        .map(|chunk| (chunk.hash, chunk.text))
                        .collect(),
                );
            }
            if let Some(text) = shown.get(&pane).and_then(|chunks| chunks.get(&hash)) {
                let round = |x: f32| (f64::from(x) * 1000.0).round() / 1000.0;
                hits.push(json!({
                    "pane": pane,
                    "title": titles.get(&u64::from(pane)).cloned().unwrap_or(Value::Null),
                    "score": round(score),
                    "words": words,
                    "near": round(near),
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
                let pane = pane_of(&params["pane"])?;
                self.search(params["text"].as_str().unwrap_or_default(), limit, pane)
            }
            "search.status" => Ok(json!({
                "model": match self.embedder {
                    Embedder::Model(_) => "model2vec",
                    Embedder::Hash => "hash",
                },
                "panes": self.panes.len(),
                "chunks": self.panes.values().map(|pane| pane.chunks.len()).sum::<usize>(),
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

    #[test]
    fn a_pane_not_given_as_a_number_is_an_error() {
        assert_eq!(pane_of(&Value::Null), Ok(None));
        assert_eq!(pane_of(&json!(3)), Ok(Some(3)));
        assert!(pane_of(&json!("3")).is_err());
        assert!(pane_of(&json!(u64::MAX)).is_err());
        assert!(pane_of(&json!(-1)).is_err());
    }
}
