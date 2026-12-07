---
id: new-work
noun: New work
status: ruled
owner: system
cells:
  web: "New work opens from the toolbar on every view and width as a dialog that picks a project and its execution environment, then takes a task prompt and starts the work."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - kind: ui-test
    ref: "keeps the toolbar on one row of named icon controls and docks phone navigation at the bottom"
    platform: web
refs: ['@screen:access.compose', '@component:primary-button']
---
The browser test proves the dialog opens and closes from each view at four widths.
Submitting work is covered through the API by tests/e2e.py, which is not a UI
assertion; a browser test that submits from the dialog would close that gap.
