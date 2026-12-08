---
id: worker-nodes
noun: Worker nodes
status: ruled
owner: system
cells:
  web: "Nodes lists waiting requests (with their codes) and enrolled workers with runners, occupancy and local policy. A waiting request can be approved or rejected with one click; approval follows @ruling:worker-pairing-code. Set capacity is offered only after a worker first connects and is bounded by its local maximum; Revoke ends its access."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - kind: ui-test
    ref: "approves a waiting worker with one click and rejects another on a phone"
    platform: web
  - kind: ui-test
    ref: "approves a waiting worker with one click and rejects another on a desktop"
    platform: web
refs:
  - '@screen:workspace.nodes#nodes'
  - '@screen:workspace.nodes#permissions'
  - '@screen:access.worker'
  - '@ruling:worker-settings'
  - '@component:enrollment-card'
amendments:
  - date: "2026-12-08"
    by: Don
    summary: Waiting requests now show their codes and offer one-click Approve (follows worker-pairing-code, Don 2026-12-08).
    change: answer
    replaces: none
---
The worker asks for access from its own settings (@ruling:worker-settings) or
`xenia pair`, and the operator approves it from the waiting list
(@ruling:worker-pairing-code). This ruling holds the rest of the Nodes list.
Capacity can only be lowered below what the worker allows locally; the Monti phone
app's slot stepper relies on the same refusal.
