# Architecture

Casterm is one Rust program that plays four parts: the window, the daemon, the command line and an MCP server.

```text
window (GPUI) ─┐                          ┌─ terminals: a PTY and a Ghostty engine each
command line ──┤                          ├─ sessions, tabs, panes, and what agents do
MCP server ────┼── Unix socket ── daemon ─┼─ language servers and the debugger
Castro ────────┤   one Request enum       ├─ run configurations
phone, browser ┘   (WebSocket for these)  └─ state and screens on disk
```

## Decisions

- **The daemon owns the work, windows only show it.**
  Programs, their screens and the layout live in `casterm serve`, so closing the window, quitting or crashing it loses nothing, and a phone sees what the window sees.
  `casterm upgrade` replaces the daemon by executing the new version in the same process: the programs stay its children, and their terminals' descriptors and the socket stay open, so nobody finds it silent and starts a second one.
  It is also handed what the programs told of themselves (`Told`), such as that an agent reports its own state, since they do not say it again.
  After a reboot, each pane comes back over its saved screen, and agents pick up their conversations.
- **A tab is in one window at a time.**
  A terminal has one size, and a page or a text that is open twice would be two, so each window has tabs of its own and lists no others.
  ⌘N opens one with a new terminal alone, a new tab is in the window it was opened from, and a window closes with its last tab.
  Going to a pane of another window goes to that window.
  Closing a window ends nothing and asks nothing: its tabs go to the window the user was in before, with what only their views had, such as text that could not be saved.
  Quitting closes none: the app writes down each window's tabs and place on the screens in `windows.json`, and opens them all again before it follows the daemon, so that no window takes the tabs of one still to come.
  The daemon knows of one user and of no windows: the window the user was in last follows them, and when an agent opens something in another one, the app tells the daemon where the user still is.
- **A window and a daemon of different builds notice.**
  Both compute the protocol they speak from the types themselves, so nobody minds a version number.
  A window that opens onto an older daemon makes it its own version, and one whose daemon became newer offers to start again.
- **One engine on both sides.**
  The daemon and the window both run `libghostty-vt` on the same bytes, resizes included, so their screens cannot differ, and attaching sends a snapshot rather than a replay.
  It was chosen over `alacritty_terminal` for a third of the memory per screen, snapshots, kitty graphics and keyboard, and OSC 7501, by which agents say what they are doing.
  It is pinned to a commit of `libghostty-rs`, since snapshots are not in a release yet.
- **GPUI, through GPUI Kit.**
  It draws natively on the GPU, and its kit has the dock, code editor, diff and Markdown views that Casterm would otherwise write.
  A web view app measured 3.5 times the memory for the same terminals, Swift would tie Casterm to macOS and leave the editor to write, and Tern's libraries are two million lines on a nightly compiler, made for another app.
  The `gpui-fast` backend draws menus above web pages.
- **One enum is the API.**
  `Request` in `crates/proto` is the socket's messages, the command line's commands and the MCP tools; its doc comments are their help.
  A new capability is a variant and its handler.
  Agents carry the tools through every session, so their schemas are cut down to what an agent needs, and a test keeps them small.
- **⌘ is Casterm's, and every other key goes to what the user types into.**
  A terminal's program gets Tab, Escape and the function keys too; only Ctrl+Tab is Casterm's.
  The kit has Tab move the focus in the whole window, so terminals and the island take it back, and a click in the window's frame leaves the keyboard where it is.
  A program that asked for no keyboard protocol gets what terminals have always sent, though the engine would send it the codes of newer ones, which a shell types out.
- **What would end with a pane is looked up as it closes.**
  The state says what runs in a terminal only after its program has written something, and a program may start without a word.
  So before a window closes anything it asks the daemon, which looks at the terminal's foreground process and at what the shell has behind its prompt.
  Agents and the command line close what they name without a question, as nobody is there to answer one.
- **The files are in a sidebar and no pane.**
  They show what the user's session has, which is one thing for a window, where each pane had a list of its own that took the room of a tab.
  So `casterm open` on a folder answers with no pane, and tells the window to show it.
  A saved pane of a kind that is gone, or that a newer version has, is left out as the state is read, and the rest of its tab stays.
- **A web page has the keys Casterm leaves.**
  The menu bar comes before the page, so it holds only commands that count everywhere.
  Undoing and selecting everything are offered to the page first, since an editor there has its own way with both.
- **Answers about code are whole, or say what they wait for.**
  Language servers answer while they load, and then from half a project: that nothing uses a symbol, or that an import is its definition.
  So what agents ask waits until a server has loaded, and an answer that would take too long says what the server is doing instead.
  One server runs for a project, not for each package in it, and ends when nobody has needed it for a while; `rust-analyzer` takes 1.8 GB for this repository alone.
  It goes by the text that editors hold, and otherwise by the disk, which agents change without telling anyone.
- **An answer's `text` is how people and agents read it**, and its other fields are for programs, so the command line and the MCP server print one and Castro takes the others.
- **The core is one thread.**
  It takes messages in order and sleeps until a message or a deadline, so nothing in it is locked and nothing polls.
- **Boards, notes and canvases are plain files** in formats others know: Obsidian's Kanban, Markdown and Excalidraw.
  Agents edit them with the tools they have, and whatever shows them follows the file.
  They live in the user's `~/.casterm/projects`, or in a project's own `.casterm` folder where it has one, so a repository never gets files nobody asked for.
- **Git is the user's git.**
  Casterm runs it rather than a library, so hooks, signing, credentials and configuration hold.
- **A change is reverted by its own lines.**
  A review reverts a change where its lines still stand together, whatever else changed since, and never touches the user's index.
  Git's own merge calls it a conflict when another change only touches it, as when one turn of an agent adds a function and the next adds one below it.
  What was reverted can be put back until the file changes again, and is kept in the state until the agent asks.
- **An agent that shows an edit waits on its request.**
  So the edit's pane and the agent's question end together, whichever ends first, and nobody has to clean up.
  The text is a file of the agent's, which the window writes with every change, so the agent can take it as it is at any time.
- **Agents hear where the user is, and nothing else.**
  A connection for an agent's pane gets only the place in the editor the user was in last in that session, once they stay there for a moment.
  The whole state goes to windows alone, since every agent would read it for nothing.
- **The user and the agents share the disk.**
  The editor saves a second after the last change, so agents read what the user sees, and takes in what agents change around text that is not saved yet, with the cursor and the view staying on their text.
  It asks only where both changed the same lines, or where the file is gone or cannot be written.
- **A file goes back as it came.**
  In Casterm a text's lines end with `\n`; its encoding, its mark and its line endings are its form, which it is written back in.

## Crates

| Crate | What it is |
| --- | --- |
| `proto` | The state, the requests, the events and the terminal stream, and a client for them |
| `term` | A terminal without a window, on Ghostty's engine |
| `git` | The git client |
| `paper` | Boards, notes and canvases |
| `lang` | Language servers, debug adapters and run configurations |
| `server` | The daemon |
| `app` | The window, the command line and the MCP server |

Each file starts with what it is, so `head -1` of a folder's files is its table of contents.

## Where to change what

| To change | Go to |
| --- | --- |
| What Casterm can be asked: socket, command line and MCP | `proto/src/request.rs`, handled in `server/src/requests.rs` |
| How sessions, tabs and panes move | `proto/src/arrange.rs`; opening and closing them with their programs, `server/src/workspace.rs` |
| What a kind of pane shows | its module in `app/src/panes`, which `panes/mod.rs` lists |
| A command, its chord and its title | a line in `app/src/window/commands.rs`, and what it does in `workspace.rs` or the pane it is for |
| The menu bar | `app/src/window/menus.rs`, which says what may be in it |
| Which tabs each window has and shows, and what closing windows and quitting do | `app/src/window/windows.rs`; how they come back, `kept.rs` beside it |
| What a key sends to a program | `app/src/panes/terminal/keys.rs` for what was pressed, `term/src/input.rs` for its bytes |
| What the island shows, and when | `Reasons::face` in `app/src/window/island/mod.rs`, and its faces beside it; anything can tell the user something with `Note`, or ask them with `ask_which` |
| What Find finds, and what is behind it | `items.rs` and `glimpse.rs` in `app/src/window/island/find` |
| The tools and their letters | `TOOLS` in `app/src/panes/mod.rs` |
| A theme, and what light and shade follow from it | `themes.toml`, `palette.rs` and `mod.rs` in `app/src/window/theme`; how things should look, and why, [design.md](design.md) |
| How strong and how large each light is | `app/src/window/light.rs`; an agent's light and its words, `agents.rs` beside it |
| How fast things move | `app/src/window/motion.rs` |
| Rows, buttons, bars and keys, as they look everywhere | `app/src/ui.rs` |
| Where panes are in a tab, and how one lies in the light | `places.rs` and `tiles.rs` in `app/src/window` |
| The tabs and the island's room, and the view from above | `top.rs` and `above.rs` in `app/src/window` |
| Where the sidebars are and how large, and what is in them | `sidebar.rs`, and `sessions.rs` and `files.rs` beside it |
| What is asked before something closes | `app/src/window/closing.rs`; what counts as running, `Pty::job` in `server/src/pty.rs` |
| A language, its server, formatter or debugger | `lang/src/languages.toml` |
| How files keep their text, and what differs between two texts | `lang/src/text.rs` |
| Saving, and what happens as a file changes on disk | `save` and `follow_disk` in `app/src/panes/editor` |
| When a server has loaded, what it is told of files, and how it says what is wrong | `progress.rs`, `server.rs` and `problems.rs` in `lang/src/languages` |
| What a project can run | `lang/src/runs.rs` |
| Which agents are known, and how | `server/src/agents/rules.toml` |
| How an agent's question and its answers are read, and how one is given | `server/src/agents/questions.rs` |
| What agents show the user, and what they are told of it | `server/src/reviews.rs` and `server/src/locations.rs` |
| How reviews read and revert changes | `git/src/review.rs` and `FileDiff::reverted` in `git/src/diff.rs`; the pane, `app/src/panes/review.rs` |
| Edits agents propose, with the lines they take away | `app/src/panes/proposal.rs` on `inline.rs` |
| What a terminal understands | `term`; what it looks like and how it takes keys and the mouse, `app/src/panes/terminal` |
| What outlives a restart | `server/src/persist.rs` |
| The page on phones | `server/web`, served by `server/src/remote.rs` |

## How agents are read

An agent that reports itself, with OSC 7501 or `casterm report`, is believed.
For any other, the daemon looks after each burst of output at the terminal's foreground process, its title and its last lines, with the rules in `crates/server/src/agents/rules.toml`, which `config.toml` can extend.

What an agent asks is always read off the screen, as none tells its answers.
The chosen answer has a mark before it, and the others stand in line with it or have the numbers before and after its own.
An answer is given by its number or by going to it, one key at a time, and only while the screen still asks what the user saw.
