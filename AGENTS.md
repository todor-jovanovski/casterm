# Working on Casterm

Casterm is a native terminal app for working with agents: sessions, tabs and panes that outlive the window, an editor, git, a browser, a board, notes, a canvas, running and debugging, and remote control.
It runs any agent CLI, and it is made to work best with [Castro](https://github.com/todor-jovanovski/castro), the agent workflow.
[docs/architecture.md](docs/architecture.md) says where to change what, and why the parts are as they are.
[docs/design.md](docs/design.md) says how the window looks and moves, and why.

## How we work

- Ship: a feature is implemented whole, end to end, and used, before any part of it is polished.
- Pick sensible defaults and say so; ask only about what is the user's to decide, such as money, licenses, publishing and deleting what they rely on.
- Research a consequential choice before making it, in the source and with measurements, and write down why in `docs/architecture.md`.
- Test what is easy to get wrong and hard to see: parsing, protocols, layout and merging. Do not test what a look at the window shows, and do not wait on CI.
- Do not try each feature by hand as it is made.
  Write down what only the running app can show, and try all of it at once when several features are in.
  `script/drive` runs the window unseen on a throwaway home for that, takes screenshots, and ends it with `stop`.
  Never end a Casterm by its name, as `pkill` does: the user's own may run the session you are in.
  An unseen window is never active, so what waits for the focus to leave something does not happen in it.
- Test what goes wrong between windows, keys and the daemon instead: the tests in `app/src/window/windows.rs` press keys in real windows on a stand-in daemon.

## Code

- One place for each fact. A request, its command line, its MCP tool and its help are one enum variant; a theme is a palette; a command is one line in `commands.rs`.
- Nothing is built for a need that has not come up, and nothing stays that nothing uses.
- The crates depend downwards only: `app` on `server` and the libraries, `server` on the libraries, and those on `proto` at most.
- The daemon's core is one thread. Anything that waits runs elsewhere and comes back as a message.
- Names say what a thing is; comments say what the code cannot.
- Boards, notes and canvases are the user's files. Casterm keeps what it does not understand in them.

## Commands

- `script/setup` fetches Zig, which builds the terminal engine; run it once.
- `cargo run` opens the window on your own sessions; `CASTERM_HOME=/tmp/x cargo run` on throwaway ones.
- `cargo test --workspace` and `cargo clippy --workspace` before a commit.
- `./target/debug/casterm upgrade` makes the build the running daemon, without ending a program.
- `script/icon` compiles the app's icon after a change to it, and needs the whole of Xcode.
