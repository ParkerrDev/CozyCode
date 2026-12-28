# CozyCode approval review

In a 24-hour sample ending December 27, 2026 at 10:31 pm Pacific, 14
threads had a message or activity update. Four had no tool activity.
Of 7,447 recorded activities, 395 had a failure flag. A failed test,
an interrupted command or a search with no matches can set that flag.
It does not establish who authorized an operation.

| Finding | What the records showed | Change |
| --- | --- | --- |
| 28 connector rejections | 21 device calls, four repository creation calls and three storage calls returned the exact rejection string. A fifth repository attempt had no retained result body. | The provider adapter now recognizes connector requests and checks the thread's access before posting a card. |
| 27 database lock errors | 19 task edits, four task reads, two quiet requests, one coordination message and one question failed on a busy database. | Reading unchanged tasks avoids the writer. Edits and acknowledgements share a transaction. Pending questions survive a temporary lock. |
| 16 research tool errors | A configured GitHub research extension pointed to a missing Python script. | CozyCode reports the missing entry point and skips that server until the file or path is restored. |

The counts use retained tool results and exclude error strings quoted in
source code or ordinary shell output. Nine decisions were saved across
the sample. Earlier results can expire. The rejection string by itself
cannot distinguish a refusal from a request the host failed to show.

## Why the repository call stalled

The thread already had sudo access. It had no saved decision for any
of the five attempts. The provider sent a connector confirmation that
the adapter did not understand. The connector reported a rejection.
Repeated calls hit the same problem.

The initial fix sent every confirmation to the desktop, even after a person
had selected Sudo. The provider now checks the effective thread access and
active turn together. Codex stays interactive so the host receives requests
and can distinguish a tool call from a question. With Sudo, the host answers
validated commands, file edits and named tool calls for that turn. A file
or network permission is limited to the requested scope and the current
turn. Grok and BrainShell check the same access before asking about a tool.
These actions do not create a record claiming the person clicked Allow.

For manual review the desktop shows the connector, tool, supplied arguments and reason
above the composer. **Allow once** answers the displayed request.
**Deny** declines it. A new request has its own ticket. Withdrawing one
request does not answer the next. Additional provider permissions apply
only to the reviewed turn.

An anonymous confirmation or a connector request without a turn ID still
needs a person. A tool can require its own sign-in, device policy or
saved-password approval. Unsupported forms, private input and identity challenges
cannot be approved with a generic button. The adapter reports an
undisplayable request without treating it as consent.

## When an older turn survives an update

A desktop restart can reconnect to an earlier worker with its own
permission handling. In an isolated test, build 31216251 emitted an
approval card for a named `openair_run` request under Sudo. Build 31219707
completed the same simulated calls without emitting a card. The worker
that starts the next turn uses the installed build when compatible.

Workers now check effective access again while a validated command,
connector or root request is pending. Only an unanswered ticket for the
active turn is eligible. The worker keeps the original request type in
memory. A label in a message cannot identify an eligible operation.
Changing access leaves explicit denials, separate confirmations, password
entry and personal questions intact. Choosing Sudo from a root command
card answers the ticket and sets access in one transaction. A stale card
cannot change the thread's access.

The desktop checks replayed tickets against the store and ignores
duplicate notifications for the same ticket. Use `cozycode inspect THREAD`
to see effective access. The MCP `status` response also reports access
for each running thread.

## How to check a report

1. Identify the thread, tool and action. Check the decision card and the
   exact error before attributing a refusal to the person.
2. Check the thread access level and the tool's own policy separately.
   A missing executable, wrong browser context, invalid arguments,
   duplicate folder or oversized response needs a different fix.
3. If an operation might have reached a service, check its result before
   retrying. A database retry must never resend a provider call.

After an update, use a fresh turn for provider changes. See the
[desktop update guide](desktop-updates.md) for worker replacement.
Run `python3 -B tests/connector_approvals.py ~/.local/bin/cozycode` on Linux
to exercise two queued decisions, a withdrawn request, a stale ticket
and two Sudo calls without prompts in an isolated workspace. The test uses
a scripted provider, switches access while a request is outstanding
and creates no repository.

Run `cargo test -p omarchycode-desktop sudo_worker_handles` for the
desktop socket test. Set `COZYCODE_TEST_WORKER` to the absolute path of
an installed desktop executable to exercise that build. The test uses
an isolated workspace and a scripted provider. No device call leaves
the fixture.
