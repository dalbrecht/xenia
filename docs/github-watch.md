# GitHub watch

The controller checks GitHub every two minutes for what needs you, so the desktop
console's GitHub screen and Inbox can show it. It polls because the controller sits
behind Tailscale with no public URL for webhooks.

## Turning it on

Set `XENIA_GITHUB_TOKEN` on the controller to a GitHub token, then add repositories
to watch from the console (or `POST /api/github/watch`). With the variable unset the
watcher is off and the attention endpoint answers `"configured": false`.

Use a **classic** personal access token with the `repo` and `notifications` scopes.
A fine-grained token works for review requests and agent pull requests, but GitHub
does not let fine-grained tokens read notifications, so mentions, assignments and
security alerts are missing; the attention answer's `error` says so.

The token stays on the controller. It is only sent to `https://api.github.com`, and
only for reads: the watcher never writes to GitHub.

## What a pass reads

For the watched repositories only:

- review requests waiting on you (`GET /search/issues`, `review-requested:@me`);
- your participating notifications whose reason is a mention, a team mention, an
  assignment or a security alert (`GET /notifications?participating=true`);
- each open pull request whose head branch starts with `xenia/` (an agent's work),
  with its mergeable state, auto-merge setting, check runs and reviews.

An agent pull request becomes an item when its checks failed, it has conflicts
(`mergeable_state` `dirty`), or a reviewer's latest review requests changes. A review
request that also arrives as a notification is listed once.

A pass costs two calls plus one per watched repository plus three per open agent pull
request. It stops when fewer than 50 calls are left in the rate-limit window and says
so. A pass where every call failed keeps the last good list; any failure is reported
in `error`, and `checked` is the time of the last pass.

## API (operator token)

`POST /api/github/attention {}` answers:

```json
{
  "configured": true,
  "checked": 1765100000,
  "error": null,
  "rate": {"remaining": 4870, "reset": 1765103600},
  "repos": ["dalbrecht/monti"],
  "items": [{"key": "review:dalbrecht/monti#5", "kind": "review_requested", "repo": "dalbrecht/monti",
             "number": 5, "title": "Tidy docs", "url": "https://github.com/dalbrecht/monti/pull/5",
             "next_step": "Review the pull request.", "updated": "2026-12-07T10:00:00Z"}],
  "agent_prs": [{"repo": "dalbrecht/monti", "number": 40, "title": "…", "url": "…", "branch": "xenia/j1",
                 "draft": false, "checks": "failed", "review": "none", "mergeable": "blocked",
                 "auto_merge": true}]
}
```

`kind` is `review_requested`, `mention`, `assigned`, `security_alert` or
`agent_pr_blocked`. `checks` is `passed`, `failed`, `pending` or `none`; `review` is
`approved`, `changes_requested` or `none`.

`POST /api/github/watch {"repo": "owner/name"}` and `POST /api/github/unwatch` edit the
list (at most 50) and answer like `attention`. Unwatching drops that repository's items
at once.

## Not covered yet

Offline self-hosted runners are shown on the Machines screen from the workers' own
reports, not from GitHub. Turning on auto-merge is the review screen's job and needs
the agent's branch pushed, which Xenia does not do yet.
