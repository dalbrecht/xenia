---
id: phone-pairing
noun: Phone pairing
status: ruled
owner: system
cells:
  web: "Pair phone shows a short-lived, single-use QR code for the controller's HTTPS address and lists paired devices. A used code is refused; the paired phone gets its own credential, revoked when it signs out."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - kind: ui-test
    ref: "pairs a phone with a single-use QR code and revokes it on sign-out"
    platform: web
refs: ['@screen:access.pair#code', '@screen:access.pair#devices']
---
A phone never receives the operator's token: each device has its own credential that
can be revoked alone. The Monti phone app currently connects with an operator token
instead; QR pairing is planned to replace that.
