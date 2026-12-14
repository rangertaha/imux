# Streams

![A program reads one pane's output and feeds another](diagrams/streams.svg)

Every terminal pane has named streams that programs outside connect to:

| stream      | carries                                                    |
|-------------|------------------------------------------------------------|
| `output`    | what the pane's program writes, raw, as it writes it (read) |
| `input`     | bytes for the program, as if typed (write)                 |
| `events`    | JSON lines: `{"event":"title","title":…}`, `bell`, `failed`, `exit` (read) |
| any other   | a channel of the pane's own: each program connected to it reads what the others write |
| `stdout`, `stderr` | a split pane's program's stdout and stderr apart (read) |
| `gate`      | a gated pane waits until something is written to it    |

```console
$ imux stream -t dev -p 2 output | tee build.log      # follow a pane's output
$ echo 'make test' | imux stream -t dev -p 2 input     # type into it
$ imux stream -t dev -p 2 events                       # its title, bell, exit
$ imux stream -t dev -p 2 notes                        # a channel: talk to others on it
$ imux streams -t dev -p 2                             # which streams are being read
```

A channel's connection reads until the pane closes, after its own
writing ends; a reader whose connection is gone altogether (its program
ended) is let go at once on Linux, no longer listed by `pane.streams`
(elsewhere when the channel next carries something); `--send` only writes and ends with its input. A pane opened
with `split` (`pane.open {"split": true}`) runs its program with stdout
and stderr on pipes, both shown in the pane (stderr in red) and each its
own stream; one opened with `gate` starts its program only once its
`gate` stream is written to, so whatever reads its streams connects
first; a gate opens for good, so one written before its pane's program
is ready still lets it start. A gate fails closed: a gated program whose
gate cannot be reached, or closes unwritten, never runs, and its pane
ends with a failure. Writing to `input` faster than the program
reads it waits for it (the connection pushes back), nothing lost; a
program that leaves no room for a write for 30 seconds is taken for one
not reading, and the connection is closed, the rest not written. `hold` keeps a pane when its program ends, showing its exit code.

Any language can connect: open the session's socket (`$IMUX`, or
`$XDG_RUNTIME_DIR/imux/NAME.sock`), send one frame (a byte `1`, the
payload's length as 4 bytes big-endian, then the JSON
`{"Stream":{"pane":2,"name":"output"}}`; `pane` may be `null`, the focused
pane), read the answer frame (a byte `5`, a length, then
`{"Ok":{"pane":2,"terminal":1,"stream":"output"}}` or `{"Err":"why"}`); from
then on the connection is the stream's raw bytes, each way, until either
side closes it or the pane closes. A reader too far behind (4096 chunks)
misses what it was too slow for, and nothing slows the pane.
