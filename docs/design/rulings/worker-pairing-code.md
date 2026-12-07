---
id: worker-pairing-code
noun: Worker pairing code
status: ruled
owner: split
cells:
  web: The operator types the worker's eight-character code in Nodes, sees the matching worker, then selects Connect worker. Waiting requests are listed without their codes.
  macos: 'n/a: the worker app only shows the code after Request access; approval happens in the web controller'
  windows: 'n/a: the worker app only shows the code after Request access; approval happens in the web controller'
assertions:
  - {kind: gate-check, ref: ui-contract#worker-code, platform: web}
---

Approval works like a TV sign-in code. The worker (desktop app or `xenia pair` on a headless machine) shows a short code, and the operator enters it on @screen:workspace.nodes. Typing the code is the proof that the operator can see that worker, so the controller does not display codes next to waiting requests and does not offer an approve button until a code matches. The browser check `tests/node_pairing_ui.cjs` exercises the flow at 320 and 1440 pixels. Codes are eight uppercase hexadecimal characters and are accepted in any case, with spaces or a dash. The worker counterpart is @screen:worker.settings.
