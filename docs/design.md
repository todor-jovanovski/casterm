# How Casterm looks and moves

The look is Penumbra: one lamp over many sheets.
The pane you are in lies in the light, and the others in the half shadow beside it.

Under an open sky shade is blue and light is warm, and nobody has to be told which is which.
That alone says which pane has the keyboard, so no pane has a border.

This page says how things look and why.
How strong, how large and how fast is in the code, each in one place, which [architecture.md](architecture.md#where-to-change-what) finds.

## What decides

- **Light is attention.**
  Yours is warm and white.
  An agent that asks burns amber behind its pane, which you see from the corner of your eye.
  The light is felt more than seen, so it is never as strong as it could be.
- **One place for whatever is not a pane.**
  The island finds, asks, answers and tells.
  There is no status bar and no pile of notices, and no sidebars until you call them.
- **It comes to you, and then makes room.**
  A question opens for four seconds and draws back to one line.
  It never takes the keyboard, and it never lies over a tab.
- **Nothing is said twice.**
  While the sessions are in their sidebar, agents ask there, and the island only burns.
  An editor's bar says where its file is, as the header over it has the name.
- **Nothing is squeezed.**
  Tabs, and sheets from above, keep a size at which one can tell them apart, and what does not fit is scrolled to.
- **Step back to see, step in to work.**
  ⌘E shows every session side by side, and glows where someone waits.
- **Keys never wait for motion.**
  What a key starts is done at once, and what is seen of it comes after.
- **Nothing is approved unread.**
  An answer counts only for a question that was there to be read.
- **Nothing ends by accident.**
  Whatever closes is asked about first, but for a terminal in which nothing runs.

## Light

A light is a shadow with a color.
The layers are the ground, the sheets, what the island casts on them, and the island, in this order, so that its light falls on the panes.
Over a web page, which the system draws, it is painted with what lies over the window.

- **From the island** falls the light of the lamp.
  It is an ellipse above the window whose shadow is thrown into it, and it turns amber while an agent asks, and to the color of what happened as one is done or fails.
- **Around your pane** is the widest and softest light, which goes with you from one pane to the next.
  Your pane is nearest to the lamp and casts a shadow away from it: to the left on the left, to the right on the right.
- **Behind a pane that asks** is amber, with a line of it at the edge.
- **Around your session's sheet in the sidebar** is the light of your pane.
  On a bright ground, where it would not show, it is a shadow.
- **Around what an agent uses of a page** is the moon's light, as of any agent that works, in a ring that fades within a second.
  You see where it clicks as you would see someone's hand.

What is in the shade shows less of itself.
White light hardly shows on a bright ground, so the light look takes more of it, and its shade takes less away, as colors on a bright ground need more.
Every strength was found by eye, for both looks.

## Color

At dusk Earth's own shadow rises in the east, slate blue under a band of rose.
Dusk, the default, takes its colors from there, and Day, the light look, from noon.

A theme is fourteen colors.
What the light needs besides them follows from them, mixed in OKLab with the color of a warm lamp: the ground is darker than the panes in a dark theme and bluer in a light one, a lit pane is lighter and warmer than one in the shade, and the island is the lightest of the dark surfaces.
What an agent does has the theme's yellow, blue, green and red.
Dusk and Day name what is theirs instead: amber for who asks, moon for who works, dawn for who is done and ember for who failed.

Amber is kept for who waits for you, so a file that changed is blue.

Text is at least 4.5:1 against what it lies on, and line numbers 3:1.
A color that falls short is moved away from its ground until it does not, so a theme cannot be hard to read, and a test holds every theme to it.

## The icon

Casterm begins with a caster, so its icon is a mage, lit as the window is.
The brim of his hat is the edge of the light: above it is the sky at dusk, and below it his face in the shade, in which his eyes are two cursors.
They burn amber, as whoever waits for you does.

- **It is told apart by its color and its face.**
  macOS gives every icon the same outline, and most terminals have a prompt on a near-black plate.
- **It is judged small.**
  At 16 pixels it is still a hat over two lit eyes, and nothing in it is finer than that allows.
- **macOS draws the glass.**
  Shadows and the light on edges are the system's, which has its own for each look and version.
  Only the glow of the eyes is drawn, since it lies on no edge.
- **It works without color.**
  In the clear and tinted looks of macOS black is see-through, so there the sky is what is drawn, and his face is the glass.

## Type and space

- The interface has the system's own font, and only a question is larger, so that words stay quiet and the light does the talking.
- Terminals and code have Commit Mono.
  It lacks a few signs agents write, such as `❯` and `✻`, which come from the font behind it.
- The larger a thing, the rounder its corners: rows, the sheets of sessions, panes, the island.
- What is written into lies in a hollow, and what can be picked up lies on the pane.

## States

Each agent has a light, and how it burns says what its color says.

| State | Light |
| --- | --- |
| Asks | Amber, with a wide glow |
| Works | Moon, breathing |
| Done, not seen yet | Dawn |
| Failed | Ember |
| Idle | A ring, not lit |

## The top

From the left: the window's buttons, that of the sessions, the session's name, its tabs, a plus, the room of the island, and four buttons, of which the last is that of the files.
The room takes what is left, and at least a third of the window.
So the tabs end where it begins, and the island cannot reach them.
In a narrow window only the last two of the buttons stay.

- The session's name stays beside the button of the sessions, and the tabs begin where the panes do beside a sidebar at the left.
  A session and its first tab often have the same name, and next to each other they looked like two tabs.
  The tabs begin there without a sidebar too, so calling one moves nothing in the top, unless you made it wider than it is at first.
  Only a narrow window has them follow the name, with a space between.
- A tab is its name, and the open one is lit.
  The × is there while the tab is pointed at, in space that is always kept for it, so nothing moves.
- Tabs that do not fit are scrolled to, and fade at the end where there are more.
  The open one is always in view, with a little of the one beside it.
- The session's name opens the view from above.

## The island

It is one thing that changes its shape, and grows from where it was, so you never look for it.
The first of these that applies is what it shows:

| When | Shape |
| --- | --- |
| ⌘K, ⌘P, ⇧⌘F, ⌘R and whatever else is searched or typed | Find: a box, what it finds in groups, and a look at what is behind the chosen row |
| ⌘O | The tools, each with its letter |
| Something has to be known first, such as whether an agent may end, or what becomes of text that cannot be saved | The question, whose first answer Enter takes |
| The daemon is away | A line for as long as it is |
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
- In a narrow room the question goes before the name of who asks.
  In a tight one it says only what is asked, or how many ask, and its card opens below the bar, over the whole width.
- A pointer that moves over it opens it, and one that rests where it grows does not.
  Where the card opens below the bar, its room still counts as the island, or it would leave the pointer and close again.
- While something is dragged, the pointer goes through it.
- With the sessions in their sidebar it leaves out what agents say, but shows a question while it is pointed at.
- While the user looks for something, it does not burn for those who wait.

## The sidebars

There are two, the sessions and the files, and neither is there until its chord or its button calls it.
The sessions come in at the left and the files at the right, and each goes to the other side when it is dragged there by its header, or by the menu on that.
Two at one side share its column, the sessions above the files.
What is between a sidebar and the panes, or between two of them, is dragged to make them larger and smaller, and a double click gives them their first size back.
The panes always keep some room, so in a narrow window the sidebars are narrower than you made them.

Each window keeps its own, and a new one has them where they are in the window you came from.
They lie on the ground, without a surface of their own.
From above they step aside, since every session is in view then.

### The sessions

- **Sessions**: each is a sheet, as the panes are, with its name, its branch and its agents on it.
  Names and agents on the bare ground ran into one list, in which nobody saw where one session ended and the next began.
  The sheets are small and many, so unlike panes they have a line around them.
  Yours is the one in the light, and on it the row of the agent you are in stands out.
  One on which an agent asks burns amber at its edge.
  After the last one is a row for a new session.
- **All agents**: those that wait for the user first, then those that work, then the idle, each with its session, and a sheet for each of the three.
  These are the agents of every window, and going to one goes to its window.

An agent has one line, and a second one only for its own words, so that idle ones take little room.
One that asks has its question and two answers there.
The tools are at the bottom.

### The files

They are those of the session you are in, and change with it, each project with the folders you opened in it.
The file in your pane is the chosen one.
⇧⌘E shows them and takes the keyboard there, and gives it back as it hides them; Escape gives it back and leaves them there.
The button leaves the keyboard where it is.

## Closing

A key or a × that is hit by accident must not end an agent.
So whatever closes a pane, a tab or a session asks first, unless all that closes are terminals at rest: at their prompt, with nothing behind it, or with a program that has ended.

- The question says what ends, and which agents are in the middle of their work.
- Enter agrees only once it has been there for a moment in which nothing else was typed.
  Whoever goes on typing after a wrong key has not seen the question, and their Enter was meant for the agent.
- Closing one of several files in an editor asks nothing, as it is saved and one click away.
  The last one closes the pane, which is asked about.
- Closing a window or quitting ends nothing, and so asks nothing.

## From above

⌘E steps back until every session is a row, with its tabs side by side, and the tab the user came from shrinks into its place.
Arrows and the pointer choose, Enter and a click step in, and Escape goes back.
⌘W closes the chosen tab, and the user stays.

- Below the last session is an empty slot with a plus, titled New session.
  Like every way to a new session, it asks where in the island: the first answer is the user's home, which Enter takes, and the others are projects.
  A folder that is a session already says so, since choosing it goes there.
- Rows are as high as there is room for, down to a size below which they are scrolled.
  Tabs that do not fit are scrolled to within their row, which then says how many it has.
- Terminals are drawn small, cell by cell, and editors line by line.
  Pages are pictures.
  The other panes show their sign, which says more than they would at that size.
- Terminals keep their columns and rows: from above nothing asks a program for another size.
- Stepping in, the light of the whole tab gathers on the pane the user will be in.
  That pane has the keyboard from the first moment, though it is seen only once its picture has grown to its size.

## Motion

Things change their shape and place rather than come and go, on springs.

- A pane that goes to another size gives its content the new one at once and moves only its frame, since a program would otherwise draw itself anew on every frame.
- A motion that runs is left alone unless its goal changes, or it stutters while agents write.
- The box of Find takes letters before it is open, so that none typed after ⌘K is lost.
- As Casterm starts, the lamp is switched on, and its light reaches the pane in about a second.
- What the user types is there at once.
- With the system's reduced motion nothing moves, and the lights do not breathe.

## Answers from elsewhere

An agent can be answered from wherever the user is: in the island, in the sidebar, on the phone, and by ⌘↩.
That gives the first answer to the question in the user's pane, or else to the one that has waited longest.
It does so where the keys have no meaning yet: they send the selection in an editor and in changes, accept an edit an agent proposes, commit in git, and finish a card on the board.

- Casterm reads the answers off the screen, where the chosen one has a mark before it, and gives one by the keys the user would press.
- Two buttons are shown only where the first answer agrees and the last refuses.
  Any other question shows its answers in their own words, or is answered in its pane, and ⌘↩ goes there rather than taking the first.
- What the agent wants to do is said with the question, as "Do you want to proceed?" alone says nothing.
- A question that has only just come cannot be answered yet.
  Otherwise a key that is held, a double click or a late tap on the phone would approve what the next agent wants, which nobody has read.

## Cost

Measured with 40 terminals in four sessions, in a release build at 1440 by 860 on a screen of twice the density, on an Apple M3.
Each number is the window's thread for one frame.

| Situation | Median | 95 of 100 below |
| --- | --- | --- |
| Three panes, one of which writes without a pause | 1 ms | 2 ms |
| The light goes from pane to pane | 3 ms | 4 ms |
| With the sessions beside the panes | 3 ms | 5 ms |
| Find, with a look at a terminal | 4 ms | 6 ms |
| Stepping back and in | 10 ms | 13 ms |
| From above | 9 ms | 13 ms |

- The files beside the panes as well add about 1 ms, and a sheet around each session a few tenths, side by side with the version before them.
- A light that breathes is a picture that the scene itself dims, so an agent at work has nothing laid out or painted anew.
- Terminals drawn small are views of their own, which are only drawn again as they change.
- Their letters come in sizes a tenth apart, or each step of a zoom would have to make all of them anew.
