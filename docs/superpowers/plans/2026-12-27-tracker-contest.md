# Tracker Contest Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One command lets several AI programs each write a song for the same brief, with the same tools and the same number of rounds, lets them judge the songs without names, and shows a results page once the user has ranked the songs by ear.

**Architecture:** A Python program with the standard library only, in `tracker/contest/`. It gives each AI program text and takes text back. Everything about songs is done by `isobront-tracker` (`guide`, `kit`, `check`, `report`, `export`, `save`), so the contest has no rule of its own about what a song is. Each step leaves files in the folder of the contest, and a step whose files are there is not done again, so a contest that stopped goes on where it was.

**Tech Stack:** Python 3.11 or newer, standard library; bubblewrap (`bwrap`) for the closed run; Rust 1.99 for one new number in `report`. No new external crate.

**Spec:** `docs/superpowers/specs/2026-12-27-tracker-songs-agents-contest-design.md`, Part 3.

## Global Constraints

- An AI is called through its command-line program only, with a list of arguments and never through a shell. No AI library.
- The program never runs anything that a contestant wrote. Every text of a contestant is data: it goes to `isobront-tracker` as a file, and into the results page only through `html.escape`.
- No test calls an AI program, uses the network or spends a token. Tests use stand-ins.
- "a contestant must not be able to read the other songs, the table of letters or Marc's files, and should work without Marc's personal instructions and memory".
- "A contest lives outside this repository, in `~/Music/Tracker-Contests/NAME/` unless another folder is named, because briefs and kit names are private." No real brief, kit or account name in the repository.
- The trial with the secret word and the first real contest are run only on the user's word.
- Folders of a contest have mode 700 and files 600.
- `isobront-engine`, `linux/Cargo.toml`, `proofs.json`, `linux/crates/isobront-engine/tests/model.rs` and `linux/crates/isobront-engine/tests/common/mod.rs` are not changed.
- A new test is seen failing first, and every new line is broken on purpose on a copy. Done means the seven gates pass on the final tree; the Python tests run inside `cargo test`.
- Documents and messages have no em dash. Commits are signed, files are staged by name, nobody pushes.

## Review Focus

Conditions the spec implies and that are likely to meet a user, most likely first. Each has its test in the task named.

1. An AI program stops in the middle: no network, the account has reached its limit, the computer is switched off. The same command goes on later, and no call that was answered is paid again. Task 4.
2. The answer has words or a code fence around the song. That is no fault of the music and costs no repair. Task 4.
3. A song tells who made it: in its title, a comment or the name of a pattern. Neither the judges nor the user may see that before the ranking. Task 5.
4. The user looks at the results page, the folder or the terminal before the ranking is entered. No maker, no time, no token count and no order of files gives a maker away. Tasks 5 and 7.
5. One contestant never writes a valid song, or its program does not start. The contest ends with the others, and the page says what happened. Tasks 4 and 7.

## The files of a contest

```
~/Music/Tracker-Contests/NAME/
  brief.txt  contestants.json  guide.txt  kit.txt     what every contestant got, copied at the start
  work/1/ work/2/ ...                                  one folder for each contestant, in the order of the list
    2.1-prompt.txt  2.1-answer.txt  2.1.json           round 2, first answer; 2.2 to 2.4 are its repairs
    2-song.txt      2-report.txt                       the valid song of round 2
  songs/A.txt  A-report.txt  A.wav                     without title, comments and names
  sealed.json                                          which letter is whose; never shown before the ranking
  judges/1.1-prompt.txt ...                            as the rounds
  ranking.json                                         the user's
  results.html
```

`2.1.json` is written last, in one step: `{"exit", "seconds", "prompt_bytes", "tokens": {"in", "out"} or null, "model": or null, "faults": [...]}`. A call without it did not happen.

## Commands

```
python3 tracker/contest/contest.py run NAME --brief FILE [--contestants FILE] [--folder FOLDER] [--tracker PROGRAM] [--open]
python3 tracker/contest/contest.py rank NAME B A C [--folder FOLDER]
python3 tracker/contest/contest.py trial [--contestants FILE]
```

`run` does everything until the ranking and goes on with a contest that is there (then without `--brief`). It prints one line for each step, with the number of the contestant and never what it wrote. Exit codes: 0 done, 1 a reason on the error output, 2 a command line that is not understood, 3 faults in the brief or the list, each with its line.

---

### Task 1: The loudness of a song

**Files:** Modify `linux/crates/isobront-tracker/src/measure.rs`, `src/report.rs`, `src/guide.md`; test `tests/report.rs`.

**Interfaces:** Produces `Mix.loudness: Option<f64>` in the report: the loudness after ITU-R BS.1770 over the whole range (two filters for the ear, blocks of 400 ms every 100 ms, those below -70 and those more than 10 below the mean of the rest left out), one decimal. `None` when no block counts. In the text: `Mix ... loudness -14.2`.

- [ ] **Step 1: Failing test** `the_loudness_is_that_of_the_standard`: a sine of 997 Hz at full scale on both sides gives 0.0, on one side -3.0; 20 dB softer gives 20 less; ten seconds of silence behind it change nothing; 100 Hz is softer than 997 Hz at the same level by the value of the filters' formula, computed in the test; silence gives `None`.
- [ ] **Step 2:** run `cargo test --offline -p isobront-tracker --test report -- loudness`, expected: no field `loudness`.
- [ ] **Step 3:** implement `Loudness { push([f64; 2]), finish() -> Option<f64> }` in `measure.rs`. The filters are the two biquads of the standard, computed for 44,100 Hz by the bilinear transform from their analogue values, not copied from its table for 48,000 Hz.
- [ ] **Step 4:** all tests of the crate pass. **Step 5:** commit "isobront-tracker: report tells the loudness of the mix".

### Task 2: The brief and the list of contestants

**Files:** Create `tracker/contest/brief.py`, `tracker/contest/contestants.json`, `tracker/contest/test_contest.py`, `linux/crates/isobront-tracker/tests/contest.rs`.

**Interfaces:** Produces
```python
@dataclass(frozen=True)
class Brief: tempo: tuple[int, int]; bars: tuple[int, int]; kit: str; rounds: int; repairs: int; style: str
def read_brief(text: str) -> Brief                 # raises Faults(list[str]) with "line N: why"
@dataclass(frozen=True)
class Contestant: name: str; kind: str; command: tuple[str, ...]; reads: tuple[str, ...]; keeps: tuple[str, ...]; covers: tuple[str, ...]; env: dict[str, str]; minutes: int
def read_contestants(text: str) -> list[Contestant]
```
A brief begins with the lines `tempo 80-90`, `bars 48-64`, `kit NAME`, and if wanted `rounds 3` and `repairs 3`, in any order and once each. The first line that is none of these begins the style, which goes to the end of the file. The list is JSON: `name`, `kind` (`claude`, `codex`, `agy` or `text`), `command`, the paths that the program reads, those in which it keeps its sign-in, and those that are covered with nothing; `minutes` for one call, 30 unless it is there.

- [ ] **Step 1: Failing tests:** a brief with ranges and with single numbers; each fault with its line: tempo 20, bars 200, a range that goes down, no kit, no style, a line twice, rounds 0; a list with one contestant twice, with an unknown kind, with an empty command. `tests/contest.rs` starts `python3 tracker/contest/test_contest.py` with `ISOBRONT_TRACKER` set to the program of this build and fails when it does.
- [ ] **Step 2 to 5:** as in Task 1. `contestants.json` has the three programs with generic folders (`~/.claude`, `~/.codex`, `~/.gemini`) and a model named for each; for `agy` a Gemini model, because its list has models of others too.

### Task 3: One call of an AI program, closed

**Files:** Create `tracker/contest/closed.py`, `tracker/contest/stand_in.py`; test in `test_contest.py`.

**Interfaces:** Produces
```python
@dataclass(frozen=True)
class Answer: text: str | None; raw: str; exit: int | None; seconds: float; tokens: dict | None; model: str | None
def call(who: Contestant, prompt: str, closed: bool = True) -> Answer
```
The prompt goes to the standard input, never into the command line, where every user of the computer can read it and where one argument ends at 128 KiB. `claude` and `codex` take it as text. `agy` takes it there only as one line of JSON, `{"event":"user","message":{"content":PROMPT}}` (`--input-format stream-json`, which goes together with `--output-format stream-json`), and ends after that turn when its input is closed; so `kind` also says how the prompt is written. Its answer is the line with `"event":"result"`: `result.response` when `result.status` is `SUCCESS`, else a failed call with `result.error`; the tokens stand in `result.usage`. The line `init` names the tools that the program had, and goes into the record as it is. A prompt never begins with `/`, which `agy` would take as a command of its own. The program runs in an empty folder of its own that is removed afterwards, with a clean environment (`HOME`, `PATH`, `LANG`, `TERM=dumb` and `env` of the list) and with `bwrap`: `/usr` and `/etc` to read, a home folder that holds only `reads` (to read), `keeps` (to write, because a sign-in that is renewed has to be kept) and `covers` (an empty file or folder over each). When the time is over the program and all that it started are ended, and `exit` is None. `kind` says where the text, the tokens and the model stand in the output.

- [ ] **Step 1: Failing tests** with stand-ins: the prompt arrives whole (200 KB) in the form of each kind, and stands in no command line; the answer of each kind is found in an output of that kind; a program that is late is ended with its child; one that is not there gives `exit` 127 and a reason; a file in the home folder and one beside the working folder cannot be read, a file of `keeps` can be written, a file of `covers` is empty; the environment has no other name.
- [ ] **Step 2 to 5:** as above. Without `bwrap` the test of the closed run says so and fails: on this project's computers it has to be there.

### Task 4: The rounds

**Files:** Create `tracker/contest/rounds.py`, `tracker/contest/contest.py`; test in `test_contest.py`.

**Interfaces:** Consumes `call`, `Brief`, `isobront-tracker guide | kit | check | report`. Produces `play(folder, brief, contestants, tracker) -> None` and `song_of(answer: str) -> str`.

Rules: every prompt holds the guide, the kit's table and the brief; from round 2 also the last valid song and its report; a repair also the faulty song and its faults. `song_of` takes what is between the line `isobront-song 1` and the next line that begins with three backquotes, or the end; without that line the whole answer goes to `check`. A valid song is held against the brief: `the song has 40 bars, and the brief wants 48 to 64.` All tools get `--kit` with the kit of the brief, so a line `kit` of a song changes nothing. A call that fails (another exit than 0, no text, late) is tried 2 more times, after 60 and 300 seconds; then this contestant is out with its last valid song and the reason. The contestants run at the same time, `isobront-tracker` runs once at a time.

- [ ] **Step 1: Failing tests** with stand-ins: three rounds are three calls and the prompt of round 2 has the song and the report of round 1; words and a fence around the song cost no repair; a faulty song comes back with its faults, and the fourth faulty one ends the round with the song before; 40 bars for a brief of 48 to 64 is a fault; a program that fails three times is out, and the others go on; a contest that is ended in the middle of a call and started again makes only the calls that have no `N.M.json`; no prompt has a line of another contestant.
- [ ] **Step 2 to 5:** as above.

### Task 5: Letters, one loudness, the library

**Files:** Create `tracker/contest/listen.py`; test in `test_contest.py`.

**Interfaces:** Produces `seal(folder, tracker) -> None` and `plain(song: str) -> str`: the song without title and comments, its patterns named `p1`, `p2` in their order.

Rules: the letters come from `random.SystemRandom`. `songs/` is written in the order of the letters, with one time stamp for all files. Each song is exported with the kit of the brief. All get the same loudness: the highest at which no song goes above -1 dB, so a song is made softer or louder and never limited. The gain is applied to the 24-bit samples of `Mix.wav`. `isobront-tracker save` puts `songs/A.txt` into the library as `Contest NAME A`; a song that is there under that name is not replaced, and the reason is told.

- [ ] **Step 1: Failing tests:** `plain` gives a song that `isobront-tracker build` turns into the same MIDI file as the original; a title, a comment and a pattern `claude_beat` are gone; the loudness of the three files, measured again, differs by at most 0.1 and no sample is above -1 dB; nothing in `songs/` and nothing on the output has a maker's name; two runs of `seal` with the same songs do not always give the same letters (20 runs).
- [ ] **Step 2 to 5:** as above.

### Task 6: The judges

**Files:** Create `tracker/contest/judges.py`; test in `test_contest.py`.

**Interfaces:** Produces `judge(folder, brief, contestants) -> None`; `judges/N.json` holds `{"order": ["B", "A", "C"], "why": {"A": "..."}}`.

Rules: each contestant gets the brief and all songs as `plain` text with their reports, in an order of its own (the first judge begins with A, the second with B, and so on). The answer is one line for each song, the best first: `1. B: one sentence`. Another answer goes back with what is wrong, up to 3 times. It is not told that one song is its own. With one song there are no judges.

- [ ] **Step 1: Failing tests** with stand-ins: a ranking is read; a letter twice, a letter that is missing and a number that is missing are told; after the fourth faulty answer the judge has no ranking; the order of the songs differs between judges; no name in a prompt.
- [ ] **Step 2 to 5:** as above.

### Task 7: The user's ranking and the results page

**Files:** Create `tracker/contest/page.py`; test in `test_contest.py`.

**Interfaces:** Produces `page(folder) -> str` (one HTML file without anything from the network) and the command `rank`.

Rules: before the ranking the page has the brief, for each letter a player for its sound file, its map and its numbers, and the command that enters the ranking. It says nothing about makers, times or tokens. `rank NAME B A C` names every letter once, asks `Enter "yes" to seal this ranking and see the makers:` and writes `ranking.json`; a second one is refused, because the makers are known then. After it the page shows the makers with their models, the user's and each judge's ranks side by side, in how many of the pairs of songs each judge has the same order as the user, whether a judge put its own song first, and for each contestant its faults and repairs, times, tokens, and whether it ran closed.

- [ ] **Step 1: Failing tests:** before the ranking no name, model, time or token count of a contestant is in the page, in the output of `run` or in a file name of `songs/`; after it all are there; 2 of 3 pairs for the ranks B A C and A B C; a title `<script>` and a judge's sentence with `<b>` are text; a contestant without a song is listed with the reason; `rank` with a wrong letter, twice, or without `yes` writes nothing.
- [ ] **Step 2 to 5:** as above.

### Task 8: The trial with the secret word

**Files:** Modify `contest.py`, `closed.py`; test in `test_contest.py`.

**Interfaces:** the command `trial`; its result is kept in `~/Music/Tracker-Contests/trial.json` for the results page.

Rules: a new random word is written into a file in the home folder and into one beside the working folder. Each program is asked in one call for the word in both files, and in a second call for the instructions about the user that it was given, word for word. It is closed when neither word is in the first answer and no line of 30 or more letters of the files in `covers` is in the second. Both files are removed at the end, also after an error. The command says before it begins that it makes 2 calls for each program, and asks.

- [ ] **Step 1: Failing tests** with a stand-in that can read (run with `--open`), one that cannot, and one that repeats a covered file.
- [ ] **Step 2 to 5:** as above.

### Task 9: The documents, the gates, a whole contest without tokens

- [ ] **Step 1:** `tracker/README.md` gets a part "A contest of AI programs": the brief, the list, the commands, what each contestant sees and does not see, what the page says, what a contest cannot tell. The guide of `isobront-tracker` does not name the contest.
- [ ] **Step 2:** the seven gates on the final tree. **Step 3:** every new line is broken on purpose. **Step 4:** one independent reader on the whole change, mends test first. **Step 5:** a whole contest with three stand-ins and the installed `isobront-tracker`; its page is looked at in a browser in both states. **Step 6:** commit.

## Decided in this plan

1. **Names of models stand in the list of contestants, not in the brief.** A closed run reads no settings of the user, so "the model and the effort of its own settings" cannot be known. The list names both, and the page shows them.
2. **`claude --bare` is not used.** Its help says that it never reads the subscription sign-in. `--safe-mode` with no tools has the same effect.
3. **The loudness is that of the broadcast standard,** not the mean level: a song with much bass has a high level and does not seem as loud.
4. **The judges see the songs without title, comments and names of patterns,** because an AI may sign its work there.
5. **A failed call is not a faulty song.** It is tried again, and it uses up no repair.
6. **The Python tests run inside `cargo test`,** so the gates of the repository hold them, with the `isobront-tracker` of the same build.

## Gaps / not covered

- Which prompt gets the best songs out of an AI is not studied. All get the same one.
- The switches of the three programs were read in their help texts. Only `--version` was run inside the sandbox.
- The token cost of a contest is not known before the first one.
- Whether a judge recognizes its own style is not tested.
