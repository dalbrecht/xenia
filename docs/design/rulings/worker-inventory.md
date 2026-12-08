---
id: worker-inventory
noun: Worker inventory
status: proposed
owner: split
cells:
  web: "The node page's Inventory tab shows the worker's last report: a Machine card, Agent CLIs (version, signed in, interactive), IDEs and apps, a Toolchains table with the projects that need each tool, and Checked-out repositories with branch, clean or dirty, ahead or behind, and the linked controller project or Add as project. A missing tool a project needs is shown in the warning color. Rescan asks the worker to report again; the report time is always shown."
  macos: "The panel's This machine section summarizes the same report in five lines (Hardware, Agents, IDEs, Tools, Projects) with Rescan and the report age."
  windows: "Same as macOS, in the tray flyout."
assertions: []
refs: ['@screen:workspace.node-inventory', '@screen:worker.panel#machine']
---

Proposed in the desktop presence plan (2026-12-08); comps in docs/design/comps/worker-presence. Only names, versions, paths under the projects root and remote URLs leave the machine, never file contents or environment values, and the page says so next to Rescan. IDEs and tools are found from known install paths, not by scanning the disk.
