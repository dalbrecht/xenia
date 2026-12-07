# Compute share

Each project can hold a percentage of agent compute. When a worker asks for work, the
controller hands out the job of the project furthest below its share, instead of the
oldest job overall.

## How the next slot is chosen

1. Jobs the worker cannot run (wrong runner, project not eligible on that node, runner not
   provisioned, a standing agent's task already busy) are left out, as before.
2. A project at its **cap** (its jobs running at once, on every node) is left out.
3. With **no shares set**, the oldest job goes first: claiming is first in, first out, as
   it was before shares existed.
4. Otherwise the project with a share whose recent use is furthest below that share goes
   next. Inside a project, the oldest job goes first.
5. Projects without a share get a slot only when no project with a share has work waiting.
   Idle share is lent, never wasted.

**Recent use** is slot time: how long each job held a worker slot (from `running` until it
leaves `running`, `cancel_requested` and `unknown`), over the last 24 hours, with each
second weighted by how recent it is (1 now, 0 at 24 hours ago). A project's use is its
part of all projects' weighted slot time. Slot time is recorded by SQLite triggers on the
`jobs` table, so every path that starts or ends a job counts.

## API

Both calls need the admin token.

- `POST /api/compute/shares` returns `measure` (`slot_time`), `window_hours` (24),
  `total_share`, `projects` (`id`, `name`, `share`, `cap`, `used` as a percentage,
  `running`, `queued`), `next` (`project`, `name`, `reason`, or `null` when nothing is
  waiting or everything waiting is capped) and `all_capped`.
- `POST /api/compute/share` with `{"project": id, "share": 0-100, "cap": null | 1-64}`
  sets one project and returns the same answer. Shares across projects add up to at most
  100; a share of 0 with no cap removes the row.

The `next` answer ignores node eligibility: it says who would go next on a node that can
run everything.

## Not yet

Model spend as the measure, and a slot kept for runs started by hand.
