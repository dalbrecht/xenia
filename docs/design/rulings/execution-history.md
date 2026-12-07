---
id: execution-history
noun: Execution history
status: ruled
owner: system
cells:
  web: "Conversations list executions and their turns in bounded pages, oldest turns on request. A follow-up goes only to the latest turn. Each job shows its outcome and its worktree state as separate badges."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - {kind: ui-test, ref: "pages execution history and sends follow-ups on a phone", platform: web}
  - {kind: ui-test, ref: "pages execution history and sends follow-ups on a desktop", platform: web}
  - kind: ui-test
    ref: "shows job outcome and worktree state independently on a phone"
    platform: web
  - kind: ui-test
    ref: "shows job outcome and worktree state independently on a desktop"
    platform: web
refs:
  - '@screen:workspace.conversations#history'
  - '@screen:workspace.conversations#detail'
  - '@screen:workspace.queue#runs'
  - '@component:work-row'
  - '@component:status-badge'
---
A finished job can still hold its worktree, and a shared turn worktree outlives any
one job, so outcome and worktree are never folded into one status.
