# Worker desktop presence (proposed)

Status: proposed 2026-12-08, awaiting Don's sign-off on scope and order.
Plan: [desktop presence plan](https://claude.ai/artifact/9KrUtwwRTWYtCJcupekYta).
Comps: [docs/design/comps/worker-presence](design/comps/worker-presence/README.md).

## Goal

Each worker keeps an inventory of its machine, has a visible desktop presence,
and its queues can be managed from the machine and from the controller. The
controller can open a terminal on any worker.

## Design

- **Inventory.** The worker scans at start, every 15 minutes and on request,
  and sends the result in the heartbeat when it changes: machine, agent CLIs,
  IDEs and apps (from known install paths), toolchains, and git checkouts under
  the projects root. Names, versions, paths under the projects root and remote
  URLs only.
- **Control channel.** The headless worker serves a local socket
  (`~/.xenia-worker/control.sock`, 0600) or a per-user named pipe on Windows:
  status, pause, resume, drain, rescan, local policy and terminal permission.
  `xenia worker status|pause|resume|allow` uses it. Local policy moves into
  `worker.json`; environment variables still override.
- **Panel apps.** `apps/macos-worker` becomes a menu bar companion and
  `apps/windows-worker` a tray companion over the control channel. They install
  and update the service and never host the engine, so quitting them stops no
  run.
- **Queues.** Allowed here (machine only, the ceiling) and one queue control
  per project with three values, set from either side: Off, On (takes work sent
  to it) and Auto (its Monti worker also picks up ready tickets, the existing
  opt-in). The controller never grants past the machine, as in `src/policy.rs`.
- **Terminal.** Browser and worker both open WebSockets to the controller, which
  relays a PTY session. Off until allowed on the machine; Tailscale only; a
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
6. Remote terminal, then a security review before it is enabled anywhere.
