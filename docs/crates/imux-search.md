# imux-search

`imux-search` finds what panes show by meaning, not only by their
words: `imux search`. "the build failed with a type error" finds
`error[E0308]: mismatched types`. It runs as a service of the session's
kernel ([imux-kernel](imux-kernel.md)), reads the panes through
`pane.read`, and keeps its index in memory only. Nothing is written to
disk and nothing leaves the machine.

It is part of the one `imux` program. The crate also builds a program of
its own, `imux-search`, for its tests. Its only public item is
`cli::main(args)`, which `imux search` calls.

For a person using it, see [search by meaning: imux
search](../extensions.md#search-by-meaning-imux-search). This page is
the reference.

![From a pane's text to ranked hits](../diagrams/crate-imux-search-pipeline.svg)

## Running it

Off until switched on, like each of imux's own extensions
([the verbs](../extensions.md#imuxs-own-extensions)):

```sh
imux search enable     # with every session from now
imux search start      # in this session only, until it ends
imux search status
imux search logs
imux search stop
imux search disable
```

Any other words are the search's own: what a session runs, with these
options.

| option | default | what it sets |
|---|---|---|
| `-t`, `--target SESSION` | the one this runs in, else `0` | the session to join |
| `--model MODEL` | `minishlab/potion-base-8M` | the Model2Vec model: a Hugging Face repo or a local folder; `hash` for hashed words and no model |
| `--imux IMUX` | beside this one, else `imux` on the path (`$IMUX_BIN`) | the imux program |

A model that cannot be loaded is said on stderr, and the search goes on
by hashed words.

## Features

| feature | default | what it gives |
|---|---|---|
| `models` | through `download` | Model2Vec models (`model2vec-rs`); its tokenizer builds C++, which cross builds lack |
| `download` | on | a model named on Hugging Face fetched once into its cache, over TLS |

With `models` alone a model is a local folder. With neither, search
goes by hashed words only (`--model hash`). `imux` turns models on with
its own `models` feature, on by default.

## The index

Every three seconds the service asks `session.metrics` which panes
wrote since it last read them (by the bytes each wrote and its screen's
epoch, which moves when its scrollback is cleared). Each of those is
read again with `pane.read`, its screen and 5000 lines of scrollback. A
pane gone from the list, or closed (`pane.closed`, the one topic it
subscribes to), is forgotten.

A pane's text is cut into chunks of lines where the content says: a
chunk ends after a line whose own hash says so (one in four) once it
holds two lines, or at twelve. Cut by content, a chunk stays the same
chunk when lines are added after it or dropped before it, so the
scrollback moving does not make it new. Empty lines are skipped, and a
chunk with fewer than three letters or digits is left out.

Each new chunk is kept once, by its hash, as:

- its vector (its embedding, scaled to length one);
- its words, lowercased and hashed, with how often each comes;
- its lines as last read, which is what a hit shows.

Chunks no longer on the pane are forgotten. While a program has the
alternate screen (vim, less, htop), the pane's read holds that screen
alone: the chunks read off the main screen stay, and only the alternate
screen's own come and go with it.

### Embeddings

| `--model` | vectors |
|---|---|
| a Model2Vec model (default `minishlab/potion-base-8M`) | the model's static embeddings, run on the CPU |
| `hash` | each word and its character trigrams hashed into 256 dimensions, a sign each: lexical, offline |

## Ranking

A query is read up to its first 4 KB, and of those its first 64
distinct words. The chunks of every pane are ranked two ways:

- **by meaning**: the cosine of the chunk's vector and the query's;
- **by the words**: BM25 over the query's words (`k1` 1.2, `b` 0.75).

The two rankings are fused by reciprocal rank (constant 60): each
chunk scores `1 / (61 + place)` in each ranking it is in, summed. A
chunk with the very words comes up even where the model ranks it low. A
chunk with none of the words is found only when its cosine is at least
0.25.

The ranking is always over every pane's chunks (a word's rarity and a
chunk's length are the whole index's); a search of one pane keeps that
pane's hits after.

## Methods

Every method only reads: a viewer may call each.

| method | params | answers |
|---|---|---|
| `search.semantic` | `text`, `limit` (default 10, at most 200), `pane` | the best chunks first, each `{pane, title, score, words, near, lines}`; `query_cut: true` on each when the query was cut |
| `search.status` | | `{model, panes, chunks}`, `model` being `model2vec` or `hash` |
| `command.like` | `args` | `:like TEXT`: the five best hits, one line, each its pane, title and first line |

In a hit, `score` is the fused score, `words` whether it holds a word
of the query, `near` its cosine, and `lines` its lines as the pane shows
them now. A search first reads again every pane that wrote, so the
lines are current.

```console
:like the database is down
$ imux call search.semantic '{"text":"disk full","limit":5}'
$ imux call search.semantic '{"text":"GET users api","limit":1}'
$ imux call search.semantic '{"text":"postgres refused connection","pane":4}'
$ imux call search.status
```

An empty query is an error (`search what?`).

## Tests

`tests/e2e.rs` starts a session with the search by hashed words, opens
panes with known output, and checks that each is found by what it
shows, that the scrollback is still found while a pane is on the
alternate screen, that a cleared scrollback is never found again, and
that a closed pane's chunks are gone.
