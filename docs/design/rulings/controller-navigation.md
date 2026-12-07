---
id: controller-navigation
noun: Controller navigation
status: ruled
owner: system
cells:
  web: "Six destinations (Conversations, Work queue, Nodes, Projects, Agents, Attention): a sidebar on wide windows and a bar docked at the bottom at 700 pixels and narrower. The toolbar stays one row of icon buttons, each with an accessible name and a target of at least 44 pixels on phones and 40 on desktops."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - kind: ui-test
    ref: "keeps the toolbar on one row of named icon controls and docks phone navigation at the bottom"
    platform: web
refs:
  - '@screen:workspace.conversations#navigation'
  - '@screen:workspace.conversations#toolbar'
  - '@component:app-toolbar'
---
Every destination is one tap from the bottom bar on a phone. The toolbar holds the
view's actions (New work, Connect worker, Add project), Pair phone and Sign out; on a
narrow phone they shrink to icons rather than wrapping, so the content never moves.
