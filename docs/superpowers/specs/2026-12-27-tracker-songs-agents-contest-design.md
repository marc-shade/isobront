# Songs on the Tracker page, tools for AI agents, and a contest: design

Date: 2026-12-27. State: approved by Marc on 2026-12-27 by menu, in the order of the parts 1, 2, 3.

## Intent

Marc, 2026-12-27:

- "what can we do to make it as easy as possible for AI agents to write really good music in our
  music tracker app?"
- "I want to be able to save tracker songs instead of just having the two built-in songs"
- "have the different AI providers compete and have Claude, Codex, and Antigravity all write a
  song in a certain style and then we can benchmark the songs"

The Tracker should hold many songs, made by Marc and by AI agents, and we want to learn which AI
writes the best ones. An agent cannot hear. So it needs two things: a written form of a song that
it cannot get wrong without being told, and a report that stands in for ears.

## Goals

1. A song is saved and opened by name on the Tracker page, and it comes back with its sounds.
2. An agent of any provider writes a whole Tracker song as one text file. One command says whether
   the file is a valid song, and if not, what is wrong in which line. One command says in numbers
   and words what the song sounds like.
3. Every song that an agent writes is a normal Tracker song: each note is a cell that the page can
   edit, and the song plays on Linux and on the Atari.
4. A contest gives each AI the same brief, the same tools and the same number of rounds. Marc
   listens without knowing who made which song. Each AI also ranks the songs without knowing the
   makers. A results page shows all of it.

Not goals: longer songs or more lanes (8 lanes, 16 rows a bar, 128 bars, 4,096 events, one tempo
and 4/4 stay); an AI inside the Isobront window; training a model; a new feature in the Atari
program; generated sound (a song uses the samples of its kit and nothing else).

What would make this a failure even if it runs:

- a check that calls a song valid when the Tracker cannot edit or play it;
- a contest whose result depends on the order of the runs, on loudness, or on Marc knowing a maker;
- a private name (a kit, a brief) in this public repository;
- a tool that only one provider's agent can use.

## Approaches

The written form of a song:

- **Tracker text.** Plain text that looks like the Tracker page. Shortest, and each cell of the
  text is one cell of the page, so nothing can be written that the page cannot show. Marc chose it.
- **XML.** A schema can check it, but each bar takes several times more text. MusicXML describes
  sheet music and has no place for lanes, slices and gates in ticks.
- **Program code.** Most freedom, but two agents' scripts cannot be compared or read back as a song.
  An agent may still use its own scripts to produce the text.

The ears:

- **A measured report** from the sampler's eight separate lanes. The same for every contestant,
  the same on every run, no tokens. Chosen.
- **An AI model that takes sound as input.** Not checked whether any of the three programs can do
  it, and it would not be the same for all.

The rounds of the contest:

- **The runner drives the rounds, text in and text out.** In each round a contestant answers with
  one song as text. The runner checks it, renders it, and sends the report back. Equal for all
  providers, the cost has a limit, and no contestant needs files or a shell. Chosen.
- **Agents with a shell call the tools themselves.** This stays the normal way outside a contest,
  with the same tools. Inside a contest it would favour the agent with the most patient loop.

## How it works for the user

### Part 1: songs on the Tracker page

```
TRACKER | Song [ Night bus       v ]  Name [ Night bus ] [Save] | 84 BPM | 32 bars | ...
        | Kit  [ My Set / 01-Dark v ]  [Factory]
```

- The list **Song** names every saved song, then the two built-in ones. A choice opens that song.
  If the open song has changes that are not saved, the page asks first, as it does today for a
  built-in song.
- **Save** stores the song under its name. It is the same store that ARRANGE and `isobrontctl song` use:
  there is one library of songs.
- A saved song notes the kit it was saved with. Opening it loads that kit. If the folder is gone,
  the built-in sounds play and the page says so, as it does for the kit at the start. A song
  without that note (an older song, a song from the Atari) leaves the kit as it is.
- The list and Save wait while the song plays, as the Kit list does.

The rules of the kit note:

- The note is a file of its own beside the song, like the one for the mixer moves. So a program
  that does not know it leaves it alone.
- The window writes the note at every Save, on the Tracker page and in ARRANGE. `isobrontctl song save`
  does not know the kit: it keeps the note of the song, and under a new name it carries over the
  note of the song that was open.
- The window loads the kit whenever a song with a note becomes the open song, whichever page or
  command opened it. In a window that has not used the Tracker yet, the kit is there when the
  Tracker is first used.
- The built-in kit is noted as such, and opening that song brings the built-in sounds back.
- A kit with one sound changed by a dropped WAV is noted without that sound, and Save says so.
- Opening a song does not change the kit that is kept for the next start. Only the Kit list, a
  dropped folder and Factory do that.

### Part 2: the tools for agents

All of them are commands of the `isobront-tracker` program that ships with Isobront. None needs the
window, the recorder or a sound device.

| Command | What it gives |
|---|---|
| `isobront-tracker guide` | The guide for agents: the rules of a song, the text form, the commands, one worked example |
| `isobront-tracker text SONG` | A song (a MIDI file, `jungle` or `triphop`) in the text form |
| `isobront-tracker check FILE` | "Valid", or each fault with its line and the reason |
| `isobront-tracker build FILE OUT.MID` | The check, then the song file that the Tracker opens |
| `isobront-tracker save FILE [--name NAME]` | The check, then the song in the library, with its kit note. Works without the window |
| `isobront-tracker kit [--kit FOLDER]` | A description of the eight sounds |
| `isobront-tracker report SONG [--kit FOLDER]` | What the song sounds like |

`export` and `play` exist and take the text form too. `report` and `kit` also print JSON.

- The `kit` line names a kit as the Kit list shows it, or a folder. `report`, `export`, `play` and
  `save` use it when no `--kit` is given; `--kit` wins. A kit that cannot be found stops these
  commands with its name and the folder that was searched: they never go on with other sounds
  without a word. `check` only notes it, because a song is valid with any kit.
- The `title` line is the name under which `save` stores the song. The song file itself holds no
  name, as today.
- `save` does not replace a song that is in the library unless it is told to with an option.

The text form, as a sketch (the exact characters are the builder's choice):

```
isobront-song 1
title Night bus
tempo 84
kit My Set / 01-Dark

pattern beat
#   Kick    Snare   Hats    Break   Sub     Reese   Keys    Air
00  C4      .       C4      .       F1~11   .       .       .
01  .       .       .       .       .       .       .       .
02  .       .       C4/70   .       .       .       .       .
...
15  .       .       C4*3    .       .       .       .       .

pattern pad lanes Keys Air
00  F3~90   C5~90
...

order
1-4   beat
5-8   beat+pad
```

- A pattern is one bar: 16 rows, and the lanes it names (all eight when it names none).
- A cell is empty, or a key with the options the page has: velocity, gate in ticks, delay in
  ticks, a roll of 2 or 3 hits. Without options a cell is what one click on the page writes.
  Keys are named as `isobrontctl` names them. In the Break lane a cell names a slice, forward or reversed.
- The order says which patterns play in each bar. A bar may layer several patterns that share no
  lane. So an agent arranges a song by adding and removing layers, as a person does.
- A line that starts with `#` is a comment and is kept nowhere in the song file.

What `report` tells, for the whole song and for each section:

- the level of each lane and of the mix, and whether the mix reaches the limiter;
- which lanes play in which bars, as a map of the song;
- the notes that really sound, from the kit's sounds and the keys played, and where two lanes
  clash;
- where the kick and the bass lanes sound together;
- how much repeats: the number of different bars and the longest run of equal bars;
- notes that are cut by the next note of their lane.

What `kit` tells for each of the eight sounds: its length and level, whether it is a hit or a
held sound, where its energy lies from low to high, and which note or notes it sounds at its
original pitch, with how sure the measurement is. For the break: the tempo at which its 16 slices
fill one bar.

The report measures. It can show a clash, mud, a level that is off, and a song that never
changes. It cannot say whether a song is good.

### Part 3: the contest

- **The brief** is a text file: the style in Marc's words, and four fixed lines: the tempo and the
  length in bars (each one number or a range), the kit, and the number of rounds (3 unless it
  says otherwise). The tempo and the length bind: a song outside them goes back for repair like
  a song with a fault. So all songs of a contest can be compared.
- **The contestants** are a list of names with the command that runs each one, at first
  `claude --print`, `codex exec` and `agy --print`. Another program, for example a local model,
  enters with one more line.
- **A round:** the contestant gets the guide with its worked example, the kit's description and
  the brief. From round 2 it also gets its own last song and that song's report. It answers
  with one song. A song with faults goes back with the faults, up to 3 times in a round. These
  repairs are not rounds. If a round ends without a valid song, the last valid one stands. The
  two built-in songs are not in the prompt: each has 96 different bars and would cost far more
  tokens than the rest together. The record notes the size of every prompt.
- **A closed run:** a contestant must not be able to read the other songs, the table of letters or
  Marc's files, and should work without Marc's personal instructions and memory, which differ
  between the three programs. Each program is run with the switches it has for that (for example
  `claude --bare --tools ""`, `codex exec --sandbox read-only --ephemeral`, `agy --sandbox`),
  and where it runs that way, inside a file sandbox that hides the home folder except what the
  program needs for its sign-in. A trial with a secret word in a file shows for each program
  whether it is closed. What cannot be closed for a program is written on the results page, and
  that program still takes part.
- **After the last round** the songs get the letters A, B, C from the computer's random source.
  Each is rendered with the kit of the brief, at the same loudness, as a sound file, and is put
  into the song library as "Contest NAME A" and so on, so that it opens on the Tracker page.
- **The AI judges:** each contestant gets the three songs as text with their reports, with letters
  only, and ranks all three with one sentence for each. It is not told which song is its own.
- **Marc's ranking** is entered with one command. Only then the results page names the makers,
  shows the judges' rankings beside Marc's, and says how far they agree.
- **The record** of a contest holds every prompt and answer, the time of each call, and the token
  counts where a program reports them.
- A contest lives outside this repository, in `~/Music/Tracker-Contests/NAME/` unless another
  folder is named, because briefs and kit names are private.

## How it works inside

- The text form is read and written with the Tracker page's own model of a bar
  (`isobront_engine::pattern`: `Step`, `Cell`, `Pattern::read`, `Step::strikes`). So the text and the
  page cannot disagree. `text` refuses a song that has cells the page shows as MULTI, and names
  their places.
- `check` applies the faults of the text and the page's own rules: the ranges of a step, 128
  bars, 4,096 events, the last gate before the end of the song, the same key twice at once in a
  lane, and no notes on channels 9 to 16.
- `report` and `kit` measure the sampler's eight separate lanes (`Render::next_parts`) without a
  sound device and faster than the song plays. The crate has what this needs (`hound`, `libm`,
  `serde_json`); the code for pitch and for the spread of energy is written here.
- The kit note is read and written by the window, not by the engine: the kit lives in the window
  today. The store (`SongFiles` in `isobront-link`) keeps it in a file of its own beside the song.
- `save` needs the store, which is in `isobront-link`. `isobront-link` does not depend on `isobront-tracker`, so the
  dependency can be added without a circle. Which crate holds the command is the builder's choice.
- The runner never runs anything that a contestant wrote. It reads the answer as text and gives
  it to `check`.
- The runner is a script that uses the standard library only. It starts a contestant with a list
  of arguments and never through a shell, in an empty folder, with a time limit. An AI is called
  through its command-line program only.
- New code: `isobront-tracker` (the text form, the tools), `isobront-link` (the song store), `isobront` (the
  page), `tracker/contest/` (the runner). No new dependency, no `unsafe`, no change to the proof
  rule files.

## Verification

- The seven gates of the repository on the final tree of each part.
- Text to song to text gives the same text. Both built-in songs, written as text and built again,
  have the same notes as the built-in files.
- Each kind of fault that `check` knows has a test that expects its line and its reason.
- `kit` and `report` are tested with small kits made by the tests whose content is known: one tone
  of a known pitch, two tones, silence, a click. A song with a known clash is reported, the same
  song without it is not.
- The page is tested in the window tests with the software models: save, open, the kit comes back,
  a kit that is gone, the wait while the song plays, and each rule of the kit note.
- `text` is run on both built-in songs. The reviewer of this design counted no cell in them that
  the page shows as MULTI, without running the program.
- The runner is tested with stand-in contestants: small programs that answer with a valid song, a
  song with faults, nothing, or too late. These tests use no tokens. One test holds that the
  results page names no maker before Marc's ranking is in.
- Every new test is seen failing first, and every new line is broken on purpose on a copy.
- The trial with the secret word and the first real contest run on Marc's word, because they
  spend tokens of his accounts.

## Order of work

1. Part 1, the songs on the page. Gates, commit, install.
2. Part 2: the text form with `text`, `check`, `build` and `guide`; then `kit` and `report`. Gates,
   commit, install.
3. Part 3, the runner, with a trial run on stand-in contestants. Then the first real contest.

Each part gets its own plan.

## Decided by me, change it if you disagree

- A saved song remembers its kit, with the six rules of the kit note in Part 1. The menu did not
  ask this. The rule most open to another choice: opening a song does not change the kit of the
  next start.
- `isobront-tracker save` puts a song into the library without the window and replaces nothing unless
  told to. The `kit` line of a song binds the tools.
- The tempo and the length of the brief bind.
- The prompt holds the guide's worked example and not the built-in songs.
- A contestant runs closed as far as its program allows, and one that cannot be closed still
  takes part, with a note on the results page.
- The tools are commands of `isobront-tracker`, not a new program and not a server for one provider's
  tool protocol. Such a server can wrap the commands later.
- The runner drives the rounds, and a contestant has no files and no shell in a contest.
- Each judge ranks all three songs, its own among them, without knowing which is its own. The
  menu said "the other songs". This way the table is whole, and it shows whether an AI prefers
  its own song.
- Each program runs with the model and the effort of its own settings unless the brief names
  others, and the results page records them.
- 3 rounds and 3 repairs a round unless the brief says otherwise.
- The sound files for listening have the same loudness.
- The Atari program is not changed.

## Decided by Marc (2026-12-27, by menu)

- The written form: "Tracker text".
- The judge: "Ears plus AI judges".
- The work of a contestant: "Rounds with feedback".
- The design as a whole: "Approve, order 1-2-3".

## Gaps / not covered

- A measurement is not an ear. Nothing here can say that a song is good except Marc's listening.
- Finding the notes of a dense or noisy sound can go wrong. `kit` says how sure it is, and how
  good that is on real kits is not known before it is built.
- Antigravity gave no answer on this node on 2026-12-27 (40 seconds, one try). Without a sign-in
  the contest runs with two contestants.
- The token cost of a contest is not measured. The first run will show it.
- The switches of the three programs for a closed run are from their help texts of 2026-12-27.
  None was tried, and neither was a file sandbox around any of them.
- No import or export of MusicXML or ABC.
- Songs written by agents are not run on the Atari or in its emulator by this design.
- One contest is three songs and one listener. It is one result, not a ranking of the AIs.
- The statements on XML formats in "Approaches" are from the writer's knowledge and were not
  looked up.
