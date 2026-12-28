# Do repeated requests get faster?

28 December 2026 · strixy · CozyCode and ActionShell

**Sometimes.** An exact request can become a local operation after one
successful example. Repeating an arbitrary agent workflow in different
words, in a different folder or from a different client still has gaps.

```mermaid
flowchart TD
  A[Type or speak] --> B{Where?}
  B -->|Terminal| C{Command, math or request?}
  C -->|Command or math| D[Local result]
  C -->|Request| E{Reliable match?}
  B -->|CozyCode| F[Check project rules and shared actions]
  F --> E
  E -->|Yes| G[Run and check the result]
  E -->|Close, in shell| H[Ask model to pick a number]
  E -->|No| I[Ask agent with context]
  H --> G
  H -->|No choice| I
  I --> J{Clean reusable steps?}
  J -->|In the shell| K[Remember for this folder]
  K -->|Same words again| L[Replay without inference]
  L -->|Success| M[Promote to named action]
  M --> E
  J -->|No| N[Keep conversation evidence]
  G -->|Failure| O[Inspect partial effects before repair]
```

## What to check next

- [ ] **Repeat a new task** in a second process.
  - [ ] Record the first successful run and the next two runs.
    - [ ] Check the actual effect, wall time, fresh tokens and cached tokens each time.
- [ ] **Check the intended target** before trying a shortcut.
  - [ ] Ask for the same result with typos, a correction and a second target.
    - [ ] Verify each device independently, including devices meant to stay unchanged.
- [ ] **Change the environment** between requests.
  - [ ] Rename a target, remove a dependency and interrupt the second step.
    - [ ] Verify that the working first step is preserved and the broken rule is retired or repaired.
- [ ] **Compare clients** after each success.
  - [ ] Repeat from the shell, chat, CozyCode and a new session.
    - [ ] Show why the request ran locally or needed a model. Keep the action and its outcome visible.

## What broke in Imp

The last saved session I found before this review was on December 26.
It ends after an unknown command, `list`, with no saved answer. The record
does not establish whether generation failed, was stopped or never finished.
An earlier bedtime request on December 23 failed during the routine,
searched for actions relative to the wrong directory, probed device state
repeatedly and ran into the step limit. There was evidence of a failed
device transition. A new prompt cannot make a disconnected device respond.

The longer lighting and television examples came from the original report.
They predate this install. Their call counts describe the reported runs only.

| Symptom | What I checked or changed | Still to prove |
| --- | --- | --- |
| Second pause still involved an agent | The old `imp` command pointed to a different executable. It now follows `bs`. Pause resolves directly to `tv-pause`. | Verify a real pause, resume externally, repeat in a new terminal and read back playback state. An existing shortcut cannot prove learning. |
| Stop extending the desktop powered down the TV | The installed dry run selects `tv-screen-off`. | Verify the TV stays on and the desktop output detaches. Check wake after power-off separately. |
| A correction lost the lights | Corrections now reuse the terminal conversation. A negative correction bypasses a speculative action match. One extra dry run caught a dangerous guess. The old resolver turned “turn it back on” into a movie named “it back”. Unresolved pronouns now go to the conversation. The fallback digest covers up to six recent turns in 30 minutes with a 1,200-byte budget. | Check cross-terminal references and ambiguous pronouns. A resumed session can be much larger than a digest. |
| Different colors took 29 calls, then 25 | The terminal could resolve two targets while the composer could not. Both now plan two distinct devices. The desktop checks each step and stops on failure. | No physical color change was requested for this audit. A sequence has no single undo. A completed first step can remain in effect. |
| Rainbow took 61 calls and blinked | The current action asks for a smooth synchronized effect and checks the controller state. The agent guards against repeated calls and guessed shell arguments. | Controller status cannot prove smoothness. Varied failed MCP calls can still waste turns. A missing light must be reported separately. |
| Typos and unknown commands | The two misspelled Silicon Valley examples and the Seinfeld example all selected TV playback. The title text still carried spelling errors. Hello and the missing tree command reached the agent in dry runs. | Verify the selected media ID against the library. A correct action name alone proves very little. |
| Chat forgot a solved request | Chat now records reusable, self-contained command bodies and can replay them. A test solved a fresh file request in chat and repeated it from another process with zero new model calls. | Work requiring disambiguation, edits, or mixed failures can remain unlearnable. |

## How much of the vision exists?

| Area | Evidence | Remaining gap |
| --- | --- | --- |
| One prompt | Bash integration, math, automatic effort, typeahead, failure handling, chat and slash commands including `/goal`, `/undo`, `/rewind`, `/revert`, `/loop` and `/schedule` exist. | A persistent chat, ordinary login shell and a structured provider session have different context and approval paths. Some failed commands ask before retrying. |
| Small context | The gate can avoid inference. Nearby actions can become a numbered choice. Tools, skills and actions can be searched on demand. Time and folder accompany agent requests. | The picker can exceed one output token. No universal sub-millisecond guarantee covers model selection, starting another process or device checks. |
| Learn and adapt | ActionShell stores candidate steps, promotes a successful repeat, can extract steps from a messy run and has repair tests. The agent can manage actions. The shell has a Bend ranker and Rust executor. The project includes Lean checks. | Same-folder replay and learned aliases do not amount to general semantic substitution. Some distillation uses another model call. No evidence shows an automatically evolved language improving every task. |
| CozyCode | Shared ActionShell actions, editable local actions, project-specific lessons, one-use menus and failed-match feedback exist. See [the action language](action-language.md). | Arbitrary provider tool histories do not automatically compile to validated actions. The desktop uses subprocess calls and waits up to 500 ms on send for a match. |
| Awareness | Context preview, capture, source lists, time, other threads, current resources and optional shell summaries are available. | An enabled integration is no guarantee a provider loaded it. A local event log cannot recreate a hidden provider context. |
| Knowledge | `bs know` reported 559,538 Simple English Wikipedia passages and 7,857 book passages. | Full English Wikipedia, current removable-drive coverage, MOBI coverage and a general MCP interface were not established. |
| Voice and GPU | The voice listener and GPU guard were running under legacy service names. Force controls exist in the CLI. Two generations of the brain service were listening on different sockets. | Service migration and a unified desktop toggle need review. No GPU eviction, microphone test, permission change or service shutdown was performed. |

## Measurements

These are checks of a particular machine and model. They are separate
from a release decision. The shell's GOAL.md criteria remain unchanged.

| Check | Result |
| --- | --- |
| Action definitions | 55 validated, zero definition errors |
| Request routing with learning off | 33/35 target requests and 11/11 alternate wordings |
| Gate over 10,000 commands | 0.226 ms p99 |
| Math | 80/80 correct, slowest 0.130 ms |
| Atuin autocomplete | 63,807 commands, 65.5% exact after one character on the held-out sample. Replay p99 2.295 ms, live p99 0.683 ms, 0 of 1,998 requests unanswered |
| First request | 441 input tokens in the scratch fixture. 175 for instructions, one for the task, **265 for the harness**. The target is 256. Folder text affects the result. |

The mail and Maps actions require the missing `deputy` program. Both go to
the agent here. A missing mail action previously risked invoking Bash's
`read` builtin. Restoring those shortcuts needs adapters for the installed
mail and browser connectors with read-back checks. No inbox or route
was opened to test them.

### A fresh request, repeated in separate processes

I used `python3 evals/repeat.py` in the ActionShell repository. Each
process started with the same isolated home and working folder. The home
initially had no user actions, memories, skills or MCP configuration.
The request asked for a file named `shade.txt` containing just the word
indigo. The check moved the file away before each repeat, then inspected
the newly created file. The script measured elapsed time and differences
in the local model server's counters.

| Attempt | Correct file | Time | Model requests | Input including cache | Output |
| --- | --- | ---: | ---: | ---: | ---: |
| First | Yes | 2,215.1 ms | 2 | 569 | 60 |
| Second | Yes | 33.6 ms | 0 | 0 | 0 |
| Third | Yes | 23.4 ms | 0 | 0 | 0 |

This is one observed sequence. It does not establish that every task gets
faster every time. For device tests the equivalent check is a separate
read of actual device state after changing it back between trials.

### Local coding comparison

The same ten repair tasks ran with the local Qwen4 35B A3B model on
Strata. I used ActionShell's `evals/run.sh` and task checkers. Each had a
55-second limit per task. Checkers ran even when a harness reached the
limit. Tokens per solved task count fresh input plus output across **all**
tasks, divided by the number that passed. Cached input is reported separately.

| Harness | Solved | Total time | Fresh input | Cached input | Output | Tokens per solve |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| ActionShell | 10/10 | 176 s | 28,811 | 97,282 | 10,995 | 3,981 |
| OpenCode | 9/10 | 365.5 s | 210,579 | 804,532 | 15,353 | 25,104 |

The Rust word-count task missed the OpenCode cutoff. I retained its first
C result, then reran the remaining tasks with the Node and Python binaries
on PATH because the isolated OpenCode home could not use the version
manager's trust database. The interrupted file-organizing run was repeated.
The two programs used the same model server sequentially. Desktop builds
were also running, and the server cache was warm. This is a single
diagnostic comparison. The chat reuse and pronoun fixes landed after
the coding run. The direct coding path used the existing prompt.

ActionShell's older three-run median was 2,188 tokens per solve. This
run was more expensive. The ten tasks do not establish a regression's
cause or meet the three-run acceptance criterion. Use separate idle
runs with fixed paths, identical tool access and equal cache conditions
before claiming a speed record. A second first-request measurement from
the home directory counted 240 harness tokens. The longer scratch path
still missed the limit. Count the actual folder in every test.

## Where to look

- CozyCode's [composer](../desktop/src/actions/shell.rs), [action bridge](../src/actionshell.rs) and [failure review](../src/actionshell/review.rs) decide which runs can bypass inference.
- [Model context](../GUIDE.md#model-context) explains the difference between captured input, assembled previews and local sources.
- ActionShell's `ARCHITECTURE.md` and `GOAL.md` describe the intended design and acceptance criteria. Follow `src/main.rs` from `request` to `resolve_request`, `replay` and `keep`. See `src/desk.rs` for checked plans and `src/rpc.rs` for the opening model input.
- Run `bash evals/checks/B1.sh` for dry routing. A full acceptance run can operate devices and change the GPU state. This review used isolated tasks and read-only checks.
