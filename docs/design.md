# How Casterm looks and moves

The look is Penumbra: one lamp over many sheets.
The pane you are in lies in the light, and the others in the half shadow beside it.

Under an open sky shade is blue and light is warm, and nobody has to be told which is which.
That alone says which pane has the keyboard, so nothing has a border.

This is what the window is being built to; [What is built](#what-is-built) says how far it is.

## What decides

- **Light is attention.**
  Yours is warm and white.
  An agent that asks burns amber behind its pane, which you see from the corner of your eye.
  The light is felt more than seen, so it is never as strong as it could be.
- **One place for whatever is not a pane.**
  The island finds, asks, answers and tells.
  There is no status bar and no pile of notices, and no sidebar until you call it.
- **It comes to you, and then makes room.**
  A question opens for four seconds and draws back to one line.
  It never takes the keyboard, and it never lies over a tab.
- **Nothing is said twice.**
  While the sidebar is there, agents ask in it, and the island only burns.
- **Nothing is squeezed.**
  Tabs, and sheets from above, keep a size at which one can tell them apart, and what does not fit is scrolled to.
- **Step back to see, step in to work.**
  ⌘E shows every session side by side, and glows where someone waits.
- **Keys never wait for motion.**
  What a key starts is done at once, and what is seen of it comes after.

## Light

A light is a shadow with a color.
The layers are the ground, the sheets, what the island casts on them, and the island, in this order, so that its light falls on the panes.
Over a web page, which the system draws, it is painted with what lies over the window.

| Light | Shape | Blur, spread | In the dark look | In the light look |
| --- | --- | --- | --- | --- |
| From the island | An ellipse of 420 by 90, 96 above the window, thrown 56 down | 43, 24 | 11%; 24% while an agent asks, 18% as one is done, 22% as one fails | 60%, 54%, 55%, 22% |
| At the island's edge | Its own | 0, 1 | 16%; amber at 35% while an agent asks | 10%, 35% |
| Around the island while an agent asks | Its own | 18, 1 | 24% | 24% |
| Around your pane | Its own, with corners of 40 | 40, 14; in the light look 35, 26 | 14% | 50% |
| Around a pane that asks | Its own | 20, 3 | 31%, and an edge of 34% | The same |
| Around your row in the sidebar | Its own | 15, 2 | 13% | A shadow instead |

White light hardly shows on a bright ground, so the light look takes more of it.
GPUI's blur is a standard deviation, half of what CSS calls blur.

Your pane is nearest to the lamp and casts a shadow away from it: to the left on the left, to the right on the right.
What is in the shade is drawn at 78%, and at 93% in the light look, where colors on a bright ground need more.

## Color

At dusk Earth's own shadow rises in the east, slate blue under a band of rose.
Dusk, the default, takes its colors from there, and Day, the light look, from noon.

A theme is still sixteen colors.
What the light needs besides them follows from them, mixed in OKLab, where `lamp` is `#ffd0b0`.
Tinted means mixed in color, but not in lightness.

| | In a dark theme | In a light theme |
| --- | --- | --- |
| Ground | `base`, 6% darker, to 4.5% `lamp` at the bottom | `border` with 15% `base`, to 25% `lamp` |
| Shade | `surface`, to 30% `base` | `base` with 45% `border`, to 30% `base` |
| Lit, above | `surface` tinted with 20% `lamp`, lightness +0.115 | `surface` |
| Lit, below | `surface` tinted with 7% `lamp`, lightness +0.055 | `surface` with 6% `lamp` |
| Island | `raised` tinted with 6% `lamp`, lightness +0.03, to `raised` | `surface`, to 5% `lamp` |
| Asks, works, done, failed | `yellow`, `blue`, `green`, `red` | The same |

Text is at least 4.5:1 against what it lies on, and line numbers 3:1.
A color that falls short is moved away from its ground until it does not, so a theme cannot be hard to read.

Dusk and Day name what is theirs instead:

| | Dusk | Day |
| --- | --- | --- |
| Ground | `#121626` to `#1e182a` | `#c4cde5` to `#dfcfe2` |
| Shade | `#1d2132` to `#1d1f30` | `#d8deef` to `#dedeee` |
| Lit | `#4c3d41` to `#312f42` | `#fffefa` to `#fef8f2` |
| Island | `#332f3d` to `#262636` | `#ffffff` to `#fcf8f3` |
| Text in the light, and what goes with it | `#f6efe8`, `#d2c4bd`, `#c4b1b0` | `#282638`, `#4f4d62`, `#6e6c7f` |
| Text in the shade, and what goes with it | `#bfc3d4`, `#999db2`, `#878ca3` | `#3b415b`, `#474d67`, `#50556d` |
| Asks: amber | `#ffb160` | `#f18426`, as text `#a24711` |
| Works: moon | `#b4d5f8` | `#5188cd`, as text `#2a61b1` |
| Done: dawn | `#92eac4` | `#199e6e`, as text `#00764f` |
| Failed: ember | `#ff9492` | `#d73240`, as text `#c92035` |
| Terminals: text, red, green, yellow | `#e8e0da`, `#ff9398`, `#90e7b6`, `#fcd08b` | `#373547`, `#c82d40`, `#007041`, `#a46311` |
| Terminals: blue, magenta, cyan, dim | `#9bbbf5`, `#e9a7e3`, `#a4dff2`, `#bcaab2` | `#3a5ec0`, `#a53d9f`, `#006d90`, `#6e6c7e` |

## Type and space

- The system's own font at 13, with 16 semibold for a question, so that words stay quiet and the light does the talking.
- Commit Mono at 12.5 on 20 for terminals and code.
  It lacks a few signs agents write, such as `❯` and `✻`, which come from the font behind it.
- Panes have corners of 14, the island 17 at rest and 21 when it is open, and rows 10.
- There are 10 between panes, and the top is 54 high.

## States

Each agent has a light, and how it burns says what its color says.

| State | Light |
| --- | --- |
| Asks | Amber, with a wide glow |
| Works | Moon, breathing: down to 45% and back in 3.4 s |
| Done, not seen yet | Dawn |
| Failed | Ember |
| Idle | A ring, not lit |

## The top

From the left: the window's buttons, the sidebar's, the session's name, its tabs, a plus, the room of the island, and three buttons.
The room takes what is left, and at least 35% of the window, between 150 and 500.
So the tabs end where it begins, and the island cannot reach them.
In a window narrower than 860, or 1060 with the sidebar, only the last of the buttons stays, and with the sidebar the session's name goes too.

- A tab is its name, and the open one is lit.
  The × is there while the tab is pointed at, in space that is always kept for it, so nothing moves.
- Tabs that do not fit are scrolled to, and fade over 34 at the end where there are more.
  The open one is always in view, with a little of the one beside it.
- Closing a tab with an agent at work in it asks first, since the × is one click away and ends the agent.
- The session's name opens the view from above.

## The island

It is one thing that changes its shape, and grows from where it was, so you never look for it.
The first of these that applies is what it shows:

| When | Shape |
| --- | --- |
| ⌘K, ⌘P, ⇧⌘F, ⌘R and whatever else is searched or typed | Find: a box, what it finds in groups, and a look at what is behind the chosen row |
| ⌘O | The tools, each with its letter |
| From above | How many sessions there are, and how to move |
| Something happened | One line for four seconds, with what can be done about it |
| An agent asks | The question, what it is about, and its answers, for four seconds and while it is pointed at |
| An agent is done, or failed | What it said, for four seconds |
| An agent goes on asking | One line, with the first answer and the last |
| It is pointed at | Every agent, with what it says and since when |
| Otherwise | A light for each agent, and how many ask, work and are done |

- It is over the middle of the panes.
  More tabs move it aside, as far as the buttons, and its light goes with it.
- Only what the user opened lies over the tabs, which fade meanwhile.
- Where its room is below 460, the question goes before the name of who asks.
  Below 330 it says only what is asked, or how many ask, and its card opens below the bar, over the whole width.
- A pointer that moves over it opens it, and one that rests where it grows does not.
  Where the card opens below the bar, its room still counts as the island, or it would leave the pointer and close again.
- While something is dragged, the pointer goes through it.
- With the sidebar there it leaves out what agents say, but shows a question while it is pointed at.
- While the user looks for something, it does not burn for those who wait.

## The sidebar

It is not there until ⌘\ or its button calls it, and each window keeps whether it was.
It is 264 wide and lies on the ground, without a surface of its own.
The row of the pane the user is in is lit as the pane is; where the pane has no agent, that is its session's name.

- **Sessions**: each with its branch, and its agents below it.
  After the last one is a row for a new session.
- **All agents**: those that wait for the user first, then those that work, then the idle, each with its session.
  These are the agents of every window, and going to one goes to its window.

An agent that asks has its question and two answers in its row.
The tools are at the bottom.
From above it steps aside, since every session is in view then.

## From above

⌘E steps back until every session is a row, with its tabs side by side, and the tab the user came from shrinks into its place.
Arrows and the pointer choose, Enter and a click step in, and Escape goes back.

- Below the last session is an empty slot with a plus, titled New session.
  It asks for a folder in the island, and the new session's window grows out of the slot.
- A row is up to 190 high and at least 116, below which rows are scrolled.
  Tabs that do not fit are scrolled to within their row, which then says how many it has.
- Terminals are drawn small, cell by cell, and editors line by line.
  Pages are pictures.
  The other panes show their sign, which says more than they would at that size.
- Terminals keep their columns and rows: from above nothing asks a program for another size.

## Motion

Things change their shape and place rather than come and go.
Springs have a response and a damping, as GPUI Kit's `Spring` takes them.

| Spring | Response, damping | For |
| --- | --- | --- |
| Morph | 400 ms, 0.78 | The island, when an agent or the pointer moves it |
| Quick | 210 ms, 0.95 | The island, when a key does |
| Shine | 380 ms, 1 | The light, as it follows you |
| Step | 440 ms, 0.95 | Stepping back, and in |
| Sheet | 320 ms, 0.9 | Panes and the sidebar |
| Tab | 280 ms, 0.85 | Tabs that make room for each other |

- A pane that goes to another size gives its content the new one at once and moves only its frame, since a program would otherwise draw itself anew on every frame.
- A motion that runs is left alone unless its goal changes, or it stutters while agents write.
- The box of Find takes letters before it is open, so that none typed after ⌘K is lost.
- As Casterm starts, the lamp is switched on, and its light reaches the pane in about a second.
- What the user types is there at once.
- With the system's reduced motion nothing moves, and the lights do not breathe.

## Keys

| Keys | |
| --- | --- |
| ⌘E | From above, and back |
| ⌘\ | The sidebar |
| ⌘↩ | The first answer to the question in your pane, or else to the one that has waited longest |
| ⌘J | Go to the agent that waits |

⌘↩ does so where it has no meaning yet: it sends the selection in an editor and in changes, accepts an edit an agent proposes, commits in git, and finishes a card on the board.

## Questions

To answer from elsewhere, Casterm has to know the answers there are.
An agent that reports itself can tell them, and for the others they are read off the screen, as numbered lines below the question.
Two buttons are shown only where the first answer agrees and the last refuses.
Any other question shows its answers in their own words, or is answered in its pane.

## Where things went

| It was in | It is |
| --- | --- |
| Status bar: branch, folder | Beside the session's name in the sidebar and from above; the folder is in the tip of the session's name |
| Status bar: runs | In ⌘R, which says which of them run |
| Status bar: debugger | The island tells when it stops, and the debugger's pane has the rest |
| Status bar: language servers | In the bar of the editor that waits for one; what is missing is offered in the island |
| Status bar: connection | A line in the island for as long as there is none |
| Notices | One line in the island |
| Questions over the window, such as text that cannot be saved | The island |
| The phone's button | ⌘K and the menu bar |

## Cost

Tried in GPUI before anything was built, with made-up terminals, at 1440 by 860 on a screen of twice the density, in a development build on an Apple M3:

- A frame took 0.4 ms of the window's thread with three panes, and 2 ms from above with 21 terminals.
- While stepping back it took 3 to 5 ms in the median, 9 at the 95th percentile, and up to 17 the first time, when letters are made in sizes in between.
  Letters in sizes 10% apart, rather than in every size, made it about half as long.
- The lights took the graphics card 2 ms at most.

## What is built

Nothing yet.
The values above move into the code as it is built, and leave this page.
