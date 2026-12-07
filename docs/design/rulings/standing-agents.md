---
id: standing-agents
noun: Standing agents
status: ruled
owner: system
cells:
  web: "Agents lists standing agents with their instructions, policy, durable tasks, memory, timers and source credentials; Attention lists operator outcomes to acknowledge. A task chosen while the list reloads stays chosen, and paging works across agents."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions:
  - kind: ui-test
    ref: "manages standing agents, attention, schedules, memory and credentials on a phone"
    platform: web
  - kind: ui-test
    ref: "manages standing agents, attention, schedules, memory and credentials on a desktop"
    platform: web
  - kind: ui-test
    ref: "keeps delayed task selection and pages tasks across agents on a phone"
    platform: web
  - kind: ui-test
    ref: "keeps delayed task selection and pages tasks across agents on a desktop"
    platform: web
refs: ['@screen:workspace.agents', '@screen:workspace.attention#outcomes']
---
Rendering waits while a form is being edited, so a refresh never discards typing.
