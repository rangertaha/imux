# Sessions and views

Sessions started, attached and ended from the shell; each client's own view of one; and saving a session's layout to bring it back.

![The session chooser over three running sessions](../img/sessions.svg)

```console
$ imux                          # attach to session 0, starting it if needed
$ imux new -s work              # a new session named work
$ imux new -s logs -d -- htop   # started detached, running htop
$ imux ls                       # the running sessions, and the saved ones
$ imux ls --json                # the same as JSON, for a program
$ imux attach -t work           # back to one (alias: a)
$ imux attach -r -t work        # watch it: q or Escape detaches
$ imux rename -t work dev       # rename one
$ imux kill -t work             # end one (no -t: this one), its layout forgotten; returns once it has ended
$ imux kill --keep -t work      # end one, its layout kept for imux new -s work to bring back
$ imux forget work play         # delete saved sessions' layouts (a running one is refused)
```

A session started for a test or a script can be tied to a process:
`imux new -d --die-with PID` ends it, as `imux kill` does (its layout
forgotten), once process PID has ended, however it ended (a crash, a
timeout, `kill -9`). `IMUX_DIE_WITH=PID` in the environment does the
same for every session `imux new`, `imux mcp` or bare `imux` starts, so
a test harness sets it once to its own PID. A process that has already
ended is refused. The session's panes do not inherit the variable.
Unix only.

A shell script drives a session as tmux's commands do (`-t` names it:
by default the one it runs in, else 0; `-p` a pane, by default the
one it runs in, else the focused):

```console
$ imux send-keys -t dev 'make test' Enter   # keys by name (C-c, Up, F5) or text
$ imux capture -t dev -S 100                # what a pane shows, 100 lines back
$ imux open -t dev -c ~/src -- htop         # a terminal beside the focus: its number
$ imux panes -t dev [--json]                # the panes
$ imux cmd -t dev layout tabbed             # any line of the command line
$ imux trigger -t dev deploy env=prod       # a script's action, as :trigger
$ imux reload -t dev                        # read the config again
$ imux popup -t dev -- lazygit              # a floating terminal, gone when it ends
$ imux pane -t dev -p 2 clear               # one of a terminal's commands
$ imux sub 'room.*'                         # messages under a topic, as they come
$ imux pub room.lobby hello                 # from any pane; stdin's lines without words
$ imux channel 'room.*'                     # both ways, JSON lines: out what is published, in what to publish
```

On the command line, `:host popup CMD` opens a popup, `:host sessions`
the session chooser, `:host switch NAME` and `:host new-session NAME`
move this client.

## Views: each client its own layout

A session's panes are one pool; each attached client arranges and sees
them in a **view** of its own: its own workspaces, layouts, focus and
floating panes. A view has a name (`imux attach -t work --view alice`;
by default the session's first, its starter's), comes back as it was
when reattached, and is saved with the session. A new view starts with a
shell; the other views' panes are a search away (`$mod+Space f a`,
`$mod+Space f p`), and bringing one in leaves it in the others too.

| on the command line | does |
|---|---|
| `:view follow NAME` | mirror another view live, read-only (`Escape` or `q` leaves); its people are asked first |
| `:view follow NAME type` | mirror it and type into it: pair work |
| `:view copy NAME` | arrange your own view as theirs |
| `:view leave` | back to your own view |
| `:hide` (`$mod+Space t -`) | take the pane out of your view: it runs on, findable |

A pane shown in several views is sized by the view it was last focused
or typed in; the others draw it cropped or padded. A pane no view shows (nor
any place the map put it in) keeps running and is closed after `set $unshown_ttl 24h` (`0`: never),
with a warning first. `imux views` lists the views, who is in each, who
follows whom.

## Sessions and layouts

A session is a server of its own (a socket in `$XDG_RUNTIME_DIR/imux/`,
or `$IMUX_DIR`): its programs run on while no terminal is attached.
Several terminals may attach at once; the session takes the smallest
one's size (a terminal past 1000 columns or 500 rows is drawn at that
much). Programs inside see `IMUX` (the socket), `IMUX_SESSION` (its
name) and `IMUX_SESSION_ID`, which never changes: a program started
before `imux rename` still reaches its session by it, its `imux`
commands (and `imux dag`, `store`, `mesh`, …) going to the session under
its new name, never to another session started since under the old one.
The session writes where its socket is under its id
(`$XDG_STATE_HOME/imux/ids/ID.socket`) as it starts and as it is renamed.
A socket's path has a most it may be (107 bytes on Linux, 103 on
macOS): `imux new` and `imux rename` refuse a name whose socket would
be longer, and say so. A connection has 10 seconds, all told, to send
its first request (what it is for), and 128 may be waiting to at once:
one past them is told "too many connections" and closed. Once it has
said what it is for, a connection (an attached client, a stream, a
service, a gated pane's gate) is not counted against anything, however
many there are and however long they last, so `imux panes`, `imux run`
and `imux kill` are answered with hundreds of them open.

A session's layout is saved as it changes, in imux's database
([below](#where-layouts-and-notes-are-kept)): each terminal's program and
directory. A session that was *stopped*
(a signal, the machine going down, a crash) keeps it, and so does one
ended with `imux kill --keep`: `imux ls` lists it, and `imux new -s
NAME` brings its panes back (`--fresh` forgets it;
`imux forget NAME` deletes it without starting one, and what its
extensions kept for it: dag's runs, agents' record, unless a live
session or another saved layout, a copy of it, still has them).
One *killed* (`imux kill`, `:kill-session`, Space s q) forgets it, as
does one whose last pane closed: there is nothing to bring back. `:exit`
and `:qa` only leave, as `:detach` does: the session runs on, and `imux
attach` comes back to it. A layout that cannot be written (the folder not writable, a full
disk) is said on the bar; `imux kill --keep` then leaves the session
running, why on the bar, and fails rather than end it with its layout
lost (`imux kill` alone ends it). A saved layout that does not read, or
nests containers more than 64 deep or holds more than 4096 nodes, is
never brought back: one in a file is set aside as `NAME.json.unreadable`,
one in the database is left there, that session saving nothing until
`imux new -s NAME --fresh`.

**Startup scripts.** `startup SCRIPT` gives the focused pane a startup
script, run in it each time it loads: when its session brings it back
(`imux new -s NAME`) or a layout file does (below). SCRIPT is a bash
script's path (`~` your home; a relative one is the pane's folder's,
kept whole when set), run as `bash PATH`, or a line of commands
(`startup cd ~/src/app; npm run dev`, `;` and all), typed into the
pane's program as you would type it. A script of several lines (a
layout file's, a Rune script's) is typed line by line, in order, each
with Enter: each line reaches whatever program is in front by then, so
after `ssh prod` the next lines are the remote shell's. Spaces are kept
as they are; in bash, zsh, sh or dash a tab is typed after Ctrl+V,
so a here-doc keeps its tabs instead of completing (other programs get
the tab as it is). In bash or zsh such a script waits for the line
editor to read, however long your shell's files take (a minute at
most), or for a prompt drawn with editing off (in a shell imux did not
hook, the screen quiet a second after it wrote, the shell itself in
front). What you type meanwhile is never held: it goes in at once, so
your files get the answer to what they ask (a passphrase) and Ctrl+C
stops them; a line you typed before the script runs before it. dash,
`bash --noediting` and `zsh +Z` read lines as the terminal cooks them:
their script is typed at once. Setting
it runs nothing; `startup` alone takes it away. `label` and `describe`
take the rest of the line too.

**Layout files.** `export-layout FILE` writes this view's layout to a
file: every workspace, its splits, tabs and floating panes, and each
pane's program, directory, name (`label`), description (`describe`) and
startup script, none of what using it learned (usage, histories), and
none of the environment variables a pane was opened with (`pane.open`'s
`env`: tokens, keys): a layout file is meant to be passed on. (The
session's own saved layout, private to you, keeps them.) Nor a pane's
gate (`pane.open`'s `gate`): a pane imported runs its program at once. A new file is
yours alone (0600); a file there already is written over only when it
is a layout, never a file of another kind a mistyped path names.
Either command reads only a regular file of at most 4 MiB, and refuses a
layout more than 64 containers deep.
`import-layout FILE` (i3's `append_layout FILE`) adds a layout file's
workspaces to the free ones and shows the first, each pane started again
and its startup script run; what is open stays as it is. A pane the
map shows in more than one place (`y`, then `p`) is kept that way: a
saved session or a layout file brings back one terminal and each place
that shows it. From a shell:
`imux cmd export-layout ~/layouts/dev.json`. A service's command line runs
them only with the admin role: they read and write files as the session.

**Next:** [Panes and keys](panes.md), or back to [the guide](../usage.md).

(where-layouts-and-notes-are-kept)=
## Where layouts and notes are kept

In `$XDG_STATE_HOME/imux/kept/state.sqlite3`, an encrypted database apart
from the store's: it is there with the store off, and every session uses
it at once. Its key is in the system keychain. `NAME.kept` beside it holds
a saved session's id, nothing of its layout. [Back it up](backup.md) with
`imux backup`; a copy of the folder alone cannot be read.

- **From an older imux.** A layout file is moved in as its session starts,
  and the note files as a session runs: each copied, read back, then
  renamed to `NAME.json.moved` or `ID.md.moved`. Those are still readable:
  once you have seen your panes and notes, `imux state clean` lists them
  and deletes them when you say so. An older imux does not see what has
  moved, so end its sessions as you upgrade. A layout one saves under a
  name already kept takes that name, and the one before it is kept as
  `NAME-before`.
- **No keychain** (most servers and containers): layouts and notes are
  files, as before, unless systemd gives a key
  (`LoadCredentialEncrypted=imux-store`).
- **A locked keychain.** A session started before you log in (by systemd,
  at boot) starts with no panes of its own, says why in its log, and saves
  nothing over the layout kept. Once you have logged in,
  `imux kill -t NAME --keep` and `imux new -s NAME` bring it back. Notes
  come back by themselves within half a minute.
