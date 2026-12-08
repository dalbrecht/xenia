---
id: node-queues
noun: Node queues
status: proposed
owner: split
cells:
  web: "The node page's Queues tab explains Allowed here (read-only, set on the machine) and the queue setting above a table. Each project has one queue control with three values, Off, On and Auto, plus today's automatic runs, agents and the last change with who and where. A project blocked on the machine says to allow it there. Runs at a time is a stepper within the machine maximum. Every queue on every machine is a projects-by-machines grid with the same control in each cell, an Apply per project for every machine, and Set every queue to with Apply to all; cells a machine has not checked out or blocks are skipped and say so."
  macos: "The panel's Queues list has one segmented control per project (Off, On, Auto) under a one-line legend, a Check out link for a project that is not checked out, and a note when the controller made the last change."
  windows: "Same as macOS, in the tray flyout."
assertions: []
refs:
  - '@screen:workspace.node-queues'
  - '@screen:worker.panel#queues'
  - '@screen:worker.settings#allowed-projects'
  - '@ruling:monti-workers'
  - '@ruling:worker-settings'
amendments:
  - date: "2026-12-08"
    by: Don
    summary: 'Don asked that the controller can set every queue on every machine: the Queues tab gains a projects-by-machines grid with a per-project Apply and Apply to all. Off/On/Auto stays one control; he may later want only Auto.'
    change: scope
    replaces: none
---

Proposed in the desktop presence plan (2026-12-08). The machine sets the ceiling and the controller can never grant past it, keeping the rule in src/policy.rs. Don found two switches per row strange (2026-12-08), so Takes work and Automatic pickup are one three-value control: Off takes no work, On takes work sent to it, Auto also lets the node's Monti worker pick up ready tickets (the same setting as @ruling:monti-workers, shown per node). Don asked (2026-12-08) that the controller can set every queue on every machine, so the grid and its bulk controls exist; he may later want only Auto, so the three values stay one control that can lose options. Both sides show who changed a queue last so they never silently disagree.
