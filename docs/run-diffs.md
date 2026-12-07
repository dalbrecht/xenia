# Run diffs

When a run succeeds, its worker records what the run changed so a person can review it
without the machine being online. This is the first half of review with auto-merge in the
desktop console; pushing the branch and turning on GitHub auto-merge come next.

## What is captured

The worker compares the run's worktree with the point where its branch left the
checkout's current commit (`git merge-base HEAD <checkout HEAD>`), so later commits on the
checkout are not shown as the agent's. It sends:

- `files`: one entry per changed file from `git diff --numstat`, with `added` and
  `removed` line counts (`null` for binary files), plus every untracked file with
  `"untracked": true` and no content. Agents are told to commit, so untracked files are
  usually a mistake worth seeing.
- `patch`: `git diff <base>` (committed and uncommitted changes to tracked files), cut at a
  line once it passes 300,000 bytes, with `truncated: true`.
- `base` and `head` commits.

The capture goes through the durable outbox to `POST /api/diff/report`, which only the
worker that owns the job may call. Replays overwrite the same row. A failed capture is
logged and never changes the run's outcome.

## Reading it

`POST /api/diff {"id": "<job id>"}` (any admin token) returns:

```json
{"available": true, "base": "…", "head": "…", "files": [{"path": "src/a.rs", "added": 3, "removed": 1}],
 "patch": "diff --git …", "truncated": false, "captured": 1765140000}
```

or `{"available": false, "reason": "…"}` while the run is still working, or for runs that
ended on an older worker. An unknown job id is a 400.

A follow-up run on the same worktree replaces the capture with the branch's new state.
