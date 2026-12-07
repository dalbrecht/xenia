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

1. Set the controller URL in @worker.settings#connection, or run `xenia pair SERVER` on a headless worker.
2. Choose @worker.settings#permissions locally and request @worker.settings#enrollment. The worker shows an eight-character code.
3. Enter that code in @workspace.nodes#code, check the worker in @workspace.nodes#match and connect it.
4. Start the native worker using @worker.settings#status, or run `xenia worker` on a headless worker. The controller cannot raise local permissions.

5. Assign the worker in @workspace.projects#assignment and choose @workspace.projects#environment.
6. For a new checkout, add @workspace.add-project#directory, configure @workspace.environment#setup and choose @workspace.assignment#node.
7. For legacy setup with a manually issued credential, follow @access.worker#manual.
