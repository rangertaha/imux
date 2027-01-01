# Changelog

What changed in each release. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions
follow [Semantic Versioning](https://semver.org/) (before 1.0, a minor
version may break things).

## [Unreleased]

### Breaking

- `imux send-keys`, `capture`, `pane`, `stream` and `streams` run inside a
  pane act on that pane, no longer on whichever has the focus. A script
  that meant the focused one has to name it with `-p`.
- A session brought back asks before it runs a pane's command again: Enter
  runs it, Ctrl+C does not. A deploy done yesterday is not done twice.
  Shells, `:forward` and `:proxy` come back as they did.
- `pane.open` beside a pane that has gone is an error. It opened beside the
  focused one.
- End the sessions of an older imux as you upgrade (`imux kill --keep`). One
  left running sees neither the layouts nor the mesh key this release keeps
  in its database and the keychain, and may make its own in their place.
- The mesh goes over WireGuard, and libp2p is gone. A node of this release
  and one of 0.0.5 or before cannot reach each other: upgrade every node
  together, relays and bootstrap nodes first, and not over the mesh itself.
  Keys, peer IDs, certificates and private network keys stay as they are.
  In mesh.toml, a node listens on one UDP address at most (and any number
  of TCP ones).
- A browser can no longer join the mesh: a `/ws` address in `listen` is
  refused as the mesh starts, and has to be taken out.

### Added

- The chart's `decimals` and `colours`, and the ladder's `decimals`, work: they
  were documented and ignored. So does the chart's `last`, a dashed line with
  its price boxed on the axis.
- A program that asks (`CSI ? 1004 h`: vim, neovim, tmux) is told when its pane
  gains or loses the focus, and when your terminal's window does.
- `imux cloud` puts relays for your mesh on Google Cloud, with OpenTofu:
  `init`, `add relay eu us`, `list`, `remove`, `destroy`. It shows what it
  would do and what it may cost, and does nothing before you say yes. Without
  an OpenTofu, it offers to download one for its own use. Not yet run on
  Google Cloud itself.
- `imux mesh proxy` (`:proxy`, `mesh_proxy`) is a SOCKS5 proxy into the
  mesh: a browser or curl reaches `web1.mesh:8080` with no forward set up
  for it, and with `--via NODE` the hosts that node can see. `set
  $mesh_proxy 1080` in the config has programs in new panes use it.
- An FDC3 app built on i3tui's client joins the session's own agent when
  it is started in a pane, with no `i3tui-fdc3` daemon needed. It is on
  its pane's channel, and takes and raises intents as a pane does.
- A node that cannot join its relay or bootstrap node says why in its log
  and in `mesh.peers`, and so does one whose relay does not relay.
- `imux mesh admit NAME` prints a code that lets one new machine into the
  mesh, and `imux mesh join CODE` there does the rest: its certificate, the
  CA's root, the bootstrap nodes and the relays. `ca enroll` and `enroll`
  still work.
- `imux state clean` lists the `.moved` files an older imux's layouts, notes,
  records and keys were left in, and deletes them once you say so.
- Your name, status and key in the chat, the agents' records and the copy
  of the store's fleet inventory are kept in the encrypted database, no
  longer in files. `~/.config/imux/fleet.toml` is yours and stays a file.
- So are the records of plans run with `:dag`. Their locks stay files.
- This node's certificate chains and the mesh's copy of the store's
  configuration are kept in the encrypted database too. `[ca] chain` names a
  chain there as `kept:session` (what `imux mesh login` keeps) or
  `kept:network-N`; a mesh.toml with the old file's path still works.
- The mesh's revocations, key handovers and audit log are kept in imux's
  encrypted database, no longer in files, and `imux mesh audit` prints the
  log. The files there are moved in and renamed `.moved`, never deleted.
  With no keychain they stay files.
- `$mod` with a digit always goes to that workspace, as in i3, however soon
  after another: `$mod+1 2 3` no longer goes down the tree.
- The command line and the status share the screen's last row: the prompt
  `>` at the left, the program, position and mode at the right
  (`statusbars screen` has them on two rows).
- What floats has a shade of its own: the explorer, help, the menu, the
  finders and floating panes (`client.panel #rrggbb`; `transparent` for
  none).
- `imux tutor` (`:tutor` in a session) teaches the panes, the menu, the
  modes and the workspaces a lesson at a time, with your own keys.
- Two databases opened at the same moment as a session starts are never
  refused their key.
- Escape pressed three times stops a timer, which says so under its
  digits.
- A table's menu has a button too, `≡` at the end of its headings.
- Every pane is a box with square, bright corners, as i3tui's components are.
  `focus_border lines` leaves only the lines between panes, and
  `lines rounded` brings the round corners back.
- The menu's button on the bar is `≡`, not `M`.
- The status line is at the right, the mode last, without the pane's path
  (`statusline mode pane | program position` is the line before).
- Sessions' layouts and the notes are kept in an encrypted database, its
  key in the system keychain, no longer in files. Those there are moved in
  and renamed `.moved`, never deleted. With no keychain they stay files.
  `imux notes-export FOLDER` writes the notes out as Markdown files.
- `imux backup FILE` writes all imux keeps on a machine to one file sealed
  with a passphrase: layouts, notes, settings, the history's database and
  the keys the system keychain holds. `imux restore FILE` puts it back,
  here or on another machine; `--list` says what is in one, `--replace`
  sets aside what is there. A restore cut short by a kill or a power cut
  is undone the next time imux runs. It is an `age` file, which `age -d`
  opens too.
- A script pane's `render` may build its widgets with the `ui` module
  (`ui::rows([ui::text("hi")])`), as i3tui's own scripts do, besides
  giving them as an object.
- When i3tui's desktop-wide FDC3 agent runs (the `i3tui-fdc3` daemon),
  the session joins it as app `imux` and passes contexts both ways on
  the user channels: what panes broadcast reaches the desktop, and what
  other programs broadcast reaches the panes on that channel. Without
  one, the session's own agent works alone, as before.
- Intents cross to the desktop-wide FDC3 agent too. The intents the
  session's panes, apps and `intent` blocks handle are declared there
  as `imux`'s, so other programs can raise them; the raise is handled
  in the session as one raised there, and its result goes back, or
  why it has none (`IntentHandlerRejected`, `IntentDeliveryFailed`). A
  raise nothing in the session takes goes to the desktop rather than
  failing with `NoAppsFound`, and its handler and result come back
  (`"desktop": true` in its answer). A raise never goes round, and
  the intents are declared again when the desktop agent comes back.
- The mesh listens on WebSocket (`/ip4/127.0.0.1/tcp/4002/ws`), with
  the same Noise and Yamux: a browser joins as a peer named by its key,
  and is called back over its own connection. `/tls/ws` and a private
  network's key are refused beside it.
- Closing a pane by hand asks first: `Close Table 2? y/n` (a container
  says how many panes go with it). `y` closes it; `n`, Esc and any other
  key keep it. A script's or the API's `kill` never asks. `confirm_kill
  off` closes without asking.
- `$mod+Shift+f` (`floating back`) puts a floating pane back where it
  floated from in the tree, beside the node it was next to, and floats a
  tiled one. It works in terminals that send `$mod+Shift+Space` as
  `$mod+Space`. i3's `floating toggle` is unchanged.

### Changed

- A command `undo` brings back waits for Enter before it runs again, as one in
  a session brought back does. Shells, `:forward`, `:proxy` and a note's editor
  come back as they were.
- `undo` brings back what you closed. A pane a program closed, or one whose
  program ended, is left out; it came back first.
- What follows a command that takes text is its text after `host` too:
  `:host chat hi, open` sends `hi, open`. It sent `hi` and ran `open`.
- `imux mesh cp` of a folder says which sockets, pipes and devices in it were
  not sent, and fails as it does for a file it cannot read. It left them out
  and said nothing.
- Ctrl+C on `imux dag PLAN` stops its tasks: each is interrupted, its pane
  closed 5 s later if it has not ended. They ran on. Ctrl+C again closes
  their panes at once.
- A date in a nu pane's table is shown to the second:
  `2026-12-19 13:32:54 -05:00`.
- `:exit` and `:qa` leave the session running, as detach does. `imux kill`,
  `:kill-session` or Space s q ends it.
- A new shell starts in the folder of the pane it is opened from, not the
  session's. `pane.open` and a layout that say where still have their way.
- An address in mesh.toml no node can be reached at (`/ip4/…/udp/4001`
  without `/quic-v1`) is refused, saying why, as the file is read. It was
  taken before, and only calls to that peer failed. `/dnsaddr` names are no
  longer read: write the address, or its `/dns4` name.
- The mode on the bar and the status line follows the focused pane: a
  table choosing rows says VISUAL, a field being typed in INPUT. COMMAND
  stays COMMAND, its keys being the tiling's.
- The store's database is encrypted, its key in the system keychain. A
  plain one is encrypted as the store starts, and kept beside it as
  `store.sqlite3.plain` for you to delete. Without a keychain the store
  does not start unless systemd gives the key.
- Escape twice, quickly, leaves INPUT, as `$mod+Escape` does, for terminals
  that send `$mod+Escape` as a plain Escape. The program still gets the
  first. Not with `keys simple`, where INPUT is home.
- A mesh node's key is kept in the system's keychain on a machine with no
  YubiKey, no longer in an open file. A key already there is moved at the
  node's next start, and its old file put aside as `key.moved`, to delete.
  So are a joined network's private key (the configuration names it,
  `pnet = "keychain:…"`) and the keys of a CA in imux's own folder; a
  key file you name, or a CA folder given with `--dir`, stays files.
  With no keychain (most servers and containers) the node needs a YubiKey,
  or its key given by systemd
  (`LoadCredentialEncrypted=imux-mesh-node`); `--key FILE` still names a
  file.
- The iterm, nushell and chat panes draw their block headers, input box
  and completions with i3tui's parts, in the theme's colours; so do a
  terminal's line numbers and the strip over a program that ended.
  Nushell's headers say `✓` or `✗` too.
- The table, nushell and FDC3 channels panes and the scripts' widgets
  are drawn by i3tui's components. Copying in a table pane reaches the
  terminal's clipboard.
- The UI crates (`imux-ctm`, `ctm-core`, `ctm-data`, `ctm-app`,
  `ctm-widgets`) and `imux-rune` are gone from here: i3tui replaces them.
  The spans they timed are named for it (`ctm.render` is `i3tui.render`).
- The candles and ladder panes are drawn by i3tui's `Candles` and `Ladder`; the lines a source sends are the same. A ladder's `order` event now says the `qty` too, `+` and `-` change it, and `c` alone centres the ladder.
- The config read again brings its FDC3 channels in at once, unless the session has its own list (they used to wait for the next session).
- The session's FDC3 agent is i3tui's (`i3tui_fdc3::Agent`) in place of
  imux's own. Each pane is an instance numbered by its pane number, and
  a service or script that handles intents gets one above every pane's.
  The `fdc3.*` methods answer with `instance` where they said `pane`:
  `fdc3.channels` lists each channel's `instances`, `fdc3.join`,
  `.leave`, `.current` and `.intent.add` answer `instance`, and
  `fdc3.intents` lists each handler's `instance` and `app`. They still
  take `pane`, `terminal` and `app`, and take `instance` too.
- Raise ids are UUIDs, not numbers (`imux fdc3 result ID`, `raised ID`),
  and a handler is `{"appId", "instanceId"}`. A raise several take
  answers `choosing` with the apps offered; one that starts an `intent`
  block answers `launching` with the block's app (`ViewChart`) and
  `pane` with the pane it runs in. Errors use FDC3's names
  (`NoAppsFound`, `UserCancelled`, `IntentDeliveryFailed`).
- An intent's result is a context, `{"context": ...}`, `{"channel":
  ...}` or nothing; `fdc3.raised` gives it as `{"context": ...}`. Other
  JSON is refused.
- An `intent` block whose program never declared the intent within 30
  s is started again by the next raise; before, nothing more started
  until its pane was closed.
- A pane's intents go as soon as it closes, and a raise it had not
  answered fails with `IntentHandlerRejected`; `fdc3.intent.remove` no
  longer finds a closed pane's.
- Editing the config's `channel` blocks takes effect when the session
  starts again, no longer on `reload`.
- New users start with `keys simple`: no mode to learn first. Typing
  goes to the focused pane from the start and as the focus moves; every
  action is a `$mod` key (`$mod+Return` new pane, `$mod+arrows`, `$mod+x`
  close, `$mod+z` zoom, `$mod+1…9`), and `$mod+Space` is a menu of them
  all with their keys. The shell's Alt word keys (`Alt+b`, `f`, `d`) are
  left to it. `keys i3` in the config brings back i3's keys and COMMAND
  first, as before. RESIZE and VISUAL now leave with `mode "home"`, the
  mode a session starts in.
- With `keys simple` and `hints on`, the command line's row lists the
  basic keys (`Alt+Space menu · Alt+Return new pane · Alt+arrows to a
  pane · Alt+x close · Alt+z zoom`), each until it has been pressed three
  times. It replaces the start hint, which named `Alt+Escape`, a key the
  simple set leaves unbound.
- Get started and the guide's Basic, Intermediate and Advanced pages
  teach the simple keys, each level with the keys it adds; modes, `keys
  i3` and prefixes are Advanced. The menu's window group holds `undo`
  (`w u`), the simple keys' way to bring a closed pane back.
- The leader's panel writes each action's own key beside it (`open ·
  Alt+Return`), the `$mod` key with `keys simple`, to learn it by; a new
  `w` group holds the window's actions: close, zoom, float or put back, a
  new pane, its parent, its settings.
- The mode is no longer written in each pane's corner (`mode_chip off` is
  the default): the status line says it. A floating pane's corner is a
  blank chip, in the mode's colour when focused, to drag it by.
- One status line for the screen, as Neovim's `laststatus=3`, right above
  the `:` command line, which now has its own row: the mode written whole
  on a wide screen (`Command`, `Input`), its first letter on a narrow
  one; where the focused pane is in the tiling (`1>1>3`); its program and
  position. It is the new default (`statusbars screen`); the bar keeps no
  mode of its own with it. `statusbars off` gives back the old look.
- The status line's default segments are `mode pane | program position`
  (the new `pane` segment says where the pane is).

### Fixed

- A history entry put back into a pane whose program has ended is refused, as typing there is. It said it was pasted
- `pane edit`, `clear`, `buffers`, `blocks` and `scroll` refuse words after them. `pane edit -p 1; kill` edited and left the rest out unsaid
- A folder named with `%+` and a digit opens new panes in it, where its shell sends the name as it is
- Agents: the last line of a transcript counts without an end to it
- A pane opened by a command (`imux open`, `popup`, `exec`) has its own size from the start. Its program was told 80 columns by 24 rows first, and one that looks once laid itself out for that
- `set editor X; pane edit` on one line opens X, and two on one line open each its own
- `set` drops the `\` a replaced line's comment ended in, and no longer takes the next line of the config into the comment
- The input history keeps command lines sixteen times as long: up to 16 KiB as the shell sends them, each `%` and `;` as three bytes. One cut inside a character no longer ends in `�`
- Agents: what a message used is counted whole when its first line said only a part
- `cloud`: a state sent without its length is refused, not kept as an empty one
- `pane edit` opens the editor the config names now: one just set or reloaded was used only a second later
- A drag still going on as the screen is cleared, or another shown, chooses nothing of the new one, in copy mode and in an iterm, and says so. It copied the lines that took its place
- iterm: `o` on a block says why its output could not be paged
- `set` keeps its line apart from a config's last line that ends in `\`
- iterm: a drag copies every line it went over. Those that went by between two drawings, as the wheel turned fast or output came at once, were left out of the copy
- iterm: `Shift+click` copies what it chooses, as a drag does
- Copy mode: a drag whose first line left the scrollback copies the first line left whole, and a `Shift+click` after the selection went begins none elsewhere
- `mesh forward -R`: a connection the other side refuses to hand over (its rate limit, say) is closed at once. It was left waiting, and every later one was served only when the next came
- `dag`: a session renamed as a piped task starts no longer fails the plan with "streams were not connected in time"
- Copy mode: a selection dropped as the screen is cleared or another shown is said, not another line copied; a selection partly gone from the scrollback copies its first line whole
- `dag`: a run left with a damaged record is said
- Panes on an FDC3 channel that only listen hear the desktop's broadcasts again
  once the session or the desktop agent was started again.
- Copying a selection all of whose lines had gone from the scrollback copied
  another line: it is said instead.
- A dag plan piping a node's output into another task was refused with advice that
  was refused in turn.
- A request a session's older imux does not know is answered so, never by nothing.
- A session killed just after a plan's task ended or was tried again, or an agent
  was removed, could bring its pane back from the saved layout waiting at its
  gate for ever. The dag and agents extensions close such a pane as they start.
- A client whose terminal took no more output left the alternate screen, mouse
  and focus reports on as a signal ended it.
- `imux fleet tag` and `add --tag` took tags no selector can give (`a+b`, an empty
  one).
- `agent.answer` typed into the pane of an agent that had ended, and said it
  was answered: it is refused now. `agent.stop` leaves such a pane alone.
- A pane made smaller than its least size kept it only in the view shown when
  the session was restored.
- An agent started by a command with no `{prompt}` was not given its prompt,
  and nothing said so: `agent.spawn` answers with a `warning` now.
- What a pane wrote just as the store began to archive it could be missing from
  the archive.
- A plugin answering an `agent.` or a `perf.` method is left out, and said. It
  kept the agents or the store extension from answering anything.
- What a plugin's service publishes under a name that is not its own is logged as
  refused.
- A plan's task starting at the very moment its session is renamed runs. It could
  be given up as not run.
- Thousands of notes no longer slow a session down each second.
- An attached client whose terminal takes no more output ends when told to.
- `:uname "ann"` names you ann. The quotes were in the name.
- Chat, `share`d events and `mesh.say` reach a peer nothing had connected to
  yet: one with an `addr` in mesh.toml is called. They were lost, and nothing
  said so.
- A session no longer ends when the system has no more threads for it: the pane,
  program or task is refused. The extensions neither.
- `imux::task` in a pane (`pane: true`) leaves the pane to show how it ended. One
  that cannot start says so in a notice, and tells its `done`.
- zsh's prompt no longer grows by a mark at each Enter. The hooks work under
  `ksharrays` and `emulate sh`, and after `.zshrc` sets `precmd_functions` anew.
- The shell hooks print no errors where a prompt or a list of hooks is readonly,
  and zsh's are put back after `.zshrc` unsets either list or sets it anew.
- A mesh call made soon after a peer refused this node no longer waits 15 s, and a
  refusal is said as one (`it does not let this node in`).
- A mesh call, run or channel message past what a peer takes is refused by its size.
- A node is no peer of its own: its own invitation is refused, and not spent. A
  new peer's name is a word of at most 64 bytes. An enrollment code is as strict:
  its own node cannot join with it, nor a node whose key was revoked, and the
  code stays good.
- A program that inserts text (`CSI 4 h`) no longer writes over what is there, and
  one that opens the alternate screen without placing the cursor starts where it was.
- `w`, `b` and `e` in copy mode take a word whole where its line wrapped.
- `agent.result` gives a patch `git apply` takes, whatever git's settings
  (`diff.external`, `color.ui`, `diff.submodule`), its last blank lines kept; a
  binary file is named in it, not carried. An
  agent in a repository with no commit yet starts, without a worktree. One given
  a folder within a repository starts in that folder of its worktree.
- A node whose key was rotated is reached by its name before it is started again.
- `imux mesh proxy` finds a node with capitals in its name from a browser.
- A fleet source that hangs no longer keeps the other nodes from being used, nor
  does its program outlive the fleet, or a plan or an agent that asked it. Ctrl+C
  stops a plan that waits for one. `imux fleet reset` is seen at once.
- The finder lists the bash commands that begin with spaces or `#`.
- A message past 16 MiB between a session and an extension is an error to its
  caller, and no longer ends the extension: a wide `store.query`, or notes past
  that in all, which kept the store from starting.
- `run_shell_command` refuses `cwd` without `new_pane`; it ran in the pane's own
  folder.
- The fleet extension no longer ends when the system has no more threads for it.
- `imux cp` takes file names up to the system's own limit, and `--` before a name
  that begins with a dash.
- A failed `agent.spawn` says what it could not take away of its worktree.
- The secret a pane's shell signs its marks with is not exported with `PS1` under
  `set -a`, in bash or zsh.
- A session no longer ends when its log cannot be written, on a full disk.
- `set -e` in a bash pane no longer closes the shell at the first prompt after a
  status that is not 0.
- What a service, a peer or a file says is printed with its control characters
  written out, in every command's errors, `imux services` and `imux ext list`. A
  file's name in a copy from a peer could act on the terminal.
- Two `imux restore --replace` in one second each keep what they set aside. The
  second replaced the first's.
- bash's commands are still marked after a file is sourced that sets
  `PROMPT_COMMAND` (`. ~/.bashrc`), from the next command on, with bash 5.1 or
  later. They were all taken for one that never ended.
- A mesh request made after a peer's address was corrected calls the new one.
  It could fail with an older call's error.
- Several lines pasted into an iterm on bash are one block, with all they said.
  The first block ran on for good, and some of the output was not shown.
- `: ` on an iterm's empty box goes to the shell with its colon, as its guide
  says. `: rm x`, a line that does nothing, ran `rm x`.
- `Y` on an iterm's block copies its command. It copied its output, as `y` does.
- `imux forward` and `imux mesh proxy --via` say at their start that no peer
  has the name given. It showed only once something connected.
- A `:forward`, `:proxy` or `:cp` pane brought back after its session was
  renamed asks that session for the mesh's settings, not one that has taken
  its old name since.
- Output with no newline at its end stays shown in an iterm once the next
  command is sent, in a shell without command marks (`sh`) too.
- `chat; split h` runs both commands, and so does any other that takes text
  (`note`, `msg`) given none.
- An agent waiting for new text (`wait_for` with `fresh`) reads whole lines
  however wide the pane is, so a resize neither shows it old text as new nor
  hides new text. A prompt on the row of a line left unended is no new text.
- A pane the finder floated for a line goes back after a second one in it.
- A timezone offset with a letter such as `字` in it crashed the session.
- The saved cursor comes back past the edge of a pane made wide again, and a
  line that ended at a wide character stays one line.
- `:cp`, `:forward` and `:proxy` take a word in double quotes whole: a path
  with a space was cut in two.
- A terminal pane ignored what some programs send: the cursor saved and put
  back (`CSI s`, `CSI u`), wrapping turned off (`tput rmam`), the line-drawing
  characters (a dialog's box was `lqqqk`), `ESC D` and `ESC E`.
- `imux dag`: tasks skipped because another could not start were never said to
  be, so what waited for one waited for ever.
- `imux attach --view NAME` made a view of that name in each session switched to.
- Charts: `"clear": false` cleared, a candle whose high and low don't hold its
  open and close was drawn, and a ladder's side took any number of levels.
- `mesh_copy` for agents was stopped at five minutes, whatever `timeout_ms`
  said: it has its ten, and up to an hour when asked.
- A session restored while its script had an error lost the script's panes, and
  saved itself without them. Their places are kept till the script runs.
- A session whose name starts with a dash could not be started again, nor run
  what goes through another imux (a plan, a mesh call).
- With the focus on a pane's second place (`y`, `p`), `pane.list` named no pane
  focused and calls answered with a number no pane has.
- Underlines of another style (`4:3`) or colour (`58`) read wrong: none was
  drawn, or the colour's numbers changed the text. Struck-out text is drawn.
- A pane shown only in a second place (`y` then `p`, its own closed) was
  listed as on no workspace and in no view.
- A session named `restoring`, its layout kept in a file, stopped every
  command until that file was deleted.
- `imux backup` left out sessions with `.new-` in their name.
- What was written in a note dated ahead of the clock was lost.
- A typed line too long for the input history was kept in part.
- An extension's command (`:agent`, `:dag`) typed in a folder whose name isn't
  UTF-8 ended the session.
- `imux subscribe` and `imux channel` said nothing, and succeeded, when the
  session let go of them for reading too slowly. A channel ended at the first
  line that wasn't UTF-8.
- An edit to a note dated ahead of the clock was dropped once the note had
  been saved from elsewhere.
- What was sent to the `input` stream of a program that had ended was said to
  be taken.
- `!word` in the finder still listed the panes named so.
- `:services` showed plugins as `admin`: they're an `operator`.
- `imux ext enable` and `disable` dropped a comment beside `autostart`.
- `,` and `;` cut an extension's command short: `:fleet run a,b uptime` was
  refused, and `:agent fix it; kill` closed a pane. Such a command takes the
  rest of the line now: one chained after it (`dag plan.toml; workspace 3`, in
  a binding too) goes on a line of its own, or before it.
- MCP's `run_shell_command` waited out its whole time after a line the shell
  couldn't read. It's done at the next prompt.
- A method's `params` that aren't an object (sent as text, a list) were taken
  as left out, and the call done on the focused pane. They're refused.
- A character was lost now and then from output that isn't all ASCII (the space
  of `я да`), on the screen and in what is captured, copied and kept.
- `:chat` with a comma or `;` in its text says it all. What came after ran as a
  command: `chat hi,kill` closed the pane.
- `imux trigger` takes a comma in a value as the value's, never as the start of
  another command.
- A pane made narrower for a while (a pane opened beside it, a smaller screen
  typed in) keeps the ends of the lines on its screen.
- Ctrl+Z is no failure: no `✗`, no "failed (148)".
- `:pane edit` with no room for the editor leaves no copy of the scrollback in
  the temporary folder.
- `wait_for` with `fresh` finds text drawn above the cursor.
- Leaving a line the finder found puts its pane back where it was. It
  rearranged the workspace.
- A key bound to `exit`, `host switch` or `host view follow` that waits for a
  longer one acts for who pressed it, not everyone.
- `bring` with a floating pane focused moves nothing.
- A `:timer` ends when it is due while someone else types in another view, and
  `imux cmd timer cancel` stops it from anywhere.
- `bin ~/tools` and `bin tools` in the config find their programs again.
- `imux dag /dev/stdin` given a here-document in zsh takes its relative paths
  from the current folder, not `/dev`.
- `config issues` gives each line's own number and file when the config includes
  others, and lists the includes it couldn't read.
- Output in a pane no one is shown no longer keeps a session drawing.
- Bytes that are no UTF-8 show as `�`, a column each. They took none, and the
  rest of the line moved. A soft hyphen takes one too.
- The character after a half-width `ﾞ` or `ﾟ` wasn't drawn.
- `imux stream`, `subscribe` and `channel` say when their output can't be
  written (a full disk), and fail. `imux streams` escapes odd names.
- `imux send-keys '$mod+a'` is refused. It typed `a`.
- MCP's `wait_for` finds a prompt given with the space after it (`Password: `),
  and `fresh` no longer takes old text for new when the cursor moves up.
- A search in copy mode finds text that wraps, and `$` is the line's end.
- `imux backup` refused a config folder with a link round to itself, and kept a
  piece of a backup written into one of imux's folders.
- MCP's `new_pane` failed where the shell's files print something and then take
  their time.
- A config removed while a session ran was written again. One linked to another
  file with the same time wasn't read.
- `imux`, `imux new` and `imux tutor` with no terminal left a session running. They're
  refused.
- A terminal of 16 colours is sent its own colour codes, not those of 256.
- A candle at the last date there is cut its feed off, and a command's output on
  a full disk ended in a panic.
- A table or ladder line that was wrong partway left the pane showing one thing
  and saying another.
- A config line that isn't UTF-8 was left out unsaid, and a key bound twice was
  said on the wrong line after an `include`.
- A program that can't start says why: a script whose interpreter is gone, or an
  argument over 128 KiB.
- `:set` changed the wrong line when a setting's name began a line going on
  from the one before.
- A drag copied the wrong lines when output came before the mouse moved.
- An agent or a dag task that ignores the hang-up ran on after its pane was
  closed. It has two seconds to end, then it's killed.
- `agent.remove` took the worktree away while the agent was still writing in
  it.
- Tab in an iterm's box completed the wrong word inside quotes.
- Typing to a program that had ended was said to work.
- The chat took fewer than 4000 characters where they weren't ASCII, and
  `:msg` couldn't name an agent with a space in its name.
- A table with no rows left still named one on the bar.
- A note saved after the clock was set back lost the edit.
- A rename that couldn't move the saved layout left it under the old name for
  good, where a new session of that name shared it.
- A new shell, `imux open` and `imux popup` didn't work from a folder whose
  name isn't UTF-8.
- `imux new` with no name failed when several started at once.
- `imux ls` could remove the socket of a session just starting.
- `imux cp` changed links whose target isn't UTF-8. They're not sent, and it
  says so.
- `:exec`, `:popup` and an FDC3 launch from a pane whose folder was deleted
  ran in the home folder. They're refused.
- Copying an iterm block with no output emptied the clipboard.
- A pane the finder floated to show a line stayed floating once the line was
  copied.
- `view follow` asked someone following another view where they couldn't see
  it, and `view leave` answered in the view left.
- A client that left went on deciding the size of the panes it worked in.
- Two views of different sizes showing a pane no one had typed in sized its
  program over and over: the first to show it sizes it.
- `imux-store` held more and more in memory while its disk was full, and one
  started again forgot the panes archived for longer than `--event-days`.
- A narrow chat pane cut its messages: the text goes under the name there.
- The finder's lines of a pane that is no terminal go to the pane: the pick
  failed and left it floating.
- `imux mesh config show` says why when mesh.toml does not read: it said none
  is there. `imux mesh invite --minutes 0` is refused, not taken as 1.
- A drag in an iterm copies a line that wrapped as one, not cut at each row.
- A drag in an iterm copied nothing when its press and release came at once, as
  over a slow connection.
- A feed pane without the focus was told of neither the wheel nor the click
  that gave it the focus.
- `pane.read` gives what a script's pane and the chat show (the chat's private
  messages left out): it said they show no text.
- `timezone` was not the bar's clock's nor the chat's.
- The wheel did nothing over a nushell pane that was not focused.
- In the nushell plugin, `imux keys` and `imux read` with no `-p` meant the
  pane nushell runs in, not the focused one as `imux send` does.
- A script's pane open while the scripts ran again (`:reload`) kept what the
  ones before drew until a key or a resize, and one with an `every` under
  250 ms was drawn four times a second at the most.
- A paste did nothing in a nushell, table or channels pane: it goes into the
  box or the form's field.
- A nushell value with a `time` column was drawn newest first whatever order
  the line gave it.
- `pane.read` of a table with a time column and no sort chosen gave the
  source's order, not the newest first as drawn.
- `sort` and `hide` in a table take a column whose key has spaces.
- `make systemd` with another `PREFIX` or `BINDIR` installed a unit that ran
  `~/.local/bin/imux`.
- The channels pane kept listing the intents of a pane closed.
- `imux fleet --inventory FILE add` left the file out without a word: it is
  refused.
- `:!` and `exec` in a pane on `ssh web1 -p 2222` ran on port 22: ssh's options
  after the host are kept too. `et -p 2022 web1` was on a host `2022`.
- An iterm's Tab put a space after a word completed in part, and its output read
  back moved up as a command wrote.
- A held pane whose program ended went on showing its progress.
- Detaching from a session renamed since said its old name.
- The wheel did nothing in a held pane whose program was killed with the mouse
  on.
- `imux keys --config FILE` was refused, and `imux progress error 150` was not.
- `:tutor next` typed at the menu's lesson went over the next one too, and
  `:tutor` did nothing for a tutor hidden.
- Copy mode's `e` stayed on a word ending in a wide character.
- With `mdns = true` a node started before there was a network stayed off.
- Ctrl+\ in a plan task's or a mesh run's pane ended it, though its program
  handles it.
- `:cp` takes `~` for the home folder: `:cp web1:/srv/app.log ~` made a file
  named `~`.
- `imux cp` of a folder stopped at the first file it could not read: it says
  so, and sends the rest.
- `imux mesh stream` of a pane that isn't there says so, not nothing.
- `imux cloud`: a `TF_VAR_name` of the person's own named the servers; a relay
  not finished was told to the nodes under an ID it doesn't keep, and removing
  another one could make its server.
- `imux cp` of a link landed under its target's name, not the link's.
- `imux cloud add relay eu eu` paid for a relay it then left with the wrong
  key: refused before anything is made.
- Eight MCP tools had no title nor hints, so a client took those that only
  read for destructive ones.
- A note's editor closed, then brought back by `undo` or with its session, had
  an empty file, and saving it wrote over the note.
- A command brought back started in the folder it had gone to, not the one it
  was started in: its own `cd web` failed, or went one folder too far.
- An agent's or a plan task's pane brought back by `undo` never started; it
  asks for Enter now.
- A plan's `y/n` question stayed when the dag extension ended, answered by
  no one.
- `imux rename` left an open `:mesh` tree frozen: it closes, to be opened anew.
- An invitation to a node on a private network could not be accepted.
- A peer's `revoke` could bar the CA whose revocation lists a node takes.
- A store started again archives on the panes the one before it did.
- `:chat` brought back by `undo` has the line not sent yet.
- `imux stream --send` to a stream only read says so, not that it was sent.
- `imux capture | head` ended in a crash message.
- `imux mesh key seal --slot` was not read: the key went to slot 9d.
- Ctrl+C on nushell's `imux sub` ends its subscription at once, not at the
  topic's next message.
- An FDC3 app started from a nu pane follows that pane's channel.
- Candles named by a time of day or a number: a night's `00:00` went before
  its evening, a second day's `09:30` over the first's, and past a day of
  numbers they were out of order. A pick says the time as the source does.
- A feed pane drawn at two sizes (two views, the map's preview) lost what was
  past the smaller one's edge.
- An `imux` run in a nu pane was about session 0 and its focused pane, not
  about the pane it runs in.
- A nu pane following a channel missed a context that came while its line ran.
- `r` on an iterm block typed its command into the program running.
- A nu pane's wheel turned past the first line had it all to turn back.
- A search typed in what a held pane's ended program left closed the pane.
- A table, candles or ladder pane fed with no one looking took more and more
  memory.
- A script's `imux::progress` named as its `imux::task` ends with the task's
  program, and a script's program is answered when too many calls wait.
- `imux cp --force` over a private file: others on the machine could read
  the new one as it was copied, and what was left of a copy cut short.
- `imux cloud remove` cut short, or with no session to tell, is finished by
  running it again.
- A layout saved under a name an older imux takes since is kept, as `NAME-before`: it was
  written over.
- The container image keeps notes in a volume of their own,
  `/home/imux/.local/share/imux`: they went with the container.
- A pane closed as `imux fleet run` opens the rest takes its own node out of the run,
  not every node.
- An extension switched on or off no longer runs the scripts again, in this session or
  the others: the programs they started go on.
- `:fleet attach` works for a node reached over the mesh.
- A fleet source that hangs no longer holds up the other nodes, and a node missing
  because its source did not answer is said so.
- `imux mesh accept` and `join` check the role, the name and the key before the code,
  good once, is used.
- A folder copied where one of its paths cannot be written lands all the rest.
- A copy cut short twice goes on from all it had.
- `pane.closed` shared over the mesh reaches the peers, and shared no more is still
  heard by the node.
- Agents and runs are found again in a session slow to start.
- A pane whose program lets go of its terminal and runs on (`exec >build.log 2>&1`)
  stays until the program ends: it was closed after five seconds, the program killed.
- Agents brought back on a busy machine are let run once they are ready, not left
  waiting.
- What is copied while a pane writes is what was selected.
- `imux ext enable` and `disable` reach every session running.
- A session not kept is not renamed onto a name with a saved layout.
- Two `imux` started at once both attach.
- A node whose key is on a YubiKey renews on that one, whichever others are in, and
  tries a refused PIN once: `imux mesh unlock` takes another.
- `imux mesh key new --yubikey --force` checks the PIN before the old key goes.
- Ctrl+C in `imux cloud` waits for OpenTofu to hand over its state: servers made
  were left unknown. A state older than the one kept is never taken for newer, and
  the person's own `TF_*` settings are not its.
- The first `imux ls` after a session was killed lists its saved layout.
- `imux NAME enable` and `disable` reach every session running.
- A fleet source that does not answer keeps the nodes it had and is asked again, and
  a run on `all` or a tag says which sources are missing.
- A copy made while a client is behind reaches its clipboard once it catches up.
- `imux search` takes its model once it can be had: a session begun offline searched
  by words for good.
- A chat message too long is refused, not cut.
- `imux mcp` never takes another session for the only one when one is busy, and finds
  a `--config` given relative to its folder.
- A message too big for a mesh channel is left out, and said; the channel goes on.
- `imux subscribe` and `publish` fail when what the session says cannot be read.
- A nushell pane shows values past 10 KiB: they were shown as nothing, as if the
  line had none. A line that runs over two minutes is waited for, not told as failed.
- Stopping a line in a nushell pane stops the programs it started, and closing the
  pane runs none of the lines still waiting. `:stop` with nothing running leaves its
  variables alone.
- `imux mesh login` refuses a person's chain that has ended, and says how long the
  session really lasts; `imux mesh ca sign` signs for no longer than its CA lasts.
- A revocation list taken by another session, or named in `mesh.toml`, is told to the
  peers connected already.
- A peer's end is shown anew once its certificate is renewed.
- A script's program that ended no longer counts as listening.
- A forward whose mesh connection failed lets go of its place.
- `imux mesh key rotate` keeps the new key when the node is slow to answer: the
  peers were handed a key that was then thrown away.
- A revocation is told to be unsaved, and saved again until it is; one made in
  another session is no longer missed when the store does not answer.
- `imux mesh peer rm` in a session whose store is not the one running reaches the
  session whose store is.
- An invitation accepted by a node that could not then be added says so.
- `imux stream --send feed` fails when the pane did not take every row.
- An agent's transcript has no gaps when it writes faster than that is kept.
- A session started before the keychain takes the database another made since: its
  notes were said to be deleted.
- Agents and plans running are kept when the session is slow to answer as their
  extension starts again.
- `imux notes-export` fails when a note could not be read.
- `imux cp` without `--force` leaves a file made at its target meanwhile.
- A mesh peer taken away, or its role lowered, in one session is so in every
  session of the machine: the others let it go on with its old rights until
  their mesh was reloaded.
- A mesh configuration the node was too busy to take is given to it again.
- `imux mesh invite` and `imux mesh peer add` refuse a key revoked here: both
  sides were told it had joined, and it never got in.
- `imux stream --send input` and `imux mesh stream NODE input` fail when the pane
  did not take all of it.
- The end of a task's output is kept when what reads it is slower than the task:
  up to 80 KB of it was lost as the task ended.
- `imux mesh run --tty` keeps the end of the output and the exit code when a key
  is typed as the program ends.
- A mesh peer taken away that is a hub still is let in as one.
- An agent's question asked twice just the same is answered twice by `[[auto]]`.
- A pipe of `imux dag` holds a task back while the one reading it is behind, as
  a shell's does: a slow reader missed lines, the run said to have gone well.
- Two clients of different sizes following a view nobody is in no longer
  resize its panes at every frame.
- `imux forward` of a UDP port goes on past 64 clients a minute (a resolver has
  one a lookup), and no longer takes the places of the TCP forwards.
- `:find` lists a history line such as `: > app.log; ./run` whole.
- `imux dag`: a task tried again is given all its pipes carried, up to the
  16 MiB kept. Past 4 MiB the run stood still for 30 s and the rest was lost,
  as was what it had not read when it failed.
- `imux dag` says when a pipe's file takes no more (a full disk), and the run
  fails. The rest was lost with nothing said.
- An agent's name can be used again after its worktree could not be made.
- `imux notes-export` leaves no part of a note behind on a full disk.
- `imux forward` and `imux mesh proxy` through a session's node work on after
  the session is renamed. Each new connection failed until they were restarted.
- MCP: `run_shell_command` and `wait_for` wait on through a rename. They failed
  with the command still running.
- What is in an iterm's box as a program asks for a password is set aside and
  put back after. It was sent joined to the password.
- A new zsh or fish pane has its hooks after a cleaner emptied `/tmp`.
- `--die-with PID` ends the session once it has been renamed too. It ended
  whatever session had the old name, and never its own.
- Mesh: a viewer no longer reads the audit log out of the store's events.
- `imux store --archive-mb 0` keeps all output. It deleted it.
- `imux backup` leaves out the programs `imux cloud` downloaded.
- `agent.result` says when an agent's worktree cannot be read, in place of no
  changes.
- An iterm hides a password typed to a program that does not echo it. It was
  drawn in the box, and in a shell without command marks it came back with Up.
  What was typed of one goes with Ctrl+C.
- An iterm on a shell without command marks lets a program that reads key by
  key (`ssh`, a REPL) have the pane, as one with marks does.
- Tab completed by the shell in an iterm no longer takes a right prompt or a
  suggestion into the line, and a second Tab at once works.
- `imux mesh join` with an enrollment code checks for a session before the code
  is used, and keeps what the code gave when joining fails after.
- `imux mesh ca sign` and `ca revoke` refuse when the CA's certificate has
  ended: no node took what they made.
- `imux mesh key import` refuses when the node's key is on a token. It said the
  key was taken, and the token's was used.
- `imux cloud` says when the session's node must be started again to take its
  relays.
- `imux cp NODE:DIR .` says which files it could not bring (a name with a `:`
  or a `\`, or not UTF-8) and fails. It left them out and said all was well.
- `imux cp` copies a file of 64 GB and more, and finds chunks it has already
  for one of 2 GB and more.
- Mesh: a folder taken out of `[files]` ends the transfers open from it at the
  reload.
- What a script's timer does, a config changed outside imux and the warning
  before an unshown pane closes are drawn at once in a quiet session.
- `:view follow NAME` answers the one who asked. Its answer was shown to NAME.
- `:pane edit` says why when it cannot write its file.
- An `imux restore` cut short twice no longer loses files of yours: the
  second undo could take the ones already put back for the backup's. One on
  a machine whose keychain is locked or missing is refused with nothing
  changed. It left every `imux` command failing until a file was deleted by
  hand.
- A viewer no longer gets messages meant for one person: they came in
  `notice.list`, and as they were sent to one listening to `chat.say` or
  `notice.posted`.
- A pane stays on a channel of the session's own when the config is read
  again before the store has brought the channel back.
- An intent raised to a handler that closed while the person was picking it
  comes back `unraised`. The pane that raised it was told nothing.
- `nohup imux dag PLAN` runs on when its terminal closes (Linux). Ctrl+C on
  a plan lets what its tasks write as they end through its pipes, and skips a
  task waiting for approval, no longer "refused".
- A fleet run is not forgotten while it runs, however many come after it, nor
  when the session is renamed.
- Mesh: a peer typing by a command line (`pane send`) is told of and held to
  its typing rate. What a revoked peer sent and was still waiting is dropped.
  A service taken out of `[forward]` closes the forwards to it at the reload.
- An agent's time budget goes on over a restart of the agents extension. It
  began again.
- `imux rename` takes the store's history with it: searches and `:output` found
  none of it after, and a new session of the old name got it. The panes being
  archived go on being archived.
- `imux rename` says so when the saved layout did not move with the session.
- `imux kill --keep` ends a session begun while the keychain was locked, as the
  guide says, and its layout is back with the next. It refused, giving a
  wrong reason. Such a session now says that it is not saved.
- `store.watch` refuses a pane that is not there.
- An extension's log keeps its size limit after a rename.
- `:view follow` no longer waits on a view that only a read-only client shows,
  and `note.deleted` is told to a listener to it alone.
- A config line that does not read no longer stops a session from starting:
  it is left out, and a notice says which and why. A reload still refuses a
  config with a bad line while the one in use has none.
- A bug that panics while a screen is drawn no longer ends the session and
  every program in it. The screen says so, and a notice and the log say where.
- Closing the last pane by hand says first that it ends the session and
  forgets its layout, which `undo` cannot bring back.
- `imux run undo` with nothing to undo fails. It said it went well.
- The end of a `:dag` run, and an agent that needs you, are notices. They
  went to the bar, which shows no such thing.
- So are the end of a fleet run, naming the nodes that failed, a message
  from another node (`mesh.say`), and a peer that begins to type into a pane.
- `--event-days 0`, and the store's other limits, keep everything. They
  deleted it all.
- An unknown `/command` in the chat's pane is refused: `/mgs bob …` was
  said to everyone. A viewer no longer reads back messages for one person.
- `:popup COMMAND` runs in the focused pane's folder, or on its host over
  ssh, as `:exec` does. It ran where the session was started.
- An agent asked for with a worktree on a node is an error. It ran there
  with none.
- `imux run` fails when the extension whose command it ran refuses
  (`imux run "dag x"` with no such plan).
- The last thing the desktop's FDC3 agent says before it hangs up counts: a
  raise's result sent then was dropped, and the raise failed.
- A program an `intent` block starts that ends before it takes the intent
  fails the raise then, not 30 seconds after.
- The context an FDC3 app opens another with (`open`) reaches the app
  opened: its pane took it before the app was up.
- A pane whose raise waited, for the person's pick or for a program started
  for it, is told `unraised` and why when nothing takes it in the end.
- An FDC3 app in a pane that asks which apps take an intent (`findIntent`)
  hears of the desktop's as well as the session's.
- An FDC3 app in a pane can open an app only the desktop knows. It was told
  `AppNotFound`.
- A pane's program that ignores the hang-up is killed when its session ends.
  It went on running.
- With the node's key on a YubiKey, `imux mesh run`, `cp`, `forward` and the
  like go through the session's unlocked node. They went out with a key no
  peer knows, and were refused.
- `imux call fdc3.current '[]'`, or any FDC3 method given a list, ended the
  session.
- A second FDC3 intent that asks which handler takes it no longer cancels
  the first, nor closes what you have open: it is asked next.
- An FDC3 intent raised to an app of the desktop's by name reaches it, and
  not a pane that has the same number.
- A pane on an FDC3 channel the config no longer has leaves it at the
  reload, and an extension's intents go when it does.
- `imux mesh` commands given `--key` or `--config` go through the session's
  node when it has that key and configuration. A second node of one key
  could be cut off behind a relay, or cut the session's off.
- `imux cloud` could crash as it ended, its work done and kept, and be
  taken for failed.
- A node behind a relay asks for its place again when the relay restarts or
  was not up yet, where it stayed out of reach until its own restart.
- A node with a certificate shows it to its relays and bootstrap nodes as it
  connects, so one that knows only the CA's root serves it; it was dropped
  as a stranger.
- `imux mesh join` and `imux mesh leave` run on a mesh already joined wait
  for the node's port to be free again, where they could leave the mesh off.
- `imux new` on a busy disk no longer fails after five seconds with the
  session starting behind it: it waits, and says so.
- A link, a copy or a source chosen with the mouse in a table or a widget
  that already has the focus acts at once; a source chosen so did nothing.
- The time a running command has taken moves on by itself in an iterm's
  header, where it stood still until something else was drawn.
- A pane's startup script no longer loses its tabs when the shell's own
  files take over a second of work: it went in before the line editor
  was there, taken for a prompt.
- Mesh, a second bug hunt:
  - A peer can no longer have a shared file swapped for a link while it
    is sent: each file is sent from the one it walked, opened without
    following a link.
  - A file copied over a private one keeps it private (0600 stays 0600);
    an identical file another user owns is no longer an error; a copy
    to a bare name (`imux cp node:/a/file name`) lands.
  - The CA's revocation list spreads to every node, not only those that
    know who published it. A peer's `revoke` never bars a CA's key, and
    `publish = ["*"]` no longer lets a peer revoke: only a named
    `revoke` does.
  - A peer's new key revoked after a handover no longer lets its old key
    back in; a backdated handover waits a day as any other; only peers
    of the file hand their keys over.
  - Refused events are written to the audit a line a while for each
    peer, their topics cut short; a chain sent again is not rebuilt nor
    audited each time; renewals are audited; a run's window sizes are
    taken a while apart.
  - A node that cannot start stays up, off and saying why, so `imux
    mesh leave` and `mesh.join` can put it right.
  - mesh.toml is saved in a folder that is a link or 0755; the comments
    before a key taken out are kept.
  - A listen address the node cannot listen on (old QUIC, no transport,
    TCP and WebSocket on one port) is refused when written, not when
    the node starts; `issuer` and `ca_most` are refused without
    `ca_root`.
  - `-R` forwards close connections none took within 10 s.
  - The backlog: a run on a node too old for one stream reads its
    output until it goes quiet, not a fixed 200 ms after its exit; a
    node's chain refused by a peer of no `[ca]` is not presented again
    on every call; `mesh_forward` and `mesh_copy` refuse a node not
    known here; each entry a transfer lands counts 4 KB against
    `[files] most`; a pipe where a file lands is never waited on.
- A mesh change saved with no store running (a peer added, a join)
  wrote mesh.toml afresh, its comments and order lost: it is now changed
  in place, what did not change kept as written. A pattern in
  `subscribe` or `share` says which key it is in.
- The mesh: a peer putting files could land one through a link it
  planted meanwhile, or read through a link at a part's place; a file
  whose chunks were all somewhere in the old one was kept as "the
  same"; names with `:` were left out of a folder unsaid. A revocation
  list signed by a CA revoked since was taken, and one dated ahead of a
  slow clock refused. An issuing CA could sign people; a handover dated
  ahead kept its old key in for good. A renewed chain was lost at the
  next rebuild; an accepted invitation could be dropped. `mesh.rotate`
  with a wrong parameter, or the `:mesh` pane closing, ended the node.
  `mesh_copy` could write into the MCP server's folder, and
  `mesh_forward` answered a forward refused as listening.
- In an iterm, what the shell wrote at its prompt with no command run
  (zsh's `[1] + done sleep 1`, a list of completions) was hidden under
  the box, then taken for the next command's line: zsh's and bash's
  prompt now starts with its mark (OSC 133;A), so a prompt drawn again
  says where it begins, and what was written above it shows.
- The explorer's filter searched the folder below after `-` moved the
  root up while its index was still being read; an answer for the old
  root is now dropped and the new root's read.
- A chain that goes to a pane before its kill (`workspace 2; kill`) ran
  unasked when nothing was focused; it is asked about now.
- A pane's own command that closes, answered `y`, runs for that pane as
  it would have unasked.
- Dragging a pane locked in place said its refusal again at each move
  and ended as a click, putting it in INPUT; the drag now holds nothing.
- A follow question was left open (or closed) by another asker's
  leaving; each asker's question is its own, closed as they go or ask
  again.
- A pane changing on a hidden workspace (a table fed by a feed) kept
  the session drawing every frame for nothing; only what a view shows
  asks for a frame, and a view swapped out (another client's) is drawn
  when what it shows changes.
- A table too short for its menu (three rows) wrote past its pane on
  the Alerts tab, and crashed the session when drawn for the map's
  preview or a pointer pane; it now draws inside.
- In the market demo, picking an FX pair sent the other tables to the
  first pair with the same base currency (USD/CAD to USD/JPY): every row
  is now an `fdc3.instrument` with a ticker of its own.
- A pane on a channel that a reset or a load took away stayed on it,
  unseen, still following; it is taken off, and the channel's contexts
  forgotten.
- Sorting a table down put the rows with an empty cell first; they are
  last both ways.
- A number too wide for its squeezed column showed its first digits
  (`6120` for `61200.5`); it shows `#`s now.
- A table fed many lines at once re-sorted all its rows for each line;
  a chunk is applied together, and a sort works out each cell's key
  once.
- A one-line command with a tab, sent from an iterm's box, had the
  shell complete on the tab; the tab now goes in as typed.
- `imux task-wrap --split` never returned while a program it started in
  the background held its output open; and a red stderr chunk could
  colour stdout written between its parts.
- Closing a pane could stall the session for up to 200 ms while its
  program was killed; the kill is done on a thread of its own.
- Where there is no `/proc` (macOS), an iterm ran `ps` at every frame
  while a command ran; the answer is kept for two seconds.
- The guide's topic pages taught i3's keys (`Space l x`, a pane starting
  in COMMAND), which do nothing under the default simple keys: they now
  name `$mod+Space …` and the simple keys, with i3's as the option.
- A viewer can no longer read back what was typed (passwords at a
  prompt too) through the store's `store.typed`: it needs an operator,
  as `input.history` does.
- A follow request no longer closes what the followed person has open
  (their `:` line, a y/n question): it is refused as busy. Its first row
  is Refuse, so an Enter meant for the shell lets no one in, and the
  question goes when the person asking leaves.
- The explorer reads the disk on threads of its own: a folder on a slow
  or hung mount no longer freezes the session. It says `reading…` until
  the disk answers.
- A chooser whose rows change while it is open (the Sessions list) keeps
  its selection on its row: Enter no longer switches to the session
  below one that dropped out.
- In `explode` view, a click inside a pane of a container is the pane's
  again (focus, wheel, the mouse for its program, a floating pane's
  grip), not the container's.
- A key is read in the mode of the view it types into, not the view
  drawn last (`option_as_alt` on a Mac with two views).
- Under the simple keys, Alt+i reaches the program (nano's) in INPUT,
  as the shell's other Alt keys do.
- `:reload` from `keys i3` to the simple keys leaves COMMAND for INPUT,
  in every view: COMMAND's plain keys no longer run while typing.
- `keys tmux` works again under the simple default: it is `keys i3`,
  COMMAND first, with tmux's letters.
- The close question: a chain that moves the focus first (`focus left;
  kill`) is asked about by what it runs, not by the pane focused now; a
  chain with a kill and nothing focused runs the rest; a pane's
  `define` chain is asked about once, whole.
- The basic keys' hint line (`hints on`) is never drawn over a pane's
  last row when there is no status line.
- A pane locked in place, refused a lift by its grip, leaves nothing
  half lifted.
- The view a place (a pane shown twice) was last worked in is kept while
  the place is open.
- `:tabc` (close workspace) closes every pane again with the close
  question on: the question is asked once for the command a person ran,
  never for the kills it runs itself. `y` runs it only while the focus is
  still on the pane asked about, and a locked group is counted whole.
- A size chosen for a pane under its minimum is each client's own:
  another client's resize no longer drops it.
- A `statusline` of one's own without `mode` leaves the mode on the bar
  instead of showing it nowhere.
- With `keys simple`, a `passthrough` program (nano by default) no longer
  takes `$mod+Space`, the way to every other action; notes, menus, help,
  the tour and `imux keys` name `$mod` keys and `$mod+Space`, never keys
  that would be typed into the pane; a prefix `$mod` keeps i3's letter
  keys; a key a `keys` preset bound and the config binds again is not
  said to be bound twice; `SPC w SPC` switches the focus between the
  floating panes and the tiling.
- A note naming a `$mod` key no longer names one that is not bound
  (`Alt+?`, `Alt+Shift+a`): it names the command instead.
- Two programs writing one table, chart or ladder at once no longer
  corrupt each other's lines: each connection's unfinished line is kept
  apart, and dropped when it disconnects.
- A table's cursor stays on its row when the sort changes (`s` in the
  menu or on a heading, `:sort`), as it does when rows change.
- Rows sent without a key no longer merge into another row after a
  removal, nor into a row named by the key their place would give.
- An upsert refused part way sorts and counts the rows it took.
- A table fed with no client attached no longer piles up its trend
  cells' flashes: those ended, or of rows gone, are forgotten.
- `:hide` keeps a table's cursor on a column shown.
- `fdc3.intent.remove` (and `x` in the channels pane) takes away the
  intents of a pane that has closed, instead of saying "no pane N".
- `fdc3.channel.add` and `fdc3.channel.edit` refuse a description of more
  than 256 characters or with control characters, as they do a name.
- Tab in an iterm's box keeps `~/` as home when it completes a path
  under it, instead of escaping it to `\~/`.
- Text pasted into an iterm's box no longer carries escapes or other
  control characters to the shell; its tabs and line ends are kept, as a
  terminal's paste keeps them.
- A startup script waiting for a slow shell is no longer typed onto a
  line half typed meanwhile: it waits for that line's Enter.
- On Linux and the BSDs, a shell's children that `/proc` cannot tell are
  asked of `pgrep`, as on macOS, so a startup script never goes to a
  shell still reading its files.
- Closing a held pane long after its program ended no longer hangs up a
  process group that may by then be another program's.
- A found output line beginning with `-f ` is shown whole, no longer
  read as the flag that floats its pane back.
- The input history no longer records keys and lines that never reached
  the program.
- `pane send` and `pane.type` into a program that has gone say so,
  instead of reporting success.
- A command, key or pane new to a full usage book (500 names) is kept,
  the least used of the others going in its place; when the others were
  all used once or more, the newcomer itself was the one dropped.
- A `channel` or `intent` block inside an `os` block is read as a block:
  its `}` no longer ends the `os` block early and gets the config
  refused, and `:set` no longer takes the block's lines for top-level
  ones.
- A `set $var` inside an `os` block is read by that block's own lines
  after it, instead of the value set before the block.
- `:set` keeps the indent and the comment after the setting's line it
  changes, and comments out a later line of the same setting where it is
  instead of deleting it.
- `move container to workspace N` keeps a floating pane shown fullscreen
  on the workspace it goes to, as i3 does and as a tiled pane already
  did.
- A size chosen under a pane's minimum (RESIZE, a border dragged) is
  kept for each place the pane is shown in: a second place of it (map
  `y` then `p`) no longer wiped it, which got the next change refused
  for no room.
- An undo refused for no room no longer ends a pane another view still
  shows.
- The Sessions list no longer holds up the session while it asks the
  other sessions what they are (two seconds for each that hangs, every
  frame): they are asked on a thread of their own, every two seconds at
  most, and the list shows what they said last.
- A session's layout is made JSON only when something may have changed
  it, no longer every two seconds whatever happened, and written (with
  its `fsync`) on a thread of its own, so a slow disk never holds up
  the session. A layout that cannot be made JSON is told on the bar and
  logged, as a write that fails is, instead of left unsaved without a
  word.
- `usage.panes` is published (and so kept by the store) only when the
  use it reports changed, not every ten seconds: an idle session no
  longer adds a row each time, some 260,000 over the store's 30 days.
- The session no longer keeps, for ever, which view each closed pane was
  last worked in: what it kept by a pane goes with the pane.
- A connection whose frame claims a large length (up to the 64 MiB
  most) no longer has that much memory taken before its bytes come: the
  frame grows as they are read.
- What was typed into the terminals (passwords at a prompt too) is no
  longer a viewer's to read: the `input.history` method, `imux history`
  asked as a request, and the `input.history` topic need an operator. A
  viewer subscribing to the topic is refused, and one subscribed to
  `input.*` or `*` is never sent it.
- A folder said by OSC 7 with more `;`s or bytes than the terminal keeps
  of one escape (16 parts, 1024 bytes) is no longer taken cut short, as
  another folder; a notice (OSC 9, 777) cut short ends with `…`.

## [0.0.5] - 2026-12-25

A notice ahead of the next release; nothing else is changed since 0.0.4.

**If you run a mesh, read this before you upgrade past 0.0.5.** The next
release moves the mesh from libp2p to WireGuard. Nodes on it and nodes on
0.0.5 or older cannot reach each other, so:

- upgrade all your nodes together, relays first;
- not over the mesh itself: a node upgraded that way is out of reach until
  this side is upgraded too. SSH, say.

Keys, peer IDs, certificates, revocations and `mesh.toml` stay as they are.

### Added

- `imux mesh status`, `enable` and `start` say so.

Built for Linux only. On macOS, Windows and FreeBSD stay on 0.0.4, or
`cargo install --locked imux`.

## [0.0.4] - 2026-12-16

The first release whose crates are on crates.io: 0.0.3's publish failed
there.

### Fixed

- The release: crates.io refused `imux-mesh` (a patch to libp2p-swarm
  gave a lock no published crate could have), and the AUR step named an
  action version that does not exist.
- `imux cp`: files of about 16 MB and more lost chunk reuse and `--from`;
  two copies to one file could publish half of it; a sender could list
  chunks without end; thousands of refusals failed the copy; a file made
  runnable since kept its old mode when its content was the same.
- `imux mesh key rotate`: the new key is kept before any peer hears of
  it, and lands in the file `--key` names; the node takes one handover at
  a time; the old key is let go when its week ends.
- A key revoked, by the CA's list or `mesh.revoke`, closes the sessions it
  signed that were admitted already.
- `imux forward`: UDP associations let go when finished, one slow client
  no longer holds up a port, a closed forward's socket file no longer
  refuses the next, and accept errors no longer spin.
- `imux agents` never reads Claude Code at work (a todo list under its
  spinner) as waiting, and matches its words whole.
- The `/` finder finds a named pane by its title again.

## [0.0.3] - 2026-12-16

### Added

- `imux cp` and `imux mesh cp`: files and folders between nodes over the
  mesh, content addressed (BLAKE3 chunks cut by content), so a copy sends
  only the chunks the other side lacks, resumes where it stopped, and can
  take chunks from several nodes at once (`--from`). A node shares only
  the folders its `[files]` lists. Progress shows in the terminal, on the
  pane's bar and in `mesh.transfers`; `:cp` and the MCP tools
  `mesh_copy` and `mesh_transfers` start and list them (#43).
- `imux forward`: a port here reaching a service on a node, `-R` the
  other way, Unix sockets on either end and UDP. Forwards come back with
  their session; `:forward` and the MCP tool `mesh_forward` start them.
  A node forwards only what its `[forward]` allows (#42, #44).
- `imux mesh key rotate`: a node takes a new key and its peers follow,
  keeping its role (#4).
- A node's own key can live on a YubiKey (`imux mesh key token`): the
  node starts locked, and `imux mesh unlock` has the key sign a day's
  session for a key kept in memory, renewed with a touch (#24).
- The `:mesh` tree shows each node's newest fleet-wide events (#23).

- Token budgets for agents: `token_budget` for each agent and
  `total_token_budget` for all of them, counted from Claude Code's own
  session files. `agent.list` shows each agent's tokens (#27).
- Packages beyond the release: a Scoop bucket (`rangertaha/scoop-imux`),
  a Nix flake, winget manifests and an AUR `imux-bin` PKGBUILD in
  `contrib/packaging` (#30).
- A Neovim plugin (`contrib/nvim`) moves between Neovim's windows and
  imux's panes with the same keys, as vim-tmux-navigator does (#28).
- `imux fleet add`, `tag`, `untag`, `remove` and `reset` change the
  fleet's inventory. The store keeps it from the first change and every
  session uses it; only an admin can change it (#26).
- The performance gate types with 24 panes printing and checks key to
  frame at p99, and checks memory per pane of each kind and that it
  doesn't grow (#19).
- A container image with each release, `ghcr.io/rangertaha/imux` for
  amd64 and arm64 (#31).
- `imux`, `imux-mesh` and the patched vt100, rune and libp2p-stream (as
  `imux-vt100`, `imux-rune`, `imux-libp2p-stream`) are published to
  crates.io: `cargo install --locked imux` (#29).
- A cluster test (`examples/cluster`) runs in CI, and `cluster.sh
  measure` reports a cluster's memory, CPU, traffic and timings (#20, #21).
- The book: a page a topic in four parts, a Tables and charts chapter,
  pictures and recordings as SVGs drawn from a real session, and the
  keys, commands, settings and MCP tools pages made from the code (#7, #35).
- Tables on an FDC3 channel follow each other: a row picked in one moves
  every other table on the channel to the same instrument's row, on any
  workspace. The market example (`examples/market`) gains Fundamentals
  and News tables, all on the channel.
- The agents video: real Claude Code agents recorded with OBS
  (`make video SCENE=agents`), played on the agents page; and recordings
  of the trading desk and of a cluster joining a session (`make
  cluster-cast`) (#40, #41).

### Changed

- imux is now licensed under the GNU GPL, version 3 or later
  (`GPL-3.0-or-later`), every crate of the workspace with it. Releases
  before 0.0.3 stay under the MIT license; the vendored crates keep
  their own.

- CI runs with each release's tag (or by hand), and the release
  publishes nothing unless it passes.
- `/`, the panes list and the finder name a pane as the screen does: the
  name it was given, else `zsh 2`, not the title its program set.
  `pane.list` gains a `name` field.

### Fixed

- `imux agents` never saw Claude Code as it is now ask anything: its
  screen is redrawn every second and blinks, its hints are lower case,
  and its options wrap in a narrow pane. An agent is now read as asking
  once its last lines stand still, and one idle at its prompt is waiting.
- A node whose session ended stayed connected for its peers about 15 s;
  it now tells them as it ends.
- A startup script's tabs were sometimes lost on macOS; they go as
  pastes where the shell asks for them (#39).
- Programs reached the wrong session after a rename.
- FDC3 started a handler twice, and piled up panes for one that never
  declared its intent.
- Token budgets forgot agents removed, and rescanned every project.
- Sessions without a store of their own read a stale `fleet.toml`.
- On a real YubiKey: a missed touch is asked for again instead of failing
  with "user not logged in", and `key new --force` no longer leaves the
  old key's certificate in the slot (#25).

## [0.0.2] - 2026-12-15

### Added

- One `imux` program: the extensions (dag, agents, fleet, store, search,
  mesh) are compiled in, started and stopped by name, and shown on the
  bar's `:services` chips.
- Pane kinds: the `iterm` (a terminal typed into from a box below its
  output, with OSC 133 command blocks), `nu` (nushell lines), `table`,
  `candles` and `ladder` panes filled by a source writing JSON lines.
- ctm-widgets: a reusable table (sorting, filters, actions, alerts and a
  trading-desk colour code), candlestick chart, depth ladder, buttons,
  more form inputs, and widget specs that Rune scripts can draw.
- FDC3: context channels on panes, a desktop agent routing intents, the
  chooser and the channels pane, channels kept in the store.
- Rune scripting: progress, actions, timers, programs, widgets and
  tasks.
- The store moved to SQLite through SeaORM: runs, output archive,
  metrics, audit log, input history, notes and chat.
- Startup scripts per pane, layout export and import with scripts,
  titles and descriptions; compact panes; pointer panes (one terminal in
  several places).
- `min_width` and `min_height` in the config, per pane kind; terminals
  and tables get at least 40 cells across by default.
- `pane.layout` for extensions, and `pane.open`'s `"room": "tabs"`:
  both act on the panes named, never moving the focus.
- imux-nu, a Nushell plugin (`nu_plugin_imux`) that drives sessions from
  nu, published to crates.io and carried in each release archive.
- `imux list --json`.
- On macOS, `ps` and `pgrep` tell what Linux reads from `/proc`: whether
  a shell was replaced by `exec`, the CPU time a program used, and
  whether a shell runs a program of its own.
- The first run writes a full example config, every default commented.
- `make demo`: a walk through imux in one session, watched live.
- The docs are a book, built with Sphinx and published on GitHub Pages
  and Read the Docs.
- The library crates publish to crates.io on a version tag; `ctm` is
  published as `imux-ctm`.
- Releases carry `.deb` and `.rpm` packages for x86_64 and aarch64,
  each installed and removed in a fresh Debian, Ubuntu and Fedora
  container before the release goes out.
- Mesh: `imux mesh invite` and `accept` to pair two machines; servers
  enroll with an issuing CA by one-time codes and renew on their own;
  the node key is kept in the store, sealed to a YubiKey; a person's key
  and chain can live on a YubiKey (`key new --yubikey`).
- Mouse: every pane line, floating panes too, drags to resize; the mode
  letter in a pane's corner moves it, lifting a tiled pane out floating,
  and a double-click puts it back.
- The focused pane's lines are heavy (`focus_lines heavy|thin|double`).
- FDC3: an `intent` block in the config starts a handler when no pane
  or app takes a raise, and the raise waits for it.
- FDC3 in the MCP server; a remote pane follows its terminal's size;
  test warmup after builds; a docs section for each crate.
- macOS is supported again.

### Changed

- Four modes only, COMMAND, INPUT, VISUAL and RESIZE, with imux's other
  keys in one leader tree (`Space`, `$mod+o`).
- Tiling follows i3 exactly; imux's extras never change an i3 command.
- RESIZE goes past a pane's least size, down to a cell.
- A left click on another pane focuses it and puts it in INPUT.
- Drawing a frame is about a sixth faster.

### Fixed

- Undoing a kill keeps the workspace's split around a lone container.
- A startup script never holds back what is typed while it waits, so a
  passphrase gets its answer and Ctrl+C stops slow shell files.
- MCP: cancels inside a batch, a cancelled call's slot given back at
  once, long command lines pasted whole, and a shell without hooks done
  only once its prompt is back.
- Session records a saved layout names, or a live session holds, are
  never swept.
- Many fixes across the iterm, store, mesh permissions, mouse, feeds,
  dag runs, widgets and Windows support.

## [0.0.1] - 2026-12-04

The first release: i3-style tiling of terminal panes in sessions kept by
a server, Rune scripting, the MCP server, per-client views, copy mode,
the fuzzy finder, extensions (dag, agents, fleet, store, search) and the
mesh between sessions.

[Unreleased]: https://github.com/rangertaha/imux/compare/v0.0.5...develop
[0.0.5]: https://github.com/rangertaha/imux/compare/v0.0.4...v0.0.5
[0.0.4]: https://github.com/rangertaha/imux/compare/v0.0.3...v0.0.4
[0.0.3]: https://github.com/rangertaha/imux/compare/v0.0.2...v0.0.3
[0.0.2]: https://github.com/rangertaha/imux/compare/v0.0.1...v0.0.2
[0.0.1]: https://github.com/rangertaha/imux/releases/tag/v0.0.1
