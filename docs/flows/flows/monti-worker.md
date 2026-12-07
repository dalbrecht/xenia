---
id: monti-worker
title: Add a Monti worker
status: shipped
actors: [operator]
entry: workspace.agents
---

```mermaid
flowchart TD
  agents["@workspace.agents"] --> queue["@workspace.queue"]
  queue --> agents
```

## Steps

1. With a write token issued in Monti for a registered worker, add a Monti worker in @workspace.agents#workers with a machine, a runner and that token.
2. Follow the jobs it starts in @workspace.queue. Pause, resume or edit it in @workspace.agents#workers.
