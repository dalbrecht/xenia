---
id: run-work
title: Run and supervise work
status: shipped
actors: [operator]
entry: access.connect
---

```mermaid
flowchart TD
  connect["@access.connect"] --> history["@workspace.conversations"]
  history --> compose["@access.compose"]
  compose --> queue["@workspace.queue"]
  queue --> history
```

## Steps

1. Connect through @access.connect#credential or @access.connect#scanner.
2. Open @access.compose, choose @access.compose#project and submit a prompt.
3. Track @workspace.queue#runs and open @workspace.conversations#detail.
4. Review approvals and questions in @workspace.conversations#detail before answering.
