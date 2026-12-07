---
id: worker-enrollment
noun: Worker enrollment
status: ruled
owner: system
cells:
  web: "Nodes lists pending enrollment requests with the code to compare against the worker's own screen; the operator approves or rejects each. Enrolled workers show runners, occupancy, local policy, Set capacity (bounded by the node's local maximum) and Revoke."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - kind: ui-test
    ref: "approves and rejects worker enrollment requests on a phone"
    platform: web
  - kind: ui-test
    ref: "approves and rejects worker enrollment requests on a desktop"
    platform: web
refs:
  - '@screen:workspace.nodes#nodes'
  - '@screen:workspace.nodes#permissions'
  - '@screen:access.worker'
  - '@ruling:worker-settings'
  - '@component:enrollment-card'
---
The worker asks for access from its own settings (@ruling:worker-settings); the
controller only approves, so a worker is never enrolled without someone comparing the
code on both screens. Capacity can only be lowered below what the worker allows
locally; the Monti phone app's slot stepper relies on the same refusal.
