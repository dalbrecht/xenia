# Messages to a running job

A person can send a message to a job while it runs. Monti's run page is the first client.

## Modes

| Mode | What happens | Claude Code adapter | Codex app-server adapter |
| --- | --- | --- | --- |
| `steer` (default) | Reaches the agent during the current turn, after its current tool call. Goes ahead of anything queued. | A stream-json user message written to stdin | `turn/steer` with `expectedTurnId` |
| `queue` | Becomes the next turn once the current one ends. | Written once the turn's result has arrived and the session is idle | `turn/start` on the same thread after `turn/completed` |
| `interrupt` | Stops the current turn, then is sent as the next turn. | `control_request` `interrupt`, then the message once idle | `turn/interrupt`, then `turn/start` after the interrupted turn completes |

Messages need the interactive adapters, which are still opt-in on each worker
(`XENIA_CLAUDE_CONTROL=1`, `XENIA_CODEX_APP_SERVER=1`, or the desktop worker's settings).
The plain CLIs read no input after they start. Workers report which adapters they run in
their heartbeat (`interactive`), and the controller offers modes only for those: a job on a
machine running the plain CLI refuses messages with a reason. A job still waiting for a
machine accepts them; if the machine that claims it cannot deliver them, they end
`undelivered`.

## API (controller token)

- `POST /api/messages/send` `{id, body, mode?}`: `mode` defaults to the first supported
  (`steer`). Refused for a job that has ended, for a body over 16,000 bytes, and past 20
  waiting messages.
- `POST /api/messages/list` `{id}` → `{modes, messages}`.
- `POST /api/messages/edit` `{message_id, body}` and `POST /api/messages/cancel`
  `{message_id}`: only while the message is `pending`.

## Delivery

States: `pending` → `sending` → `delivered` | `failed`, or `canceled` (by the person), or
`undelivered` (the run ended first).

The worker's `/api/control` poll (every 2 seconds) returns the job's messages. Returning
them moves `pending` to `sending`, which freezes their text. `sending` messages are offered
again on every poll so a restarted worker still gets them; the worker skips ids it has
already taken. After writing a message to the runner it records the transcript line
`{"type":"xenia.message","mode","text"}` and queues a durable `/api/messages/ack`
(`delivered`, or `failed` with Codex's refusal for a steer that arrived after the turn
ended). When a job reports a final state, anything still `pending` or `sending` becomes
`undelivered`.

## Limits

- Delivery is checked against synthetic runners (`tests/job_messages_e2e.py`), not yet
  against the installed CLIs.
- Claude Code's behaviour for a user message written mid-turn is taken from the
  stream-json input contract; a real-CLI contract check is still to do.
