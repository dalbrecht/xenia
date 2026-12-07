---
id: operator-approvals
noun: Operator approvals
status: ruled
owner: system
cells:
  web: "A request for approval or an agent question appears in the conversation as a card whose command and details are shown as text, never HTML, with bidirectional control characters made visible. An incomplete request cannot be approved, and the decision is recorded by the server before the card changes."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - kind: ui-test
    ref: "shows operator approvals as text and records decisions at 390 pixels"
    platform: web
  - kind: ui-test
    ref: "shows operator approvals as text and records decisions at 320 pixels"
    platform: web
refs: ['@screen:workspace.conversations#detail', '@component:approval-card']
---
Approvals are the one place an agent's text drives an operator's decision, so the
card shows exactly what will run.
