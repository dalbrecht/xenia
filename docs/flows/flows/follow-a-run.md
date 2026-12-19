---
id: follow-a-run
title: Follow a run on its own page
status: proposed
actors: [operator]
entry: workspace.run
---

```mermaid
flowchart TD
  n0["@workspace.run"]
  n1["@workspace.conversations"]
  n0 --> n1
```

## Steps

1. Open @workspace.run from @workspace.conversations.
2. Answer @workspace.run#decision, then read @workspace.run#details when it ends.
