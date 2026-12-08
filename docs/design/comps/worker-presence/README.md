# Worker desktop presence comps

Proposed boards for the worker menu bar and tray panel and the controller's node
pages, from the design canvas of 2026-12-08
([canvas](https://claude.ai/artifact/BmYc491pum4mxvjA2CMtAC)). They are in the
repository so the build can be compared with them; the canvas link alone is not
checked by anything.

| Board | Starboard screen | Ruling |
| --- | --- | --- |
| `Main.dc.html` (macOS menu bar) | `worker.panel` | `worker-panel` |
| `WindowsTray.dc.html` | `worker.panel` | `worker-panel` |
| `NodeInventory.dc.html` | `workspace.node-inventory` | `worker-inventory` |
| `NodeQueues.dc.html` | `workspace.node-queues` | `node-queues` |
| `NodeTerminal.dc.html` | `workspace.node-terminal` | `remote-terminal` |

`rendered/` holds a PNG of each board at 1x, rendered headless from these files.
The `.dc.png` beside each node board is the same board at web-wide size (1440×900),
which `npm run ui:fidelity` compares the built page with; re-render it with
`npm run ui:comps` when a board changes.
Each record above is `proposed`; the PR that builds a screen flips it to shipped,
attaches a build-vs-comp capture, and records any deliberate difference with
`gantry amend`. When a board changes on the canvas, copy it here in the PR that
builds it. See [the spec](../../../worker-presence-spec.md).
