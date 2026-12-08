---
id: node-queues
noun: Node queues
status: ruled
owner: split
cells:
  web: "The node page's Queues tab explains Allowed on this machine (the ceiling, set on the machine) and the Off/On/Auto queue in two cards above Queues on this node: each project with Allowed here, one queue select, automatic runs today and the last change (who and how long ago, or the project default). A project the machine blocks says to allow it there and one it has not checked out says to assign and prepare it, with no control. Runs at a time is a stepper within the machine maximum. Every queue on every machine is a projects-by-machines grid with the same select in each cell, an Apply per project for every machine, and Set every queue to with Apply to all; skipped cells are counted in the status line. Off stops new shared work only; a project-wide Automatic pickup change resets per-machine On and Auto but keeps Off."
  macos: "n/a: the panel's Queues control ships with the menu bar app, under @ruling:worker-panel"
  windows: "n/a: the flyout's Queues control ships with the tray app, under @ruling:worker-panel"
assertions:
  - kind: ui-test
    ref: "sets one queue, a project on every machine and every queue at once on a phone"
    platform: web
  - kind: ui-test
    ref: "sets one queue, a project on every machine and every queue at once on a desktop"
    platform: web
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
  - date: "2026-12-08"
    by: Don
    summary: 'Built for web: the Queues tab and the every-machine grid. Off stops new shared work only, so follow-ups still reach their worktree; changing project-wide Automatic pickup resets per-machine On and Auto but keeps Off. The panel''s control moves to the worker-panel ruling (Don approved the phased plan 2026-12-08).'
    change: answer
    replaces: none
    assertions:
      - kind: ui-test
        ref: sets one queue, a project on every machine and every queue at once on a phone
        platform: web
  - date: "2026-12-08"
    by: design
    summary: Fidelity baseline for workspace.node-queues, set when the fidelity gate was adopted (measured 0.535). Most of the drift is demo data that differs from the comp's machine, tools and checkouts, and the page header and breadcrumb differ from the board's. Lower this score as the screen moves to its comp; the gate fails if it drifts further.
    change: none
    replaces: none
    accepts: {screen: workspace.node-queues, score: 0.57}
---

Proposed in the desktop presence plan (2026-12-08). The machine sets the ceiling and the controller can never grant past it, keeping the rule in src/policy.rs. Don found two switches per row strange (2026-12-08), so Takes work and Automatic pickup are one three-value control: Off takes no work, On takes work sent to it, Auto also lets the node's Monti worker pick up ready tickets (the same setting as @ruling:monti-workers, shown per node). Don asked (2026-12-08) that the controller can set every queue on every machine, so the grid and its bulk controls exist; he may later want only Auto, so the three values stay one control that can lose options. Both sides show who changed a queue last so they never silently disagree.
