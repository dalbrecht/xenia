---
id: worker-nodes
noun: Worker nodes
status: ruled
owner: system
cells:
  web: "Nodes lists waiting requests (without their codes) and enrolled workers with runners, occupancy and local policy. A waiting request can be rejected; connecting one follows @ruling:worker-pairing-code. Set capacity is offered only after a worker first connects and is bounded by its local maximum; Revoke ends its access."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - kind: ui-test
    ref: "connects a worker by its typed code and rejects a waiting request on a phone"
    platform: web
  - kind: ui-test
    ref: "connects a worker by its typed code and rejects a waiting request on a desktop"
    platform: web
refs:
  - '@screen:workspace.nodes#nodes'
  - '@screen:workspace.nodes#permissions'
  - '@screen:access.worker'
  - '@ruling:worker-settings'
  - '@component:enrollment-card'
---
The worker asks for access from its own settings (@ruling:worker-settings) or
`xenia pair`, and the operator connects it by typing the code it shows
(@ruling:worker-pairing-code). This ruling holds the rest of the Nodes list.
Capacity can only be lowered below what the worker allows locally; the Monti phone
app's slot stepper relies on the same refusal.
