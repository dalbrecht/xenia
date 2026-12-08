---
id: worker-pairing-code
noun: Worker pairing code
status: ruled
owner: split
cells:
  web: Each waiting worker in Nodes shows its name, node ID, platform, request time and eight-character code, with Approve and Reject. Approve connects it in one click; the code is shown so the operator can compare it with the worker.
  macos: 'n/a: the worker app only shows the code after Request access; approval happens in the web controller'
  windows: 'n/a: the worker app only shows the code after Request access; approval happens in the web controller'
assertions:
  - {kind: gate-check, ref: ui-contract#worker-code, platform: web}
amendments:
  - date: "2026-12-08"
    by: Don
    summary: Waiting workers show their code and are approved with one click in Nodes; typing the code is no longer required (Don, 2026-12-08).
    change: answer
    replaces: none
    assertions:
      - kind: ui-test
        ref: approves a waiting worker with one click and rejects another on a phone
        platform: web
---

Approval works like a TV sign-in code. The worker (desktop app or `xenia pair` on a headless machine) shows a short code and appears under Connect a worker on @screen:workspace.nodes within a few seconds. The operator selects Approve on that request; no typing is needed. The code is printed on the request so the operator can check it against the worker's screen when more than one machine is waiting. Typing the code was required until 2026-12-08, but codes expire in five minutes and typing them cost more re-pairs than it prevented mistakes on a private tailnet (see the amendment). Approval still needs a signed-in operator, and names and platforms are reported by the worker, which the request says. The browser check `tests/node_pairing_ui.cjs` exercises the flow at 320 and 1440 pixels. The decide API still accepts a code alone, in any case, with spaces or a dash. The worker counterpart is @screen:worker.settings.
