---
id: remote-terminal
noun: Remote terminal
status: proposed
owner: split
cells:
  web: "The node page's Terminal tab shows a dark terminal with a session bar (shell, user, directory, duration, idle limit, New tab, End session), an Access card saying why the session is allowed and the current sign-in limit, and a Session log of who, when, how long and how each ended. Not allowed on the machine and sign-in needed are states with the next step, never a dead button."
  macos: "Allow remote terminal is a setting in the worker app, off by default. While a session is open the menu bar icon gets an orange ring and the panel shows a banner with End."
  windows: "Same as macOS, with the ring on the tray icon."
assertions: []
refs:
  - '@screen:workspace.node-terminal'
  - '@screen:worker.panel#terminal-banner'
  - '@screen:worker.settings#remote-terminal'
---

Proposed in the desktop presence plan (2026-12-08). The browser and the worker both connect out to the controller, which relays the session; nothing listens on the worker. Sessions need a sign-in no older than the terminal sign-in limit, a controller setting from 1 hour to 90 days or no limit (default 30 days) because Don is often away from computers for weeks; run as the worker's OS user, end after 30 minutes idle, and at most two run per node. What is typed is not recorded.
