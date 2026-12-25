# Casterm

A native terminal for working with agents.
Your sessions, tabs and panes live in a daemon, so closing a window ends nothing, and beside the terminals there is what you would otherwise leave them for: an editor, git, a browser, a board, notes, a canvas and a debugger.

It runs any agent CLI, shows which of them work and which wait for you, and works best with [Castro](https://github.com/todor-jovanovski/castro).

<picture>
  <source media="(prefers-color-scheme: light)" srcset="assets/day.webp">
  <img src="assets/dusk.webp" alt="An agent at work beside the editor, while another one asks a question at the top of the window, with its answers as buttons">
</picture>

## What it does

- **Terminals** on Ghostty's engine: kitty graphics and keyboard, 24-bit color, links to files and pages, search, and jumps between prompts.
- **Sessions that stay.** Programs keep running without a window, through upgrades, and come back over their screens after a reboot, with agents picking up their conversations.
- **Agents at a glance.** Claude Code, Codex, Castro, omp, pi, OpenCode, Gemini and more: what each does, and one key (⌘J) to the one that waits for you.
- **Questions that come to you.** When an agent asks, its question is at the top of the window with its answers, and ⌘↩ gives the first one from wherever you are.
- **Every session in view.** ⌘E steps back until all of them are side by side, live, with a glow where someone waits.
- **An editor** that saves on its own and works on a file together with your agents, with 25 language servers, which it finds or offers to install, formatters, go to definition, usages, rename, breakpoints and a Markdown preview.
- **Git** like a desktop client: stage by file, hunk or line, and the history as a graph.
- **Reviews** of what an agent changed, in one scroll: revert any change, line or file, and put it back. Agents can also ask before an edit, which you change where it stands before you accept it.
- **A browser** agents use as you do, **a board** whose cards you can hand to an agent, **notes**, and **a canvas** you and agents both draw on.
- **Run and debug** what the project says it can run: npm, Cargo, .NET, Go, Python, Make, just and Compose.
- **Every tool is your agents' too.** They click through your app in the browser pane, stop a failing test in the debugger and look at its values, start servers and answer other terminals, with nothing to set up. You see all of it beside them, and it never takes your keyboard.
- **Your phone** as a remote: read, answer and start agents. *Remote control from your phone* in ⌘K shows the code that pairs it, on your network or over Tailscale.

## Install

You need Rust and Xcode's command line tools.

```sh
./script/setup             # once: fetches Zig for the terminal engine
./script/bundle --install  # builds Casterm.app, installs it, the casterm command and a skill for agents
```

## Keys

| Keys | |
| --- | --- |
| ⌘K | Find anything: agents, commands, sessions, files |
| ⌘E | See every session from above |
| ⌘\, ⌘⇧E | Show or hide the sessions, the files |
| ⌘O and a letter | Cast a pane: `g` git, `r` review, `b` board, `n` notes, `c` canvas, `w` web, `d` debugger; `f` shows the files |
| ⌘T, ⌘⇧N, ⌘N | New terminal, new agent, new window |
| ⌘⌥O | New session, at home or in a folder |
| ⌘D, ⌘⇧D, ⌘W | Split right, split down, close |
| ⌘⌥ and arrows | Go to the pane beside |
| ⌘J | Go to the agent that waits for you |
| ⌘P, ⌘⇧F | Go to file, find in files |
| ⌘B, ⌥F7, ⇧F6 | Go to definition, usages, rename |
| ⌘↩ | Let the agent that asks go on, and in an editor or a diff send the selection to the agent |
| F7, ⌘⌥Z, ⌘Z | In a review: next change, revert the selected lines, put back what you reverted last |
| ⌘R, ⌘⇧R, F7 to F9 | Run, debug, and step |
| ⌘Q, ⌘⌥Q | Quit and leave every program running, or end them too |

Find anything lists every command with its keys, and `[keys]` in the settings (⌘,) changes them.
In a terminal, every key without ⌘ is the program's, but for Ctrl+Tab.
Panes, tabs, sessions and the sidebars move by dragging, and what is between them makes them larger and smaller.
Nothing that runs is closed without a question.

## For agents

Claude Code has Casterm's tools in every pane, without being set up for them.
Agents that read the skills in `~/.agents/skills`, such as Castro, pi, Codex and Copilot, have them once Casterm is installed, which puts one there.

Every tool is a command of `casterm`, a tool of its MCP server and a message on its socket, with the same names:

```sh
casterm browser open localhost:5173      # answers with what is on the page
casterm browser click e5                 # and then with what changed
casterm debug start -- pytest -q         # stops where the test fails, with the variables
casterm run npm:dev                      # a server that goes on beside the others
casterm help browser                     # everything it can do
```

- `casterm mcp` is the MCP server, for agents that take it by hand: `codex mcp add casterm -- casterm mcp`.
- `casterm skill` prints the skill.
- The socket takes a line of JSON for each request: `{"id":1,"method":"browser","params":{"action":"look"}}`. Its path is in `CASTERM_SOCKET`, and the agent's own pane in `CASTERM_PANE`.

## Working on it

See [AGENTS.md](AGENTS.md), [docs/architecture.md](docs/architecture.md) and, for how it looks and moves, [docs/design.md](docs/design.md).

## License

[MIT](LICENSE).
Commit Mono comes under the [OFL](assets/fonts/OFL.txt), and xterm.js, which draws terminals on the phone's page, under [MIT](crates/server/web/xterm.LICENSE).
