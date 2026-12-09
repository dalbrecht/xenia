---
id: worker-panel
noun: Worker panel
status: proposed
owner: split
cells:
  web: "n/a: the controller runs in the browser; it shows whether a node's desktop app is connected in the node header"
  macos: "A menu bar extra with five icon states (idle, working with a run count, paused, offline, terminal open as an orange ring). Its window-style panel shows the node and controller, Pause or Resume, runs in progress with Open, one Off/On/Auto control per queue, runs at a time, a machine summary, a Background worker section (Install background worker until the service is installed and running a release, disabled while the app's own worker runs; then the installed version and Check for updates; the installer's or updater's answer in plain words below it), and Open controller, Settings and Quit. Quit closes the app only; the background worker keeps running."
  windows: "The same panel as a notification-area flyout opened by left click; right click gives Pause, Open controller, Settings and Quit."
assertions: []
refs: ['@screen:worker.panel', '@screen:worker.settings', '@ruling:worker-settings']
amendments:
  - date: "2026-12-09"
    by: Don
    summary: 'Adds the Background worker section on macOS: Install background worker hands the app''s pairing to the service; once installed, the version and Check for updates'
    change: scope
    replaces: none
---

Proposed in the desktop presence plan (2026-12-08). The app is a companion to the background worker service (launchd on macOS, a Scheduled Task on Windows) and talks to it over a local socket or named pipe; it no longer hosts the engine, so closing it never stops a run. Banners stack under the header: a terminal session first, then a waiting update.
