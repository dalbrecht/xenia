# Live feed

`POST /api/live` answers for every live run at once, so a screen that shows many runs
(the desktop console's mission control) makes one request per refresh instead of one per
run.

## Request and answer

The first request sends `{}`. Every later one sends the previous answer's `cursor`:

```json
{"after": 1234}
```

The answer lists the live jobs (`queued`, `running`, `cancel_requested`, `unknown`), newest
first, at most 24:

```json
{"cursor": 1250, "jobs": [{"id": "…", "project": "monti", "prompt": "First line of the prompt",
  "runner": "claude", "node_id": "…", "state": "running", "created": 1765140000,
  "branch": "xenia/…", "approval_pending": false, "text": "…", "reset": false}]}
```

- `text` is the job's output after `after` (`reset: false`). Append it to what you have.
- On the first request, or when a job wrote more than 200,000 bytes since `after`, `text` is
  the job's tail instead (its last chunks, back to a line start) and `reset` is `true`.
  Replace what you have.
- A job missing from the answer is no longer live; read its final state elsewhere.
- `prompt` is the first line, at most 200 characters.
- `cursor` is the newest output sequence number across all jobs.

Output chunks share one global sequence, which is what makes one cursor work for every job.
Any admin token may call it. A negative or non-numeric `after` is a 400.
