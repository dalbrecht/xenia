# Installing Xenia on a Mac and keeping it updated

`scripts/xenia-host.py` installs the Xenia engine from GitHub releases, runs the controller,
a headless worker or both as launch agents, and updates them every hour. It needs macOS on
Apple silicon and the `python3` that ships with macOS. Xenia's releases are public, so no
GitHub sign-in is needed. Linux support is planned; meanwhile use the systemd unit in
[headless workers](headless-workers.md).

## Install

On the controller Mac, stop a controller you run today (`python3 scripts/macos-controller.py
stop` and `uninstall`, or the foreground `run-controller.sh`). On a worker, pair it first with
`xenia pair <controller>` ([headless workers](headless-workers.md)). Then, from the shell whose
`PATH` finds `claude`, `codex` and `git`:

```sh
python3 scripts/xenia-host.py install controller          # the controller Mac
python3 scripts/xenia-host.py install worker              # a headless worker
python3 scripts/xenia-host.py install controller worker   # one Mac doing both
```

`--version v0.3.0` installs a specific release; before any release has a tarball for your Mac,
`./scripts/build-release.sh && ./scripts/package-release.sh v<version> aarch64-apple-darwin target/release/xenia dist`
and `install … --from-tarball dist/xenia-v<version>-aarch64-apple-darwin.tar.gz` installs a local
build, and later updates come from GitHub; `--listen 127.0.0.1:<port>` moves the
controller off 8080. The agents copy this shell's `PATH` and every `XENIA_*` setting except
tokens (for example `XENIA_ALLOWED_ORIGINS`, `XENIA_PROJECTS_ROOT`, `XENIA_CAPACITY` and the
local permissions), so set those before installing, or run `uninstall` and `install` again to
change them. Only a worker paired with `xenia pair` can run as an agent, because tokens are
never written into an agent. The controller keeps its token and database in `~/.local/share/xenia`, and reads Monti's worker token (`XENIA_MONTI_TOKEN`) from `monti-token` and the GitHub token (`XENIA_GITHUB_TOKEN`) from `github-token` there (mode 600) when those files exist; the worker
keeps its identity in `~/.xenia-worker`.

| Agent | What it does | Log (`~/Library/Logs/xenia/`) |
| --- | --- | --- |
| `org.xenia.host.controller` | `current/run-controller.sh`, restarted if it exits | `controller.log` |
| `org.xenia.host.worker` | `current/xenia worker`, restarted if it fails | `worker.log` |
| `org.xenia.host.updater` | `xenia-host.py update` every hour | `updater.log` |

Releases live in `~/.local/share/xenia/engine/releases/<version>`, with `current` and `previous`
links; the last 3 are kept.

## What an update does

1. Asks GitHub for the latest release, downloads `xenia-<tag>-aarch64-apple-darwin.tar.gz` and
   `SHA256SUMS`, and refuses a tarball whose checksum does not match.
2. **Worker:** if the worker has any child process, a job is running, so the update waits for
   the next hourly run. Otherwise it creates `engine/worker.stop` (the worker's
   `XENIA_STOP_FILE`): the worker stops claiming work, finishes anything it claimed in that
   instant and exits. If it is still finishing after 5 minutes, the run ends as `deferred` and
   the next run completes the update; until then the worker takes no new work.
3. **Controller:** stops it and copies `controller.db` (and `-wal`, `-shm`) into
   `engine/upgrade-snapshots/` (the last 3 are kept). Running jobs survive a controller
   restart; workers reconnect.
4. Switches `current`, starts the controller and waits up to 60 seconds for `GET /health` to
   report the new version, then starts the worker and checks it is still running 15 seconds
   later.
5. If either does not come up, both are stopped, the controller database copy is put back,
   `current` goes back to the old release and both start again. That release is skipped until a
   newer one appears or you run `update --retry`.
6. After a good update the hourly agent's copy of `xenia-host.py` is replaced with the one in
   the release, so fixes to the updater arrive the same way.

A worker that manages GitHub Actions runners (`XENIA_GITHUB_RUNNERS`) has those runners as
child processes, so it always looks busy and is never updated automatically; run
`update` by hand after stopping them.

`rollback` after a successful update also restores the controller database copied before that
update, keeping the current one in `upgrade-snapshots/`. If copying the database fails (for
example on a full disk), both roles are started again on the unchanged release before the error
is reported.

## Commands

```sh
python3 ~/.local/share/xenia/engine/bin/xenia-host.py status
python3 ~/.local/share/xenia/engine/bin/xenia-host.py update --check
python3 ~/.local/share/xenia/engine/bin/xenia-host.py update [--retry]
python3 ~/.local/share/xenia/engine/bin/xenia-host.py rollback
python3 ~/.local/share/xenia/engine/bin/xenia-host.py uninstall   # agents and links; releases and data stay
```

## Not yet verified

The update logic is tested with a fake launchd and fake releases (`python3 tests/xenia_host.py`).
Real `launchctl` control, `pgrep`-based busy detection and an update between two real releases
on a Mac still need checking on a device. A controller and its workers may briefly run different
versions while hosts update at different times.
