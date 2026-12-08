---
id: controller-sign-in
noun: Controller sign-in
status: ruled
owner: system
cells:
  web: "On the tailnet, a browser signs itself in from its Tailscale login with no typing; when Xenia refuses, the dialog says why and what to do and offers Sign in with Tailscale again. Otherwise connect with a controller token, a pairing link or a scanned QR code. The camera stops as soon as a scan ends or the dialog closes. Sign-out clears the stored token and every piece of workspace data on screen, and a response that arrives late cannot bring them back."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - {kind: ui-test, ref: "signs out and clears workspace data on a phone", platform: web}
  - {kind: ui-test, ref: "signs out and clears workspace data on a desktop", platform: web}
  - {kind: ui-test, ref: "signs in by scanning a pairing QR and releases the camera", platform: web}
  - kind: ui-test
    ref: "signs in with Tailscale without typing and explains a refusal on a phone"
    platform: web
  - kind: ui-test
    ref: "signs in with Tailscale without typing and explains a refusal on a desktop"
    platform: web
refs:
  - '@screen:access.connect#tailscale'
  - '@screen:access.connect#credential'
  - '@screen:access.connect#scanner'
---
An operator token is kept in session storage, so closing the browser signs out; a
paired device keeps its own device credential in local storage until it signs out,
which also ends the pairing on the server.

Tailscale sign-in exists because long tokens cannot be pasted through an IP KVM. Xenia
believes the `Tailscale-User-Login` header only from loopback (the controller binds
loopback, and `tailscale serve` strips client-sent identity headers) and only for logins in
`XENIA_TAILSCALE_LOGINS`; Funnel and tagged devices carry none. The browser gets the same
30-day device credential a scanned QR code gives, listed and revoked under Pair phone.
