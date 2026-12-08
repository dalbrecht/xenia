---
id: node-queues
noun: Node queues
status: proposed
owner: split
cells:
  web: "The node page's Queues tab explains Allowed here (read-only, set on the machine) and the queue setting above a table. Each project has one queue control with three values, Off, On and Auto, plus today's automatic runs, agents and the last change with who and where. A project blocked on the machine says to allow it there. Runs at a time is a stepper within the machine maximum. Every node at a glance lists projects by nodes."
  macos: "The panel's Queues list has one segmented control per project (Off, On, Auto) under a one-line legend, a Check out link for a project that is not checked out, and a note when the controller made the last change."
  windows: "Same as macOS, in the tray flyout."
assertions: []
refs:
  - '@screen:workspace.node-queues'
  - '@screen:worker.panel#queues'
  - '@screen:worker.settings#allowed-projects'
  - '@ruling:monti-workers'
  - '@ruling:worker-settings'
---

Proposed in the desktop presence plan (2026-12-08). The machine sets the ceiling and the controller can never grant past it, keeping the rule in src/policy.rs. Don found two switches per row strange (2026-12-08), so Takes work and Automatic pickup are one three-value control: Off takes no work, On takes work sent to it, Auto also lets the node's Monti worker pick up ready tickets (the same setting as @ruling:monti-workers, shown per node). Both sides show who changed a switch last so they never silently disagree.
