---
id: node-queues
noun: Node queues
status: proposed
owner: split
cells:
  web: "The node page's Queues tab explains three layers above a table: Allowed here (read-only, set on the machine), Takes work and Automatic pickup (switches), with agents and the last change with who and where. Automatic pickup is disabled until Takes work is on. A project blocked on the machine says to allow it there. Runs at a time is a stepper within the machine maximum. Every node at a glance lists projects by nodes."
  macos: "The panel's Queues list has the same two switches per project, a Check out link for a project that is not checked out, and a note when the controller made the last change."
  windows: "Same as macOS, in the tray flyout."
assertions: []
refs:
  - '@screen:workspace.node-queues'
  - '@screen:worker.panel#queues'
  - '@screen:worker.settings#allowed-projects'
  - '@ruling:monti-workers'
  - '@ruling:worker-settings'
---

Proposed in the desktop presence plan (2026-12-08). The machine sets the ceiling and the controller can never grant past it, keeping the rule in src/policy.rs. Automatic pickup is the same setting as @ruling:monti-workers, shown per node rather than a second setting. Both sides show who changed a switch last so they never silently disagree.
