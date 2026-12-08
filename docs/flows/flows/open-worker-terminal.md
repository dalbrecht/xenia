---
id: open-worker-terminal
title: Open a terminal on a worker
status: proposed
actors: [operator]
entry: workspace.nodes
---

```mermaid
flowchart TD
  nodes["@workspace.nodes"] --> inventory["@workspace.node-inventory"]
  inventory --> terminal["@workspace.node-terminal"]
  settings["@worker.settings"] -.-> terminal
  terminal -.-> panel["@worker.panel"]
```

## Steps

1. On the machine, turn on @worker.settings#remote-terminal. The controller cannot turn it on.
2. In the controller, open the worker from @workspace.nodes#node-row and choose @workspace.node-inventory#open-terminal.
3. Without a recent sign-in, @workspace.node-terminal shows its sign-in-needed state; sign in with Tailscale or the controller token.
4. Type in @workspace.node-terminal#screen. @workspace.node-terminal#session-bar shows the shell, user, directory and idle limit.
5. While it is open, @worker.panel#terminal-banner shows on the machine with End, and the menu bar or tray icon gets its ring.
6. End it from @workspace.node-terminal#session-bar or the machine. @workspace.node-terminal#session-log records who, when, how long and how it ended.
