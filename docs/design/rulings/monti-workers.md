---
id: monti-workers
noun: Monti workers
status: ruled
owner: split
cells:
  web: List Monti workers on the Agents screen with a status chip, runs today against the daily limit, the last poll note and any pause reason; add and edit them in inline forms. Above the list, Automatic pickup has one checkbox per project; nothing is picked up until a project is turned on. The Monti token is entered as a password and shown only as its last four characters.
  macos: 'n/a: the desktop worker apps do not show controller agents'
  windows: 'n/a: the desktop worker apps do not show controller agents'
assertions:
  - {kind: ui-test, ref: "adds, pauses, edits and deletes Monti workers on a phone", platform: web}
  - kind: ui-test
    ref: "adds, pauses, edits and deletes Monti workers on a desktop"
    platform: web
amendments:
  - date: "2026-12-08"
    by: Don
    summary: Automatic pickup is opt-in per project (a checkbox per project above the worker list), only person-approved plans are picked up, and each worker shows runs today against its daily limit (Don 2026-12-08).
    change: answer
    replaces: none
    assertions:
      - kind: ui-test
        ref: adds, pauses, edits and deletes Monti workers on a phone
        platform: web
---

Monti workers live in the Monti workers section of @screen:workspace.agents, below standing agents. They are a separate kind of agent: each is bound to one machine and one runner, and Monti chooses its work. Status uses the shared status chip (idle, working, paused, offline). A paused worker shows its pause reason as an error line, because a worker pauses itself after repeated failures or a refused token and the operator needs to know why before resuming. The desktop worker apps do not show controller agents.

Automatic pickup is opt-in per project and starts off, because a worker that runs unattended should only touch repositories the operator chose. The checkbox sits in the Monti workers section rather than on the Projects screen, so everything that decides what runs on its own is in one place. Its help line also says that only plans a person approved are picked up, since that rule is enforced but otherwise invisible. Runs today is shown on each worker so the operator sees the daily limit before it stops the worker.
