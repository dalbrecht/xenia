---
id: controller-destinations
noun: Controller destinations
status: proposed
owner: system
cells:
  web: "Five destinations: Inbox with a count, Runs, Machines, Projects, Agents. The queue is a tab in Runs. Inbox holds every run approval, question, proposed skill and outcome. New run is offered on every page. Pair a phone and Sign out sit at the foot of the sidebar."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions: []
refs:
  - '@screen:workspace.attention'
  - '@screen:workspace.conversations'
  - '@screen:workspace.queue'
  - '@ruling:controller-navigation'
  - '@ruling:new-work'
---
Don approved this direction on 2026-12-19, from the design pass of that day. Boards: `docs/design/comps/next/` ([canvas](https://claude.ai/artifact/PTWLZAVbaFjEq4Pf8fThKr)). Nothing is built yet, so it stays proposed until a screen ships with it and a capture shows it. When built, it amends @ruling:controller-navigation, which rules six destinations.
