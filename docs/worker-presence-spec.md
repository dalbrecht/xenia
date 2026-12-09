# Worker desktop presence (proposed)

Status: approved by Don 2026-12-08. Phase 1 (inventory) is built: `src/machine_inventory.rs`,
the node page in `web/nodes.js`, `tests/node_inventory_api.py` and `tests/node_inventory_ui.cjs`.
Plan: [desktop presence plan](https://claude.ai/artifact/9KrUtwwRTWYtCJcupekYta).
Comps: [docs/design/comps/worker-presence](design/comps/worker-presence/README.md).

## Goal

Each worker keeps an inventory of its machine, has a visible desktop presence,
and its queues can be managed from the machine and from the controller. The
controller can open a terminal on any worker.

## Design

- **Inventory (built).** The worker scans at start, every 15 minutes and on request,
  and sends the result in the heartbeat when it changes: machine, agent CLIs,
  IDEs and apps (from known install paths), toolchains, and git checkouts under
  the projects root. Names, versions, paths under the projects root and remote
  URLs only; credentials in remote URLs are stripped. The heartbeat carries the
  report until the controller echoes its hash (`inventory_hash`); `POST
  /api/nodes/rescan` sets `inventory_rescan` in heartbeat replies and the worker
  answers with a fresh report. `POST /api/nodes/inventory` reads the latest.
- **Control channel (built).** The headless worker serves a local socket
  (`~/.xenia-worker/control.sock`, 0600) or, on Windows, a loopback port plus a
  random secret in `control.json` in the user's profile (a named pipe needs
  Win32 APIs the build does not use yet):
  status, pause, resume, rescan and policy reload; drain and terminal permission
  come with the panel and terminal phases. `xenia worker
  status|pause|resume|rescan|allow|block` uses it. Local policy lives in
  `worker.json` (`policy`); environment variables still override. A pause is kept
  in a `paused` file, sent in the heartbeat and shown on the node page, and the
  node's Monti workers wait while it lasts.
- **Panel apps (macOS built; Windows tray built).** Windows: a NotifyIcon with a borderless flyout (`TrayPanel.xaml`) over the control channel's loopback port and secret (`ControlClient.cs`), the same controls as macOS minus service install, which comes with the Windows service and updater. Closing the settings window hides it; Quit is in the tray. The menu bar extra is a window-style panel over the
  control channel (`ControlClient.swift`): node, state icon (not running, unreachable,
  paused, idle, working), Allowed here, Pause or Resume, Rescan, Open controller,
  Settings and Quit. It works for the app's own engine and for a background service.
  Each project has an Off / On / Auto control. **Install background worker** hands the
  app's pairing to the service (`xenia worker adopt --controller URL --node-id ID
  [--name NAME] [--database APP_DB]`, credential on stdin; it copies the app's database, and with it any undelivered reports, unless the service already has one: writes `credential` and `worker.json` with the app's
  permissions as `policy`, refuses a home paired as another node) and runs the bundled
  `xenia-host.py install worker`; once installed the panel shows the version and
  **Check for updates** (`xenia-host.py update`). The terminal ring comes with the terminal.
  Originally: `apps/macos-worker` becomes a menu bar companion and
  `apps/windows-worker` a tray companion over the control channel. They install
  and update the service and never host the engine, so quitting them stops no
  run.
- **Queues (controller side and machine CLI built).** Allowed here (machine only, the ceiling) and one queue control
  per project with three values, set from either side: Off, On (takes work sent
  to it) and Auto (its Monti worker also picks up ready tickets, the existing
  opt-in). The controller can set every queue on every machine, one cell, one
  project across machines, or all at once. The controller never grants past the machine, as in `src/policy.rs`.
  `POST /api/nodes/queues` reads the grid (projects, nodes and one cell per pair with
  `mode`, `state` ready/blocked/not_checked_out and the last change); `POST
  /api/nodes/queue {node_id?, project_id?, mode}` sets one cell, a project on every
  machine (`node_id` null), a machine (`project_id` null) or everything, skipping
  cells the machine blocks or has not checked out. A node with no setting follows the
  project-wide Automatic pickup switch; Off stops new shared work but not follow-ups
  sent to the node. On the machine, every heartbeat reply carries its `queues`
  (project, mode, state); `xenia worker status` lists them and `xenia worker queue
  PROJECT off|on|auto` (or the panel, over the control channel's `queue` command)
  sends a change with the next heartbeat as `queue_changes`, each carrying the cell's
  `updated` time it was based on; the controller drops a change whose cell has changed
  since, so a retried heartbeat never overwrites a newer edit. The controller applies
  it within the same ceiling, records it as changed "On the machine", and the last
  change from either side wins.
- **Terminal.** Browser and worker both connect out to the controller, which relays a
  PTY session over long-polled HTTPS requests (no WebSocket stack needed; see
  [remote terminal](remote-terminal.md)). Off until allowed on the machine; Tailscale only; a
  sign-in no older than the terminal sign-in limit (a controller setting, 1 hour
  to 90 days or no limit, default 30 days, for long trips away); worker OS user; 30-minute idle limit; two per
  node; visible ring and banner on the machine; metadata-only audit log.

## UIJig records

Proposed screens `worker.panel`, `workspace.node-inventory`,
`workspace.node-queues`, `workspace.node-terminal`, proposed regions on
`workspace.nodes` and `worker.settings`, flows `manage-worker-queues` and
`open-worker-terminal`, and rulings `worker-panel`, `worker-inventory`,
`node-queues` and `remote-terminal`. Airframe has no proposed state, so
component tokens are added by the PR that builds each surface.

## Phases

1. UIJig records and comps (this change).
2. Inventory: scanner, heartbeat, storage, Inventory tab.
3. Control channel, CLI, per-node Takes work, Queues tab.
4. macOS menu bar app and service install.
5. Windows tray app, installer and self-update.
6. Remote terminal, then a security review before it is enabled anywhere (done 2026-12-09;
   see [remote terminal](remote-terminal.md#security-review-2026-12-09)).
