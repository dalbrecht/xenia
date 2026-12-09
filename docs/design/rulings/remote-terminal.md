---
id: remote-terminal
noun: Remote terminal
status: proposed
owner: split
cells:
  web: "The node page's Terminal tab shows a session bar (open, how long, ends after 30 min idle, Open terminal or End session, and other sessions on the machine with End), the dark terminal screen, an Access section that either says why the session is allowed or lists each missing step with what to do (allow it on the machine; sign in with Tailscale again) and holds the Terminal sign-in limit select (1 hour, 1 day, 7 days, 30 days, 90 days, No limit), and a Session log of who, when, how long and how each ended. Never a dead button: Open terminal is disabled only while a step is listed."
  macos: "Allow remote terminal is a toggle in Settings > Local permissions, off by default, saved into the background worker's policy on install. While a session is open the menu bar icon is redrawn with an orange ring (terminal-ring token; the menu bar drops SwiftUI overlays) and the panel shows a banner, Remote terminal open (or N open), with End, which ends every session on this Mac."
  windows: "Same as macOS: Allow remote terminal checkbox in Settings, orange ring drawn onto the notification-area icon, and the flyout banner with End."
assertions: []
refs:
  - '@screen:workspace.node-terminal'
  - '@screen:worker.panel#terminal-banner'
  - '@screen:worker.settings#remote-terminal'
amendments:
  - date: "2026-12-09"
    by: Don
    summary: 'Web Terminal tab built: session bar, screen, Access steps with the sign-in limit select, Session log; relay is long-polled HTTPS, not WebSockets'
    change: scope
    replaces: none
  - date: "2026-12-09"
    by: Don
    summary: 'Mac and Windows apps built: Allow remote terminal setting, orange icon ring and panel banner with End'
    change: scope
    replaces: none
  - date: "2026-12-09"
    by: Don
    summary: Fidelity baseline for workspace.node-terminal (measured 0.557). The capture shows the tab before access is granted (the admin token has no Tailscale sign-in, so Access lists the steps and there is no session), while the comp shows an open session with its screen and log; demo data and the page header also differ. Lower this as the capture gains a signed-in session; the gate fails if it drifts further.
    change: none
    replaces: none
    accepts: {screen: workspace.node-terminal, score: 0.59}
---

Proposed in the desktop presence plan (2026-12-08). The browser and the worker both connect out to the controller, which relays the session; nothing listens on the worker. Sessions need a sign-in no older than the terminal sign-in limit, a controller setting from 1 hour to 90 days or no limit (default 30 days) because Don is often away from computers for weeks; run as the worker's OS user, end after 30 minutes idle, and at most two run per node. What is typed is not recorded.
