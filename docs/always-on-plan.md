# Always-on agent implementation

Reference: [Building always-on agents](https://claude.com/resources/articles/building-always-on-agents).

Delivery is split into stacked branches: `codex/always-on-runtime` (engine and recovery), `codex/always-on-interface` (PWA controls), and `codex/always-on-agents` (documentation and acceptance evidence). Existing jobs remain the worker execution unit. Agents, tasks and sessions are durable controller identities around jobs; legacy jobs remain unchanged. SQLite transactions publish inbox consumption and successful run effects. Uncertain execution never triggers automatic retry. Native runner callbacks remain live; task-level waiting ends a run and releases capacity. Recurring schedules use UTC elapsed intervals with coalesced missed occurrences. Node-local policy remains authoritative.

## [AON-01: Model persistent agents, tasks, sessions and execution attempts](https://github.com/dalbrecht/xenia/issues/1)

Introduce explicit durable identities around existing jobs. Preserve legacy conversations, worker affinity and exclusive worktree use. Provide bounded operator APIs and migration coverage.

- [x] Existing databases upgrade without losing jobs or history.
- [x] Agents carry standing instructions, runner, project and restrictive policy.
- [x] Tasks and sessions outlive runs; attempts retain node/instance ownership.
- [x] Legacy submission and follow-up remain compatible.

## [AON-02: Implement durable event inbox and transactional dispatch](https://github.com/dalbrecht/xenia/issues/2)

Route operator messages, external events, timer firings and resumed task input through a durable inbox. Dependencies: AON-01.

- [x] Authenticate ingestion and scope credentials to an agent/source.
- [x] Deduplicate source event IDs and reject conflicting replays.
- [x] Batch bounded pending events per task/session; permit unrelated work in parallel.
- [x] Transactional dispatch links events to one job; completed/failed/uncertain events remain inspectable.
- [x] Recovery never blindly replays uncertain side effects.

## [AON-03: Add durable follow-ups and recurring timers](https://github.com/dalbrecht/xenia/issues/3)

Implement durable one-shot and recurring timers that emit inbox events. Dependencies: AON-02.

- [x] Timer advancement and occurrence insertion are atomic.
- [x] Expose cancel/pause, recurrence, timezone and missed occurrence behavior.
- [x] Prevent overlap and unbounded catch-up bursts.
- [x] Timer processing resumes after controller restart without browser activity.

## [AON-04: Persist portable instructions, notes and task progress](https://github.com/dalbrecht/xenia/issues/4)

Implement bounded versioned controller memory with a scoped runner interface. Dependencies: AON-01, AON-02.

- [x] Load standing instructions and memory index every run.
- [x] Read/write task progress and notes with version checks and provenance.
- [x] Keep memory separate from provider transcripts and worktrees.
- [x] Explicit fresh-session recovery uses saved progress without claiming exact transcript restoration.
- [x] Untrusted event payloads cannot grant policy authority.

## [AON-05: Implement durable waiting, answers and adapter capabilities](https://github.com/dalbrecht/xenia/issues/5)

Add task-level suspended input/approval records and inbox-based answers. Dependencies: AON-02, AON-04.

- [x] Task questions can end a run and release capacity; answers start a later run.
- [x] Persist action details, expiry, version and cancellation state.
- [x] Advertise exact tool-call suspension honestly: existing CLI callbacks stay live unless supported.
- [x] Reject stale or changed approvals and preserve single-use decisions.
- [x] Test waiting across controller/worker restart and cancellation.

## [AON-06: Enforce autonomy policy, runtime budgets and pause controls](https://github.com/dalbrecht/xenia/issues/6)

Restrict standing agents independently of node policy. Dependencies: AON-01, AON-02.

- [x] Node policy remains the hard permission ceiling.
- [x] Enforce run deadlines, minimum wake interval, daily run and concurrency bounds.
- [x] Expose paused, blocked and budget exhausted states.
- [x] Do not advertise provider cost enforcement without adapter evidence.
- [x] Retain unknown execution as a barrier to automatic retry.

## [AON-07: Isolate agent control credentials and broker provider secrets](https://github.com/dalbrecht/xenia/issues/7)

Add scoped run capabilities and opt-in provider credential proxy outside runner environments. Dependencies: AON-04, AON-06.

- [x] Never expose controller or worker credentials to runners.
- [x] Scope run tools to current task, run and worker instance; revoke at run end.
- [x] Proxy injects provider credentials only for fixed approved destinations without redirect following.
- [x] Broker mode removes provider secrets from agent environment.
- [x] Document native local-account trust and compatibility requirements.

## [AON-08: Implement outcome outbox and operator attention queue](https://github.com/dalbrecht/xenia/issues/8)

Add durable user-directed messages separate from worker report delivery. Dependencies: AON-02, AON-05.

- [x] Persist message intent with completion/deferral state.
- [x] Allow quiet runs, deduplication, acknowledgement and paged retrieval.
- [x] Support pacing, quiet hours and digest semantics without losing urgent requests.
- [x] Operator replies route into the inbox.
- [x] Initial delivery is the authenticated PWA; external channels remain explicitly configured.

## [AON-09: Build PWA agent, schedule, memory and attention controls](https://github.com/dalbrecht/xenia/issues/9)

Extend existing lightweight responsive UI. Dependencies: AON-01 through AON-08.

- [x] Create/pause agents, start tasks, inspect runs and pending events.
- [x] Create/cancel timers, inspect progress memory and respond to durable questions.
- [x] Show blockers, budgets, session affinity and live-callback limitations.
- [x] Keep 320px layouts, escaping, keyboard access and disconnected semantics.
- [x] Retain existing projects, nodes, conversation and cleanup flows.

## [AON-10: Verify restart recovery and document always-on operations](https://github.com/dalbrecht/xenia/issues/10)

Integrate fault tests, migration checks, browser journeys and operator documentation. Dependencies: AON-01 through AON-09.

- [x] Synthetic CI watcher completes event → run → progress → timer → wake → outcome cycle.
- [x] Cover duplicate ingress, concurrent dispatch, restart, unavailable worker, cancellation and stale answers.
- [x] Verify budgets, capability scoping, secret isolation and notification deduplication.
- [x] Run existing Rust, API, runner and browser regressions.
- [x] Document deployment availability, retention and unsupported provider/platform behavior.


## Implementation and validation evidence

The three branches form an ordered review stack: runtime → interface → documentation. Tickets remain open pending review and merge. No deployment was performed.

- **AON-01**: Implemented in src/always_on.rs and the controller/worker claim/report hooks. Durable agent/task/session/run/attempt identities retain the legacy job engine; old workers cannot claim always-on runs. Migration, legacy history and restart regressions pass.
- **AON-02**: Implemented scoped source credentials, bounded inbox batches, source-ID/content deduplication, transactional job dispatch and visible terminal/uncertain states. Synthetic source-scope/replay/revocation and restart tests pass. Unknown side effects require explicit recovery.
- **AON-03**: Implemented durable one-shot/repeating timers and a browser-independent controller scheduler. Recurrence uses documented UTC elapsed seconds, with missed occurrences coalesced and overlapping wakes suppressed. Timer lifecycle/restart tests pass.
- **AON-04**: Implemented versioned task checkpoints and shared agent notes, bounded memory/index loading, instructions, recent messages and explicit fresh-session recovery. Checkpoints persist immediately with author-run outcome; failed-run and cross-agent isolation tests pass.
- **AON-05**: Implemented task-level questions/approval intents that end a run and release capacity, durable answers through the inbox, expiry/cancellation/policy invalidation, and capability reporting. Exact runner callback suspension remains explicitly unsupported; existing callbacks retain live processes.
- **AON-06**: Implemented daily dispatch budgets, minimum wake interval, concurrency limits, worker-enforced deadlines, pause/cancel and blocked recovery. Node-local and runner/OS permissions remain authoritative. Currency/token caps are explicitly not advertised as enforced.
- **AON-07**: Implemented file-mediated task tools with no controller/worker/run credentials in runner environments. Worker-held capabilities are run/task/instance/policy scoped. Added an opt-in fixed-destination provider API credential proxy with strict routes, no redirect following and request bounds. Unit and synthetic credential-isolation checks pass; installed-provider/OAuth compatibility is documented as unverified.
- **AON-08**: Implemented a separate operator outbox with atomic successful-run publication, quiet runs, idempotent message identity, acknowledgement, paging, quiet hours and digest availability. Requests/failures bypass pacing. PWA replies enter the inbox; external delivery/push is not silently enabled.
- **AON-09**: Implemented Agents and Attention views, standing instructions/policy, tasks, progress/shared memory, timers, source credentials, questions and execution links. Agent journeys pass at 320px and 1440px in Chromium and WebKit; refresh races, escaping and sign-out are covered.
- **AON-10**: Implemented synthetic lifecycle/fault tests, Rust coverage, existing regression verification and browser CI integration. Operator guide documents availability, retention, recovery, API/tool contracts and unsupported provider/platform behavior. Final verification evidence is recorded in docs/always-on-plan.md.

Validation on macOS ARM64:

- Rust: 52 passed after the CI/review follow-up fixes, one opt-in installed-CLI check ignored.
- Seven runner-event presentation tests passed.
- Optimized release engine built with the repository's path-remapping checks.
- Synthetic always-on lifecycle passed against the release engine, including timer wake, session reuse, durable waiting, outcome deduplication and independent deadlines.
- Existing API/history/provisioning/enrollment/pairing/transport/supervision/source-archive regressions passed.
- Existing Codex and Claude control/approval integration tests passed.
- Chromium and WebKit: all 18 browser cases per engine passed, including agent journeys at 320 and 1440 pixels. Browser plugin unavailable; repository Playwright used.
- Clippy completes with existing warnings in main.rs/policy.rs; no new-module warnings.

The operator contract and known limits are in [always-on-agents.md](always-on-agents.md). Synthetic fixtures do not establish native Windows runtime or installed-provider broker compatibility. Recurrence is UTC elapsed time; exact runner callback suspension, hard provider cost caps, external push delivery and total-history retention are not claimed.

## Pre-merge CI and review follow-up

The original three PR heads passed Linux/macOS/Windows engine checks and
Chromium/WebKit browser checks. Automated review identified five additional
edge cases, each now covered by a regression that fails against the original code:

- Settle interrupted predecessor runs transactionally before resetting a task
  for a fresh session, so a later coordinator tick cannot block the new run.
- Reserve inbox capacity for operator answers and recovery events when ordinary
  source events fill a waiting task's inbox.
- Namespace outbox identities by notification kind so a caller's request ID
  cannot suppress an operator question or another notification.
- Bind message, memory, timer and other mutations to the context displayed by
  their form while a new task/agent selection is still loading.
- Clear task pagination cursors and history when agent pagination changes owner.

The three runtime regressions pass with the full 52-test Rust suite. Browser
selection regressions pass at 320 and 1440 pixels in Chromium and WebKit and are
included in CI as two additional cases per engine. The initial 18-case matrix
remains the baseline above; the extended matrix contains 20 cases per engine.
