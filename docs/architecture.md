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
  `casterm upgrade` replaces the daemon by executing the new version in the same process: the programs stay its children and their terminals' descriptors stay open.
  After a reboot, each pane comes back over its saved screen, and agents pick up their conversations.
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
- **The core is one thread.**
  It takes messages in order and sleeps until a message or a deadline, so nothing in it is locked and nothing polls.
- **Boards, notes and canvases are plain files** in formats others know: Obsidian's Kanban, Markdown and Excalidraw.
  Agents edit them with the tools they have, and whatever shows them follows the file.
  They live in the user's `~/.casterm/projects`, or in a project's own `.casterm` folder where it has one, so a repository never gets files nobody asked for.
- **Git is the user's git.**
  Casterm runs it rather than a library, so hooks, signing, credentials and configuration hold.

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

## How agents are read

An agent that reports itself, with OSC 7501 or `casterm report`, is believed.
For any other, the daemon looks after each burst of output at the terminal's foreground process, its title and its last lines, with the rules in `crates/server/src/agents.toml`, which `config.toml` can extend.
