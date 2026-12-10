# Spec: dedicated worker agents

- **Status:** Proposed
- **Date:** 2026-12-07
- **Related:** #19 (run Monti tickets), #21 (headless pairing), #22 (learned skills, follow-up)

## Problem

Xenia runs a Monti ticket only when someone presses **Run with an agent** in
the Monti phone app. Nothing works the queue on its own. A headless machine
can join Xenia (#21), but it sits idle until a person starts a job for it.

Hermes Agent was considered as the worker. It was rejected (2026-12-07) because
it calls model APIs per token instead of the Claude and ChatGPT subscriptions
the CLI runners use. It also needs Python on every worker and duplicates
Xenia's memory, timers and approvals. Hermes stays a personal assistant and is
not part of this design.

## Goal

A **worker agent** is a standing Xenia worker. It is bound to one machine and
one runner, and it pulls ready agent tickets from Monti. For each ticket it
claims the ticket, runs it, keeps the claim alive and hands the result back for
review. All of this happens without anyone pressing a button.

## Non-goals

- Learning or refining skills, tracked in #22.
- Picking a machine automatically. Each agent is bound to one machine. To get
  more throughput, add more agents.
- Merging, approving or reviewing. The agent stops when a ticket reaches
  `in_review`.
- Changes to Monti. Its existing worker API is used as it is.

## Design

### One Monti worker per agent

Each worker agent maps to its own Monti **worker**, which has its own actor and
token. Monti already makes these decisions for each worker:

- which tickets that worker is offered (`GET /api/v1/ready-work`), based on
  resource tags against its capabilities, exclusive tag-group capacity on its
  node, blockers and ranking
- separation of duties, so an agent never executes a plan it approved
- pause, which keeps the current claim but takes no new work

Because of this, Xenia filters nothing itself. Monti also shows which agent ran
each ticket. Xenia's existing global `XENIA_MONTI_TOKEN` stays in use for
manually started runs.

### Data

`worker_agents` table:

| Column | Meaning |
| --- | --- |
| `id`, `name` | Identity, and the name shown in the UI |
| `node_id`, `runner` | The machine and the runner (`claude` or `codex`) it runs on. Checked against the node's reported runners, like `POST /api/jobs` does |
| `monti_token` | That agent's Monti worker token (write scope). Stored in the controller database. The API never returns it, only `token_hint` (its last 4 characters) |
| `instructions` | Standing text placed before every ticket prompt |
| `max_concurrent` | Live jobs at once. Default 1, at most the node's capacity |
| `poll_seconds` | How often it asks Monti for work. Default 60, minimum 15 |
| `paused`, `pause_reason` | Set by the operator, or automatically after repeated failures |
| `created`, `updated` | Timestamps |

`monti_links` gains a nullable `agent_id` column. Links with `agent_id` set
heartbeat and report with that agent's token. Links where it is null keep
using the global token.

### Loop

A controller thread runs every 5 seconds. It runs whenever `XENIA_MONTI_URL`
is set, and `XENIA_MONTI_TOKEN` is now optional. It considers each agent that is not
paused and whose next poll is due. An agent is skipped when its node is offline
(no heartbeat in the last 15 seconds, the PWA's rule), lacks the runner, or already has
`max_concurrent` live jobs. For each remaining agent, the thread does this:

1. Call `GET /api/v1/ready-work` with the agent's token. This happens outside
   the database lock, as in #19.
2. Take the first ticket whose Monti project matches a Xenia project and that
   is not in cooldown. A match is an exact project name, which is the rule the
   phone app already uses, or the Xenia project's `name/repository`, since
   Monti names imported projects `owner/repo` and a Xenia name can't hold `/`. Tickets that don't match are counted and shown as
   **skipped: no Xenia project** without being claimed.
3. Create the job through the same path as `POST /api/jobs` with
   `monti_ticket_id`, using the agent's token. Claim, run link, heartbeats and
   reporting are unchanged from #19.

The thread creates at most one job per agent per pass. After a job is created,
the agent polls again on the next pass so that it fills up to `max_concurrent`.
When no work is found, it waits `poll_seconds`.

### Guardrails for unattended work (2026-12-08)

Automatic pickup runs work nobody pressed a button for, so three rules hold on top of
Monti's own:

- **Opt-in per project.** `worker_agent_projects` lists the Xenia projects whose tickets
  agents may pick up. A project starts off. With none on, agents do not ask Monti at all
  and say "No project is turned on for automatic pickup".
  `POST /api/worker-agents/projects {"project_id", "auto_pull": bool}` turns one on or off,
  and `GET /api/worker-agents` returns `projects` with their `auto_pull`.
- **Person-approved plans only.** Monti lets an agent approve a low- or medium-risk plan.
  An agent picks up a ticket only when `plan_approved_by` is a `human` actor in
  `GET /api/v1/actors`. Others are counted as "whose plan was not approved by a person".
  If the actor list cannot be read, nothing starts.
- **Daily run limit.** `max_runs_per_day` (default 5, 1 to 100) caps the runs an agent
  starts in any 24 hours. At the limit it does not ask Monti until the oldest run ages
  out. `runs_today` is listed with each agent.

Concurrency stays `max_concurrent` per agent, bounded by the machine's capacity, and the
queue's [compute share](compute-share.md) still decides which project's job a machine runs
next. Review and merge stay with a person: the agent stops at `in_review`, and the draft
PR merges only after Approve.

### Prompt

The prompt has the agent's `instructions`, then the ticket title, its approved
plan when there is one, its description and its Monti link. It ends with a
fixed closing: work on a branch, commit, and leave a summary. When the job
succeeds, #19 moves the ticket to `in_review` with the branch in the note.

### Failure handling

- **Cooldown.** A ticket whose job failed, was canceled or was interrupted is
  released by #19 and becomes ready again. That agent skips it for 24 hours, so
  it doesn't loop on the same ticket. Other agents may still take it. Resuming a paused agent clears its cooldowns, since the operator
  has fixed the cause (such as an expired runner sign-in).
- **Circuit breaker.** After 3 consecutive failed or interrupted jobs, the agent
  pauses itself with `pause_reason`, which the Workers list shows. A success
  resets the count. An operator cancel puts the ticket in cooldown but doesn't
  count toward the 3.
- **Monti refusals.** A refused claim, such as `already_claimed` when another
  agent got there first, is logged and the agent moves on. An unreachable Monti
  counts as no work, not as a failure.
- **Bad token.** Monti answers 401 or 403. The agent pauses with "Monti
  refused this agent's token".
- Unknown execution (`unknown` state) is never retried automatically, which is
  the existing rule.

### API

- `GET /api/worker-agents` returns each agent with its status: `idle`,
  `working` (with live job ids), `paused`, `node offline`, the last poll time,
  the last skip reason and the failure count.
- `POST /api/worker-agents` creates an agent, and
  `POST /api/worker-agents/{id}` updates its name, machine, runner,
  instructions, limits or token.
- `POST /api/worker-agents/{id}/pause`, `/resume` and `/delete`. Delete is
  refused while the agent still holds a Monti claim.

Only GET and POST are used, like the rest of the controller API, because CORS
allows only those methods.

These use the same authentication as the rest of the controller API.

### UI

The PWA **Agents** screen gets a **Workers** section. It lists the agents with
their status, and has create and edit sheets and a pause/resume control. The
Monti phone app can link to it later, which is for the mobile thread. UI work
follows `docs/ui-jig.md` and lands in its own PR with the Airframe, Starboard
and Gantry records.

## Delivery

1. This spec.
2. Controller: the table, migration, API, loop, per-agent tokens on
   `monti_links`, cooldown and circuit breaker. Rust unit tests with the fake
   Monti, and an integration test in `tests/` against a stub Monti.
3. PWA Workers section with UI-Jig records.
4. Guide (`docs/worker-agents.md`) and an end-to-end check against a real local
   Monti.

## Setup (for the guide)

1. In Monti, add a node and a worker for the agent with the capabilities it
   should take (`POST /api/v1/workers`). Then issue that actor a token with
   `--write`.
2. In Xenia, create the worker agent with that machine, runner and token.

## Open questions

- Should Xenia register the Monti worker itself, using a human Monti token?
  This would save the copy-paste in setup step 1. It is deferred because it
  would put a human-scope Monti token on the controller.
- Should an explicit Monti-to-Xenia project mapping replace matching by name?
  It is deferred until two projects are named differently.
