---
id: controller-sign-in
noun: Controller sign-in
status: ruled
owner: system
cells:
  web: "Connect with a controller token, a pairing link or a scanned QR code. The camera stops as soon as a scan ends or the dialog closes. Sign-out clears the stored token and every piece of workspace data on screen, and a response that arrives late cannot bring them back."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - {kind: ui-test, ref: "signs out and clears workspace data on a phone", platform: web}
  - {kind: ui-test, ref: "signs out and clears workspace data on a desktop", platform: web}
  - {kind: ui-test, ref: "signs in by scanning a pairing QR and releases the camera", platform: web}
refs: ['@screen:access.connect#credential', '@screen:access.connect#scanner']
---
An operator token is kept in session storage, so closing the browser signs out; a
paired device keeps its own device credential in local storage until it signs out,
which also ends the pairing on the server.
