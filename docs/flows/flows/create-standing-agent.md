---
id: create-standing-agent
title: Create a standing agent
status: shipped
actors: [operator]
entry: workspace.agents
---

```mermaid
flowchart TD
  n0["@workspace.agents"]
  n1["@workspace.create-agent"]
  n0 --> n1
  n1 --> n0
```

## Steps

1. From @workspace.agents#create, open @workspace.create-agent.
2. Fill @workspace.create-agent#fields and create the agent; it opens on @workspace.agents.
