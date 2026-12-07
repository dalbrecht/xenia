---
id: project-environments
noun: Project environments
status: ruled
owner: system
cells:
  web: "Projects lists each project's checkout, execution environment (Native, Container or Hybrid) and worker assignments with their setup state. Dialogs add a project, edit its environment and assign it to an eligible worker; the worker's local permissions are shown, never raised."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - kind: ui-test
    ref: "configures project environments and assignments with local permissions and setup states on a phone"
    platform: web
  - kind: ui-test
    ref: "configures project environments and assignments with local permissions and setup states on a desktop"
    platform: web
refs:
  - '@screen:workspace.projects'
  - '@screen:workspace.environment'
  - '@screen:workspace.assignment'
  - '@screen:workspace.add-project'
  - '@component:assignment-card'
---
Retry setup appears only for a failed, unknown or not-yet-set-up assignment.
