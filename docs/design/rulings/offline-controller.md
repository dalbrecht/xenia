---
id: offline-controller
noun: Offline controller
status: ruled
owner: system
cells:
  web: "The controller installs as a web app and opens its app shell from the cache when the server is unreachable. API answers are never cached, so no stale workspace data is shown."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - {kind: ui-test, ref: "opens the installed controller offline from its cache", platform: web}
refs: ['@screen:access.connect']
---
Pages and assets are fetched network first. Browser tests that inject faults block
the service worker; this one is the test of real caching.
