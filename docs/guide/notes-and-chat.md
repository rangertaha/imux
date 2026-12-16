# Notes and chat

Notes you write in your editor, kept and found again.

![The notes finder: three notes by their titles, the one picked shown](../img/notes.svg)

- **Writing one.** `:note TITLE` (or Space t n) makes a note and opens
  it in your editor in a pane of its own: the config's `editor` (a line
  the shell reads: `editor code --wait`, a path with spaces quoted), else
  `$VISUAL`, else `$EDITOR`, else the first of nvim, vim, vi and nano
  there is. Its first line is its title (a Markdown heading's `#`s left
  out). Each time you save, it is kept: no command, no step of imux's.
- **Where it is kept.** Each note is a file of its own, yours alone, in
  `$XDG_DATA_HOME/imux/notes` (`~/.local/share/imux/notes`): your
  editor writes it as it writes any file. With `imux store` running,
  each save goes to its database too (looked for each second), for full
  text search across them (`store.notes`); a store that comes later is
  given every note.
- **Finding them.** `:notes` (or Space f n) lists their titles, the
  newest saved first, with the note on beside them, as the pane finder
  shows a pane. Typing finds titles fuzzily first, then notes holding
  every word anywhere in them. Enter opens the note in your editor
  again; Alt+Enter makes a new one titled as typed.
- **Taking one away.** `:note delete ID`. (`:note new TITLE` makes one
  whose title starts with `open` or `delete`, as the finder does.)
- **For programs and agents.** `note.list` (every word, anywhere),
  `note.read`, `note.save` (a new note without an id) and `note.delete`;
  an agent's `search_notes`, `read_note` and `save_note` tools;
  `note.saved` and `note.deleted` are published.

## Chat

Operators talking to each other, and agents with them, across the
nodes of a mesh.

![The chat's pane: a name taken and three messages said](../img/chat.svg)

- **The pane.** `:chat` (or Space t c) opens the chat's pane, or goes to
  it, in INPUT: the messages over a line to type on, Enter says it,
  PageUp and PageDown scroll back. Lines starting with `/` are commands:
  `/me waves`, `/msg ann are you on prod?`, `/uname james123`,
  `/status busy`, `/who`.
- **From the command line.** The same, as commands: `:uname james123`
  (the name you go by, one word; your login's until you choose),
  `:status busy` (`online`, `busy`, `away` or any word), `:who` (who has
  been heard from in the last five minutes, with their status), `:me
  TEXT`, `:msg NAME TEXT`, and `:chat TEXT` to say something without
  opening the pane. Your name and status are kept in
  `$XDG_STATE_HOME/imux/chat/me.json`, each session changing only what
  it set; a file there that does not read is set aside as
  `me.json.unreadable` (the chat says so) and a new key made.
- **Mentions.** A message naming you (`@james123`), or one for you
  alone (`:msg`), posts a notice: the bar's ⚑ chip, and the desktop when
  no client has the focus.
- **Over the mesh.** Messages are published as `chat.say` and
  presence as `chat.presence`; with [imux mesh](../mesh-service.md#mesh-imux-mesh)
  in the session, share them and take them from your peers:

  ```toml
  # ~/.config/imux/mesh.toml
  subscribe = ["chat.say", "chat.presence"]
  share = ["chat.say", "chat.presence"]

  [peer.laptop]
  id = "12D3KooW…"
  publish = ["chat.say", "chat.presence"]
  ```

  A message for one person (`:msg`) is shown only to them, but it
  travels to every node like any other: it is not secret.
- **Kept.** With `imux store` running, every message, heard here or
  over the mesh, is kept a month (`--chat-days 30`), searched with
  `store.chat`.
- **For programs and agents.** `chat.send` (`name` says it as that
  agent, marked as one; `to`, `me`), `chat.read`, `chat.who`; an agent's
  `chat_send`, `chat_read` and `chat_who` tools.

**Next:** [Ranking: use and the operator](ranking.md), or back to [the guide](../usage.md).
