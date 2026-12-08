# Learned skills

- **Status:** Accepted
- **Date:** 2026-12-08
- **Related:** #22, [worker agents](worker-agents-spec.md), [always-on agents](always-on-agents.md)

Agents learn reusable procedures from their runs and propose them as skills in
the `SKILL.md` format that Claude Code and Codex both load. Nothing an agent
proposes takes effect until a person approves it. Approved skills are kept by
the controller, versioned per project, and installed into every later run on
that project. An approved skill can also be copied into the repository through
an ordinary agent run and pull request.

Prior art: Hermes Agent's skill loop (`skill_manage` create/patch, progressive
disclosure, an optional `write_approval` gate). Xenia differs in three ways
that follow from running many short, sandboxed CLI runs on several machines:
the gate is always on, skills live on the controller rather than one machine,
and runs propose by writing files instead of calling a tool, so no runner needs
network access or credentials to do it.

## Decisions

- **Where skills live (Don, 2026-12-08):** in Xenia, per project, with an export
  to the repository. Review is one tap with no CI wait, skills reach every
  worker, and a skill worth keeping for people's own sessions can still land in
  the repo by pull request.
- **Always reviewed:** a proposal is never active on its own. Approving creates
  a new version; rejecting keeps the record with an optional note.
- **Successful runs only:** a failed or canceled run's proposals are dropped,
  so a run that went wrong cannot teach the next one.

## Lifecycle

1. **Claim.** The controller adds `skills` to every job claim: the active
   skills for the job's project plus those approved for all projects (a project
   skill shadows an all-projects skill of the same name), at most 32. It records
   which version each job received (`skill_uses`).
2. **Install.** Before the runner starts, the worker writes each skill to
   `.claude/skills/xenia-<name>/SKILL.md` (Claude Code) and
   `.agents/skills/xenia-<name>/SKILL.md` (Codex), plus a built-in
   `xenia-propose-skill` skill that explains how to propose, and
   `.xenia/skills.json` with the versions it installed. It adds
   `/.claude/skills/xenia-*/`, `/.agents/skills/xenia-*/` and `/.xenia/` to the
   checkout's `info/exclude`, so none of this is committed, diffed or pushed.
   The `xenia-` prefix keeps learned skills apart from a repository's own. A
   follow-up run in the same worktree gets a fresh install and an empty
   proposals folder.
3. **Prompt.** A prompt a person typed reaches the runner unchanged; the run
   finds `xenia-propose-skill` through its runner's normal skill discovery.
   Prompts Xenia writes itself (standing agents, Monti worker agents) also gain
   a short paragraph naming the installed skills and inviting a proposal.
4. **Propose.** The agent writes `.xenia/skill-proposals/<name>/SKILL.md` with
   `name`, `description` and an optional `reason` in its front matter. To refine
   a learned skill it copies the installed file there and edits it.
5. **Collect.** When the run succeeds, the worker reads the proposals. One
   identical to the installed skill is dropped; one naming an installed skill
   carries that `base_version`. Unreadable proposals are noted in the run's
   output. Proposals go to `POST /api/skills/report` through the durable
   outbox, so a controller restart loses nothing.
6. **Review.** `GET /api/skills` lists pending proposals with the run that made
   them and the current version they would replace. `POST /api/skills/decide`
   with `approve` (optionally with edited `description`/`body`, or
   `all_projects: true`) or `reject` (optional `note`).
7. **Refine.** Approving an edit whose `base_version` is no longer current is
   refused (the proposal is shown as stale), so two runs editing the same
   version cannot silently overwrite each other.
8. **Retire and history.** `POST /api/skills/retire` stops a skill reaching
   runs; its history stays, and approving the same name later revives it as the
   next version. `POST /api/skills/history` lists every version with the
   proposal, job and note that produced it.
9. **Export.** `POST /api/skills/export {id}` returns a prompt that writes the
   skill, without the prefix, to `.claude/skills/<name>/` and
   `.agents/skills/<name>/` and commits it. The PWA starts it as New work; the
   run's draft pull request is reviewed like any other.

## Screens

Proposals lead **Attention** (Approve, Reject, or Review and edit, which can
also widen a new skill to all projects). Approved skills are listed under
**Learned skills** on **Agents** with Copy to repo, which opens New work with the
export prompt, and Retire skill. Records: ruling `learned-skills`, flow
`learned-skill`.

## Limits and checks

| Limit | Value |
| --- | --- |
| Skill name | lowercase letters, digits, hyphens; at most 48; not starting with `xenia-` |
| Description | one line, at most 400 characters |
| Body | at most 16 KB |
| Proposals per run | 3 |
| Pending proposals | 50 across the controller |
| Active skills per project | 32 |

Proposals, reasons and reviewer edits are refused when they contain the shapes
of private keys, GitHub, Anthropic, OpenAI, Slack or AWS credentials, or a
literal bearer token or password (placeholders such as `$TOKEN` are fine).
This is a guard against accidents, not a secret scanner; review still reads
the text.

Only the worker that ran a job can report proposals for it, and a replayed
report is idempotent per job and skill name. Old workers ignore the claim's
`skills` key; a new worker talking to an old controller gets no `skills` key
and skips the whole feature.

## Not yet

- Per-agent scope. Skills are per project or for all projects; the proposing
  run is recorded, so per-agent scope can be added without migrating data.
- Supporting files (`references/`, `scripts/`). A learned skill is one
  `SKILL.md`.
