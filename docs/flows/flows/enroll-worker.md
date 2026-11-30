---
id: enroll-worker
title: Enroll and constrain a worker
status: shipped
actors: [operator]
entry: worker.settings
---

```mermaid
flowchart TD
  worker["@worker.settings"] --> nodes["@workspace.nodes"]
  nodes --> worker
  nodes --> projects["@workspace.projects"]
  nodes --> help["@access.worker"]
  projects --> add["@workspace.add-project"]
  projects --> environment["@workspace.environment"]
  projects --> assignment["@workspace.assignment"]
```

## Steps

1. Set the controller URL in @worker.settings#connection.
2. Choose @worker.settings#permissions locally and request @worker.settings#enrollment.
3. Approve the request from @workspace.nodes#nodes in the web controller.
4. Start the native worker using @worker.settings#status. The controller cannot raise local permissions.

5. Assign the worker in @workspace.projects#assignment and choose @workspace.projects#environment.
6. For a new checkout, add @workspace.add-project#directory, configure @workspace.environment#setup and choose @workspace.assignment#node.
7. For headless or legacy setup, follow @access.worker#manual.
