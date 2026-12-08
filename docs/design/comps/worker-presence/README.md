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
Each record above is `proposed`; the PR that builds a screen flips it to shipped,
attaches a build-vs-comp capture, and records any deliberate difference with
`gantry amend`. When a board changes on the canvas, copy it here in the PR that
builds it. See [the spec](../../../worker-presence-spec.md).
