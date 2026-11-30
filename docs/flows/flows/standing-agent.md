---
id: standing-agent
title: Operate a standing agent
status: shipped
actors: [operator]
entry: workspace.agents
---

```mermaid
flowchart TD
  agents["@workspace.agents"] --> attention["@workspace.attention"]
  attention --> agents
```

## Steps

1. Select the agent in @workspace.agents#agents and edit @workspace.agents#settings.
2. Inspect its @workspace.agents#tasks, recovery and memory.
3. Review @workspace.attention#outcomes and acknowledge handled outcomes.
