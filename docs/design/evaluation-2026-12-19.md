# Xenia: the controller and the worker apps

## Anti-Pattern Verdict

Minor issues. Nothing deceptive, but one page gives false reassurance.

## Priority Issues

### Critical (blocks core task completion or violates regulations)

**Needs attention says nothing is waiting while a run waits for approval**

- **What happens:** The page draws agent messages and proposed skills only (`web/agents.js`), and the navigation has no count.
- **Why it matters:** A run stays paused while the page built to catch it says all is well.
- **Breaks:** Visibility of system status.
- **Change:** Put every approval, question and outcome in one Inbox with a count.

### Major (significant friction, potential user harm)

**New work disappears on four of six pages**

- **What happens:** The toolbar button changes by page (`web/app.js`), so Nodes, Projects, Agents and Needs attention have no way to start work.
- **Why it matters:** The main task depends on being on the right page first.
- **Breaks:** Consistency and standards.
- **Change:** Offer New run on every page, and give each page its own second action.

**Conversations and Work queue show the same things**

- **What happens:** The queue lists finished work as well as waiting work.
- **Why it matters:** People cannot tell which page answers their question.
- **Breaks:** Consistency and standards.
- **Change:** Make the queue a tab in Runs that shows only what is waiting.

**Phone navigation cannot be read**

- **What happens:** Six tabs share the bar with 9 pixel labels, some cut off.
- **Why it matters:** People guess at destinations or tap the wrong one.
- **Breaks:** Recognition rather than recall.
- **Change:** Cut to five destinations with readable labels.

### Minor (degraded experience, recoverable)

**Cancel and Done look like close icons**

- **What happens:** Dialog buttons inherit a small grey close style.
- **Why it matters:** The way out of a dialog is hard to see.
- **Breaks:** User control and freedom.
- **Change:** Give every dialog a real Cancel beside its primary button.

**Sign-in offers three main buttons**

- **What happens:** Tailscale comes first even when it is off.
- **Why it matters:** The first choice a person tries may be the one that cannot work.
- **Breaks:** Error prevention.
- **Change:** Offer one primary action, and Tailscale only when it is on.

**Destructive actions and capacity use browser boxes**

- **What happens:** Twelve actions open the browser confirm or prompt box.
- **Why it matters:** OK does not name what is lost, and a prompt accepts anything.
- **Breaks:** Error prevention.
- **Change:** Use designed dialogs that name the action and limit the input.

**The controller is light only**

- **What happens:** There is no dark appearance.
- **Why it matters:** It is harsh at night and does not match Monti beside it.
- **Breaks:** Flexibility and efficiency of use.
- **Change:** Adopt the family look, with dark and light.

**Worker settings are about twenty ungrouped fields**

- **What happens:** Older SSH fields sit level with everyday ones in both desktop apps.
- **Why it matters:** People meet settings they will never need before those they came for.
- **Breaks:** Aesthetic and minimalist design.
- **Change:** Group the settings and move SSH under another way to connect.

**Worktree state competes with the outcome**

- **What happens:** "Worktree retained" sits beside the result with the same weight.
- **Why it matters:** A housekeeping detail reads like part of the result.
- **Breaks:** Aesthetic and minimalist design.
- **Change:** Move worktree state into the run details.

## Positive Findings

- The queue pages explain why a machine is held to its own limit.
- Error messages give a specific next step.
- Destructive actions always ask first.
- Enrolment shows a matching code before a machine is trusted.
