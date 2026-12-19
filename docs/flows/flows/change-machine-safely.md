---
id: change-machine-safely
title: Change a machine safely
status: proposed
actors: [operator]
entry: workspace.capacity
---

```mermaid
flowchart TD
  n0["@workspace.capacity"]
  n1["@workspace.nodes"]
  n2["@workspace.confirm"]
  n0 --> n1
  n1 --> n2
  n2 --> n1
```

## Steps

1. Set @workspace.capacity#count and save to return to @workspace.nodes.
2. Revoke from @workspace.nodes only after reading @workspace.confirm#consequence.
