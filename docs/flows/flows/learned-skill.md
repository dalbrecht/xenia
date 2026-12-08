---
id: learned-skill
title: Review a learned skill
status: shipped
actors: [operator]
entry: workspace.attention
---

```mermaid
flowchart TD
  attention["@workspace.attention"] --> agents["@workspace.agents"]
  agents --> compose["@access.compose"]
```

## Steps

1. After a successful run proposes a skill, review it in @workspace.attention#skill-review: approve it, edit then approve it, or reject it.
2. Find approved skills in @workspace.agents#skills. Copy one to the repository through @access.compose, or retire it.
