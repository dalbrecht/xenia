---
id: manage-worker-queues
title: Manage a worker and its queues from either side
status: proposed
actors: [operator]
entry: worker.panel
---

```mermaid
flowchart TD
  panel["@worker.panel"] --> settings["@worker.settings"]
  panel --> inventory["@workspace.node-inventory"]
  nodes["@workspace.nodes"] --> inventory
  inventory --> queues["@workspace.node-queues"]
  queues --> panel
```

## Steps

1. On the machine, open @worker.panel from the menu bar or tray. It shows @worker.panel#identity, @worker.panel#running and @worker.panel#machine.
2. Pause with @worker.panel#pause: running work finishes and nothing new starts. Quitting the app with @worker.panel#quit never stops the worker.
3. Turn a project's Takes work or Automatic pickup switch in @worker.panel#queues, or change @worker.panel#capacity.
4. To allow a project the machine does not take yet, open @worker.settings#allowed-projects. Only the machine can raise this ceiling.
5. From the controller, open a worker from @workspace.nodes#node-row. @workspace.node-inventory#machine and @workspace.node-inventory#checkouts show what it reported; @workspace.node-inventory#rescan asks again.
6. In @workspace.node-queues#queues, turn the same switches inside the machine's ceiling. Each row says who changed it last and where, and @worker.panel#queues shows the same values.
