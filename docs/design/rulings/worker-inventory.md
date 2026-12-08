---
id: worker-inventory
noun: Worker inventory
status: ruled
owner: split
cells:
  web: "Each Nodes row opens the node page. Its Inventory tab shows the worker's last report: a Machine card (CPU, memory, free disk, OS, host and user), Agent CLIs with versions, IDEs and apps, a Toolchains table (version and location) and Checked-out repositories with branch, uncommitted files in the warning color, ahead or behind, and Linked or Add as project (which opens Add project prefilled), or for a checkout straight under the projects root, where to move it so Xenia can run it; changes that could not be read say unknown, never clean. Rescan asks the worker to report again and stays disabled until it does; the report age is always shown, and a worker that never reported says to update it."
  macos: "n/a: the panel's machine summary ships with the menu bar app, under @ruling:worker-panel"
  windows: "n/a: the panel's machine summary ships with the tray app, under @ruling:worker-panel"
assertions:
  - {kind: ui-test, ref: "opens a node and reads its machine inventory on a phone", platform: web}
  - {kind: ui-test, ref: "opens a node and reads its machine inventory on a desktop", platform: web}
refs: ['@screen:workspace.node-inventory', '@screen:worker.panel#machine']
amendments:
  - date: "2026-12-08"
    by: Don
    summary: 'Built for web: Toolchains show version and location (no per-project needs yet), Agent CLIs show versions (sign-in state later), and the panel''s machine summary moves to the worker-panel ruling (Don approved the phased plan 2026-12-08).'
    change: answer
    replaces: none
    assertions:
      - {kind: ui-test, ref: opens a node and reads its machine inventory on a phone, platform: web}
  - date: "2026-12-08"
    by: design
    summary: Fidelity baseline for workspace.node-inventory, set when the fidelity gate was adopted (measured 0.474). Most of the drift is demo data that differs from the comp's machine, tools and checkouts, and the page header and breadcrumb differ from the board's. Lower this score as the screen moves to its comp; the gate fails if it drifts further.
    change: none
    replaces: none
    accepts: {screen: workspace.node-inventory, score: 0.51}
---

Proposed in the desktop presence plan (2026-12-08); comps in docs/design/comps/worker-presence. Only names, versions, paths under the projects root and remote URLs leave the machine, never file contents or environment values, and the page says so next to Rescan. IDEs and tools are found from known install paths, not by scanning the disk.
