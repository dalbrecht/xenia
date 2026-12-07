# Always-on agents

Xenia coordinates standing agents across short runs. The controller persists
events, timers, memory and outcomes; worker agent processes stop between runs.
Existing manually submitted conversations remain compatible. The design follows
[Anthropic's surrounding agent primitives](https://claude.com/resources/articles/building-always-on-agents).
See the [implementation tickets](always-on-plan.md) for scope and evidence.

## Operator workflow

1. Register a project and an upgraded eligible worker. Older worker engines
   can still run manual jobs but do not claim always-on runs. Use Native or Hybrid execution for
   always-on task tools.
2. Open **Agents**, choose **Create agent**, select the project/runner, and write
   standing instructions describing what to do, when to report and when to ask.
3. Review **Instructions and coordination policy**. Defaults are 24 runs per UTC
   day, one concurrent run, at least 60 seconds between starts and a 30-minute
   execution deadline. Counts include dispatched failed/canceled work.
4. Enter a task objective. Its inbox starts execution when policy and worker
   availability permit. **Runs → View execution** opens normal job output.
5. Inspect **Attention** for outcomes and questions. Open the task to answer,
   inspect/edit memory, manage timers or send another message.

**Pause agent** prevents new claims and task-tool calls; it does not terminate an
already executing runner. **Cancel task** requests running-job cancellation and
cancels pending events, timers and requests. Completion/cancellation never
deletes worktrees or branches; cleanup remains explicit.

`POST /api/agents/detail {id}` returns the task with its memory, shared notes,
inbox events, timers, waits, runs and `messages`: the agent's last 50 messages to
you (`seq`, `id`, `run_id`, `kind`, `body`, `created`, `acked`), newest first.
Unlike `/api/agents/outbox`, which lists only unacknowledged messages across all
tasks, these stay after you acknowledge them, so a client can show the task as a
conversation.

## Model, dispatch and recovery

An **agent** owns project/runner selection, instructions and versioned policy.
A **task** owns an objective and portable memory. A **session** groups runs;
provider session IDs remain in jobs. A **run** links a bounded event batch to
one job. An **attempt** records node, worker instance and an expiring capability.
Legacy jobs are unchanged.

Task states are `idle`, `running`, `sleeping`, `waiting`, `budget_exhausted`,
`blocked`, `completed`, and `canceled`. `running` includes queued execution;
inspect the linked job for worker availability. Independent tasks can run in
parallel within agent/node limits. One task has one queued/active run. Related
runs reuse the original worker, provider session and retained worktree. Send
follow-ups through the task inbox; ordinary `/api/followup` rejects agent runs.

The dispatcher transaction attaches up to eight events to one job. Final reports
commit successful staged timer/wait/message effects with run completion
and event acknowledgement. Failed/canceled runs discard staged success effects.
An invalid effect rolls back the whole staged effect batch and blocks the task while
accepting the worker report, so report replay cannot become stuck. Versioned progress checkpoints persist
immediately, with author run/outcome metadata; a failed run does not erase its
last checkpoint or imply that checkpoint describes verified completion.

Unknown execution never triggers automatic retries. Inspect and stop surviving
processes and resolve the job through existing recovery controls first.
**Start fresh session** explicitly queues recovery using portable memory in a
new provider session and worktree. Old transcripts and uncommitted changes are
not restored. Resume failures are surfaced instead of silently starting over.

## Inbox and external events

Task messages, external events, timer firings, recovery requests and answers go
through the durable inbox. `(task, source, source_id)` is unique: identical
replays return the existing event, while conflicting content fails. Ordinary
pending events have a 256-event limit; reserved control slots allow operator
answers and recovery even when those ordinary events fill the inbox. Processing
is at least once with idempotent database effects; arbitrary external tool side
effects do not have an exactly-once guarantee.

Create a credential under **Event sources**, copy it once, and send:

```http
POST /api/agent-events
Authorization: Bearer <source-credential>
Content-Type: application/json

{"task_id":"<task-id>","source_id":"<delivery-id>","payload":{"message":"CI completed","url":"https://ci.example/run/123"}}
```

This is generic authenticated intake. A webhook bridge must verify its provider
signature before forwarding. Source credentials can append only to existing open
tasks of their agent; they cannot read memory, alter policy or approve work.
Revoke them in the PWA. Incoming payloads and repository content have no authority
to change standing instructions or permissions.

## Timers and availability

The controller checks due timers every second, atomically inserting an event and
advancing/finishing the timer. A browser connection is unnecessary. Paused agents
do not fire timers or claim work. Events wait while a task needs input or has
exhausted its daily budget (reset at 00:00 UTC).

API due times are UTC epoch seconds. The PWA converts device-local input to UTC.
Recurrence uses elapsed seconds, not calendar cron: 86,400 seconds does not shift
for daylight saving. Missed repeats coalesce to one wake, then advance to the
first future occurrence. Pending/active occurrences suppress overlapping timer
wakes; task execution remains serialized.

The controller must be running; workers must be awake and reachable to execute.
The macOS LaunchAgent starts at login, not before login. See
[installation](installation.md) for service setup, private networking and backups.

## Memory, waiting and runner tools

Every run receives standing instructions, objective, saved `progress`, a memory
index and recent operator-visible messages. Other notes can be read on demand.
Store decisions/progress and pointers to source systems. Memory has expected
versions, author/run provenance and timestamps: 64 entries, 32 KB per entry,
256 KB total. Operator edits wait until active execution finishes. Use memory scope `agent`
for notes shared across this agent's tasks; default scope `task` holds task
progress. Shared notes also use version checks and a bounded index.

Both adapters describe invoking the bundled executable with JSON on stdin:

```sh
printf '%s' '{"action":"memory.read"}' | /path/to/xenia agent-tool
```

`XENIA_RUN_DIRECTORY` points to a private temporary request directory inside the
worktree. The CLI writes atomic JSON requests and waits for a response file; the
worker forwards them outside the runner sandbox. Task tools therefore require
no network access inside the sandbox. The runner receives no task, worker or
operator credential. The worker retains a task/run/instance/policy-scoped
capability that expires at the deadline and becomes inactive after completion,
cancellation, fencing or pause. Attempts store its digest; cached claim responses
contain the original capability for lost-response retries. Protect runtime
databases. The bridge directory is removed when a run stops; a crash may leave
it in the retained worktree for inspection.

Mutations require unique `request_id` values. Identical retries are idempotent;
changed content with a reused ID is rejected. Up to 64 mutations are allowed per run. Memory writes are immediate
checkpoints; timers, waiting requests and messages commit after success.

| Action | Fields |
| --- | --- |
| `memory.read` | Returns committed memory; optional `scope` (`task`/`agent`) |
| `memory.write` | `key`, `body`, expected `version` (0 for new); optional `scope`; later writes use the updated version |
| `timer.create` | `due`, optional `every_seconds`, `payload` |
| `send` | `body`; routine checks can omit a message |
| `wait` | `kind` (`question`/`approval`), complete `details`, optional `expires_seconds` (60 seconds to 30 days) |
| `complete` | Completes the task and cancels remaining timers/events |

Finish the run after staging `wait` or `complete`; only one terminal intent is
allowed. Waiting releases the process/capacity and an operator answer starts a
later run. Old-policy, expired or canceled requests cannot authorize new work.
Task approval records a decision about the displayed future intent; it never
bypasses the runner's tool permissions. Existing experimental runner callbacks
still require a live process. Neither adapter claims exact pending-tool-call
checkpoint/resume after process loss.

## Permissions, outcomes and budgets

Agent policy restricts Xenia coordination tools and execution budgets. Node-local
permissions remain the hard ceiling; runner/OS settings enforce command, file
and network access. Workers independently enforce run deadlines, subject to
bounded controller-request timeouts. Provider currency/token caps are not
advertised as enforced.

The operator outbox is separate from worker report delivery. Messages are unique
per run/request; replayed completion does not create another outcome. The PWA
pages available messages and records **Mark read**. Requests/failures appear
immediately. Ordinary messages respect optional UTC quiet hours and digest
intervals. Digest intervals batch availability while preserving individual
messages. There is no email/chat/mobile-push dispatcher; task replies enter the
inbox. Runs may end quietly.

## Optional provider credential broker

For native/headless API-key execution, set `XENIA_PROVIDER_BROKER=1` on the worker
and privately supply its existing `OPENAI_API_KEY` and/or `ANTHROPIC_API_KEY`.
Each run starts an ephemeral loopback proxy. The child receives a dummy scoped
key and local base URLs; the worker injects real credentials only at fixed HTTPS
destinations: Anthropic `/v1/messages`, OpenAI `/v1/responses` and
`/v1/chat/completions`.

Redirects, arbitrary paths/destinations and chunked requests are rejected. Only
required content-type/version/beta headers are forwarded. Requests are bounded
at 2 MB, streamed responses at 16 MB, with four connections per run. The broker
stops accepting requests when the run ends and logs no keys or provider bodies.
Broker mode rejects Container execution before setup can forward provider keys.

This opt-in API transport does not replace CLI OAuth/subscription profiles.
Installed CLI/custom-provider configuration must be verified to use the local
base URLs before relying on brokering. Native agents share the worker OS account
and can access account files: environment scrubbing and this proxy are not an OS
sandbox. Container task tools, exact callback checkpointing and hard provider
cost caps are explicitly unsupported.

## Operations and checks

Back up the controller and worker SQLite databases using the existing private,
SQLite-aware workflow. They contain memory, prompts, output and claim responses.
Per-request/run/page bounds do not provide a total-history retention policy or
disk quota; monitor disk growth. Preserve deduplication records when archiving.

```sh
cargo fmt --check
cargo test --locked
cargo build --locked
python3 tests/always_on.py
node --check web/agents.js
npm run test:browser
XENIA_TEST_BROWSER=webkit npm run test:browser
```

The lifecycle fixture uses temporary repositories and synthetic runners without
model usage. It covers timer wake, memory, session continuation, restart during
waiting, released capacity, source scope/replay/revocation, cancellation,
outcome deduplication and deadlines. Rust tests cover uncertainty, budgets,
effect rollback and broker framing/credential isolation. Browser tests cover
agent/policy/task/timer/memory/attention/source/sign-out journeys at 320 and
1440 pixels. Native Windows, installed-provider broker compatibility and real
mobile behavior require separate device/provider evidence.
