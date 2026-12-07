---
id: monti-workers
noun: Monti workers
status: ruled
owner: split
cells:
  web: List Monti workers on the Agents screen with a status chip, the last poll note and any pause reason; add and edit them in inline forms. The Monti token is entered as a password and shown only as its last four characters.
  macos: 'n/a: the desktop worker apps do not show controller agents'
  windows: 'n/a: the desktop worker apps do not show controller agents'
assertions:
  - {kind: gate-check, ref: ui-contract#palette, platform: web}
---

Monti workers live in the Monti workers section of @screen:workspace.agents, below standing agents. They are a separate kind of agent: each is bound to one machine and one runner, and Monti chooses its work. Status uses the shared status chip (idle, working, paused, offline). A paused worker shows its pause reason as an error line, because a worker pauses itself after repeated failures or a refused token and the operator needs to know why before resuming. The desktop worker apps do not show controller agents.

Behavior is exercised by `tests/monti_workers_ui.cjs` at 320 and 1440 px. That file is not yet a resolvable Gantry ui-test declaration; switch the assertion once the browser-test wrapper from xenia#20 lands.
