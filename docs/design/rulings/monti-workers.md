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
  - {kind: ui-test, ref: "adds, pauses, edits and deletes Monti workers on a phone", platform: web}
  - kind: ui-test
    ref: "adds, pauses, edits and deletes Monti workers on a desktop"
    platform: web
---

Monti workers live in the Monti workers section of @screen:workspace.agents, below standing agents. They are a separate kind of agent: each is bound to one machine and one runner, and Monti chooses its work. Status uses the shared status chip (idle, working, paused, offline). A paused worker shows its pause reason as an error line, because a worker pauses itself after repeated failures or a refused token and the operator needs to know why before resuming. The desktop worker apps do not show controller agents.
