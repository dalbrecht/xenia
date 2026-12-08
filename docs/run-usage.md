# Run usage

The controller reads each run's own JSON events as its output arrives and keeps what the
run used, for the console's status line and the compute share's model-spend measure.

| Field | Claude Code | Codex |
|---|---|---|
| `model` | `system`/`init` `model`, or the latest `assistant.message.model` | not reported (null) |
| `context_tokens` | the latest assistant message's input, cache-read and cache-creation tokens | the latest turn's input tokens |
| `input_tokens`, `output_tokens` | summed over each turn's `result.usage` (input includes cached) | summed over `turn.completed.usage` |
| `cost_usd` | summed over each turn's `result.total_cost_usd` | not reported (null) |
| `turns` | `result` events seen | `turn.completed` events seen |

Tokens and cost arrive when a turn ends; the model and context update as the run goes.
Output chunks that split a line are joined before reading. Plain log lines are ignored.

`POST /api/usage {id}` (operator token) returns those fields for one run.

## Forking a run

`POST /api/fork {id, prompt}` starts a new run of a finished run that has a branch. The
new run goes to the same machine (the branch lives in that machine's checkout) and gets
its own `xenia/<job>` branch and worktree, starting from the forked branch's last commit.
Runner sessions belong to their worktree, so the fork carries the code and the earlier
request in its prompt, not the conversation. The original run and branch are untouched.
