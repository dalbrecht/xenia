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
   (`owner/name`), `base` (the checkout's current branch), `head`, `pushed`, `error`.
4. Every 15 seconds the controller opens a **draft** pull request for each pushed branch
   with `XENIA_GITHUB_TOKEN`, titled from the prompt's first line. If one is already open
   for the branch, it adopts it. It also adds the repository to the GitHub watch list, so
   the pull request's checks show on the console's GitHub screen.

A follow-up run on the same branch pushes again; the open pull request keeps its number
and picks up the new commits.

Set `XENIA_PUSH_AGENT_BRANCHES=0` on a worker to keep its branches local.

## Approving

`POST /api/agent-pr/approve {id}` (operator token) asks the controller to mark the pull
request ready for review and turn on auto-merge with squash. The next pass does both
through GitHub's GraphQL API. If the repository does not allow auto-merge, the pull
request stays open with the reason, and approving again retries.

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

Without `XENIA_GITHUB_TOKEN` on the controller, pushed branches stay in `opening`.
