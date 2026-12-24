---
name: casterm
description: The tools of Casterm, the user's terminal app, which the user sees you use - try and check web pages in the browser pane, run a program or a failing test under the debugger, start servers, type into other terminals, ask language servers, show files and reviews, draw on the shared canvas, keep the board and notes. Use when CASTERM_PANE is set and any of these would help.
---

# Casterm

You run in a pane of Casterm when `CASTERM_PANE` is set.
Every command below works from any shell and answers on standard output; `casterm help <command>` explains it.
The user sees what you do with these, so prefer them to doing the same out of sight, as with a browser of your own, prints or a server in the background.
What you open appears beside you, and leaves the user where they are.

## Use the page in the browser pane

The user sees the page too, and what you do in it. It goes on while they are elsewhere.

- `casterm browser open localhost:5173` goes to a page, in a pane beside you, and answers with what is on it: a line for each thing, with a reference such as `e5` for what can be used.
- `casterm browser click e5`, `type e3 "shoes" --submit`, `select e7 Large`, `check e8`, `press Escape`, `hover e4`, `scroll down`, `drag e4 e9`, `upload e11 a.png`, `back` and `reload` act on it, wait until it is ready and until it has settled, and answer with what changed, what failed and what the page wrote as errors.
- `casterm browser look` shows the whole page again, `--find "Total"` only what has those words, and `--until "Saved"` waits for them first.
- `casterm browser screenshot` answers with a picture's file, for when the looks matter; `resize 390x844` gives the page a phone's view, and `resize pane` its own again.
- `casterm browser logs` gives the console and the failed requests, and `casterm browser eval "document.title"` runs JavaScript, which may `await`.
- Dialogs of the page get a yes; `--dialog no`, or the words it wants, says otherwise.

## Debug

The user sees the program beside you: its line, stack, variables and output. Each project has one at a time.

- `casterm debug start -- pytest -q` starts a command under the debugger, such as `npx vitest run cart`, `cargo test parses`, `dotnet test Shop.Tests`, `go test ./cart` or `node app.js`, and `casterm debug start npm:dev` a run configuration. It answers where it stops first, which is where something goes wrong if nothing handles that, or once it has started.
- `casterm debug break FILE LINE` stops there, `--condition "total > 5"` only where that holds, and `--log "total is {total}"` writes that and goes on. `casterm debug clear FILE LINE` removes it.
- `casterm debug over`, `into`, `out`, `continue` and `pause` answer at the next stop with the lines around it, the stack, the variables and what the program wrote; `casterm debug wait` waits longer.
- `casterm debug eval "cart.items[0]"` shows a value, `casterm debug look --frame 1` the variables of its caller, and `casterm debug exceptions thrown` also stops where exceptions are handled.
- `casterm debug stop` ends it. Do that once you know enough.

## Run things

- `casterm runs` lists what the project can run; `casterm run npm:dev` starts one, or restarts it, in the Runs tab, where it goes on, and answers with its pane and what it wrote as it started.
- `casterm split --side down -- npm test` runs a command in a pane beside you, and prints the pane's id.
- `casterm send PANE "text" --enter` types into a pane, and `casterm press PANE Down Enter` or `Ctrl+C` presses keys there; both answer with what it shows then.
- `casterm read PANE --lines 50` reads a pane; `casterm wait PANE --until exit` or `--until text --text "Ready"` waits for it, and answers with its last lines.
- `casterm panes` lists what is open, with the ids of the panes.
- `casterm new-agent --prompt "..." --worktree fix-login` starts another agent on a branch of its own; `casterm wait PANE --until agent` waits for it.

## Ask about code

- `casterm definition FILE LINE NAME`, `casterm usages FILE LINE NAME`, `casterm hover FILE LINE NAME` ask the language server, which finds what text search misses. NAME is written as on that line; `--occurrence 2` means its second one there.
- `casterm rename FILE LINE NAME NEW` renames it wherever it is used, in every file.
- `casterm diagnostics FILE...` gives errors and warnings after an edit, sooner than a build.
- They wait while the server loads the project. When one says it is still loading, ask again.

## Show the user something

- `casterm open src/main.rs --line 40` opens a file at a line beside you; it also takes web addresses and `.excalidraw` files, and shows a folder of the project among its files.
- `casterm review main` shows what changed since a branch or commit beside you, where the user can revert any of it; `casterm reverted` then says what they did revert, which you should not do again.
- `casterm location` says where the user is in the editor, for when they mean "this line" or "here".
- `casterm notify "Ready" --body "The migration is done"` tells the user, wherever they are.

## Draw

- `casterm draw '[{"type":"rectangle","id":"api","x":0,"y":0,"width":180,"height":80,"label":"API"}]'` adds Excalidraw elements to the canvas the user sees. An arrow takes `"start":{"id":"api"},"end":{"id":"db"}`.
- `casterm canvas` gives what is on it, and `casterm canvas-image` a picture to look at.

## Plan and remember

- `casterm board`, `casterm add-card "Fix the login" --column Doing`, `casterm move-card "Fix the login" Done`.
- `casterm note "Decisions" "Sessions live in the daemon."` adds to a note.
