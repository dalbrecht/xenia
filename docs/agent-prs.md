# Agent pull requests

Xenia turns a succeeded agent run into a draft pull request, and an approval into GitHub
auto-merge. Xenia never merges: GitHub does, once the pull request's checks and branch
rules pass.

## When a run succeeds

1. The worker captures the run's diff (see [run diffs](run-diffs.md)), then pushes the
   job's branch: `git push origin HEAD:refs/heads/xenia/<job>` from the job's worktree,
   with the machine's own git credentials.
2. It skips the push, and says why, when the checkout has no `origin`, when `origin` is
   not on GitHub, or when the run made no commits. Agents are told to commit their work.
3. The worker reports the outcome through its durable outbox to
   `POST /api/agent-pr/report` (worker token): `id`, `node_id`, `branch`, `repo`
   (`owner/name`), `base` (the checkout's current branch), `head`, `subject` (the head
   commit's subject), `pushed`, `error`.
4. Every 15 seconds the controller opens a **draft** pull request for each pushed branch
   with `XENIA_GITHUB_TOKEN`. It is titled with the head commit's subject, so a squash merge
   keeps the agent's conventional-commit message for release notes; without one, with
   `Agent: ` and the prompt's first line. For a Monti ticket the description names the ticket
   (a link when `XENIA_MONTI_URL` is `https://`), and when the ticket was imported from an
   issue of the same repository it says `Closes #N`, so the merge closes the issue. If one
   is already open for the branch, it adopts it. It also adds the repository to the GitHub watch list, so
   the pull request's checks show on the console's GitHub screen.

A follow-up run on the same branch pushes again; the open pull request keeps its number
and picks up the new commits.

Set `XENIA_PUSH_AGENT_BRANCHES=0` on a worker to keep its branches local.

## Approving

`POST /api/agent-pr/approve {id}` (operator token) asks the controller to mark the pull
request ready for review and turn on auto-merge with squash. The next pass does both
through GitHub's GraphQL API. If GitHub refuses, the pull request stays open with the
reason, and approving again retries. GitHub only turns auto-merge on while something still
blocks the merge, such as a required check: on a base branch that requires none it answers
that the pull request is in "clean" or "unstable" status, and the reason says to require a
check in the branch rules.

The controller asks GitHub on each pass whether an open pull request merged or was closed,
so one a person merged by hand after auto-merge was refused is noticed too. A worker agent
cannot be deleted while one of its approved pull requests waits to merge, because the merge
is reported to Monti with that agent's token.

## Monti tickets

A succeeded run waits up to two minutes for its pull request to open before it moves its
Monti ticket to review, so the ticket's run links the pull request. Approving in Monti's
review approves the ticket **on merge**: it stays in review until the pull request merges,
then the controller reports `POST /api/v1/tickets/{id}/run/merged` with the claiming
worker's token and Monti moves it to done. If Monti refuses (no approval waiting, or a
Monti older than 0.7), the link shows `merge_unreported` with the reason.

## State

`POST /api/agent-pr {id}` returns `job`, `repo`, `branch`, `base`, `head`, `number`, `url`,
`error`, `updated` and `state`:

| State | Meaning |
|---|---|
| `none` | No push report yet. |
| `not_pushed` | The worker did not push; `error` says why. |
| `opening` | Pushed; the controller opens the pull request on its next pass. |
| `open_failed` | GitHub refused to open it; `error` says why. |
| `open` | A draft pull request is open. |
| `approving` | Approved; the controller marks it ready and turns on auto-merge next. |
| `approve_failed` | GitHub refused; `error` says why. Approve again to retry. |
| `approved` | Ready for review with auto-merge on. |
| `merged` | GitHub merged it. |
| `closed` | It was closed without merging. |

Without `XENIA_GITHUB_TOKEN` on the controller, pushed branches stay in `opening`.
