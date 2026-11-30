---
id: pair-phone
title: Pair another browser
status: shipped
actors: [operator]
entry: access.pair
---

```mermaid
flowchart TD
  pair["@access.pair"] --> connect["@access.connect"]
  connect --> history["@workspace.conversations"]
```

## Steps

1. Open @access.pair, enter @access.pair#origin and generate @access.pair#code.
2. Scan with the phone camera or @access.connect#scanner.
3. The single-use credential opens @workspace.conversations.
4. Revoke access in @access.pair#devices when needed.
