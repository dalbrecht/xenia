# Headless workers

A headless worker is a computer with no Xenia desktop app: a server, a Mac mini
in a closet, a Linux box reached over SSH. Pairing works like signing in a TV:

1. On the worker, point it at the controller. It prints a short code.
2. In Xenia, open **Nodes**; the worker is waiting under **Connect a worker**.
   Select **Approve**.

The worker then keeps its own credential. You never copy a secret between
machines and there is nothing to set up beforehand.

The [node enrollment protocol](node-enrollment.md) describes what the controller
stores and checks. This page is the operator recipe.

## What you need

- The controller reachable from the worker over **HTTPS** with a certificate
  from a public CA. A Tailscale Serve name such as
  `controller-mac.example.ts.net:8443` works; see
  [Existing Tailscale network](installation.md#existing-tailscale-network) to
  set it up on the controller.
- Tailscale (or another private network) on the worker, logged in to the same
  tailnet.
- The `xenia` binary on the worker. Build it there with
  `./scripts/build-release.sh`, or copy `target/release/xenia` from a machine
  with the same OS and CPU.
- Git, the agent CLIs you want this worker to run (`claude`, `codex`), signed in
  as the account that will run the worker, and checkouts under the projects root
  (default `~/projects`) as `<projects root>/<project>/<repository>`.

A bare IP address does not work: the worker verifies the certificate's hostname,
and Tailscale certificates name the MagicDNS host, not the IP. Plain `http://` is
accepted only for a worker on the controller's own machine (`127.0.0.1` or
`localhost`). There is no option to skip certificate checks.

## 1. Pair

On the worker:

```sh
xenia pair controller-mac.example.ts.net:8443
```

A bare host means `https://`. The worker prints:

```
Pairing this computer with https://controller-mac.example.ts.net:8443 as closet-mini.

    Code: 7F3A9C21

In Xenia, open Nodes and approve this computer under Connect a worker
(check that the code there matches).
Waiting for approval (the code expires in 5 minutes)…
```

The node ID comes from the host name (`closet-mini` above) and the display name
is the host name. Override them with `--node-id ID` and `--name NAME`. The node
ID must be unique on the controller.

## 2. Approve it in Xenia

In the Xenia web app or the installed phone app, open **Nodes**. Under **Connect
a worker**, the waiting worker appears within a few seconds with its name, node
ID, platform and code. Choose **Approve**.

The code is shown on the request so you can check it against the worker's
screen if more than one machine is waiting. Names come from the worker, so use
**Reject** on anything you don't recognize.

From a terminal on the controller instead, with the operator token:

```sh
curl -s -X POST -H "Authorization: Bearer $(cat ~/.local/share/xenia/controller-token)" \
  -d '{"code":"7F3A9C21","decision":"approved"}' \
  http://127.0.0.1:8080/api/node-pairing/decide
```

Within a few seconds the worker prints `Paired as closet-mini. Start this worker
with: xenia worker` and exits. It has saved, in `~/.xenia-worker/`:

- `credential`: the worker's secret, owner-only (`0600` in a `0700` directory on
  macOS and Linux). It is never printed, so the pairing output is safe to log.
- `worker.json`: the controller address, node ID and name.

Set `XENIA_WORKER_HOME` to keep these somewhere else.

If the code is rejected or expires, or you press Ctrl-C, nothing is saved; run
`xenia pair` again for a new code. Running `xenia pair` on a machine that is
already paired stops with a message naming the controller and node. To pair it
again, revoke the node in **Nodes**, delete `~/.xenia-worker`, and pair.

## 3. Start the worker

```sh
xenia worker
```

It reads `~/.xenia-worker` and connects. The node turns online in **Nodes**,
where you can change its capacity. Its pending-report database is
`~/.xenia-worker/worker.db`; keep it between restarts.

Optional settings go in the worker's environment:

- `XENIA_PROJECTS_ROOT` (default `~/projects`) and `XENIA_CAPACITY` (default 1).
- Local permissions (`XENIA_ALLOW_PROJECT_CHECKOUT`, `XENIA_ALLOW_SETUP_SCRIPTS`,
  `XENIA_ALLOW_CONTAINERS`, `XENIA_GITHUB_RUNNERS`). The controller cannot raise
  them; see [project environments](project-environments.md).
- `XENIA_STOP_FILE`: create this file to stop the worker cleanly after its active
  jobs finish.

`XENIA_CONTROLLER`, `XENIA_NODE_ID`, `XENIA_WORKER_TOKEN`, `XENIA_CREDENTIAL_FILE`
and `XENIA_WORKER_DB` still override the saved values, for setups that issue
credentials another way.

### Control it from the machine

While it runs, the worker answers on a private local channel (`~/.xenia-worker/control.sock`,
readable only by you; on Windows a loopback port and secret in `control.json`):

```sh
xenia worker status        # node, controller, paused or taking work, runs, allowed projects, queues
xenia worker pause         # runs in progress finish; nothing new starts (kept across restarts)
xenia worker resume
xenia worker rescan        # report the machine inventory again now
xenia worker allow monti   # the first allow starts a list: only listed projects are allowed
xenia worker block monti   # take a project off that list
xenia worker queue monti auto   # this machine's queue for a project: off, on or auto
```

Allowed projects and the other local permissions are saved as `policy` in
`~/.xenia-worker/worker.json` (`allowed_projects`, `allow_project_checkout`,
`allow_setup_scripts`, `allow_containers`, `allow_codex`, `allow_claude`,
`max_workers`); a running worker picks up `allow` and `block` at once, and the
`XENIA_*` variables above still override the file. A paused node shows as paused in
Nodes and its Monti workers wait. A queue set here shows in the controller's Queues
tab as changed "On the machine", and one set there shows here; the last change wins. If two workers share one home, only the first
answers; set `XENIA_WORKER_HOME` per worker.

`xenia worker terminal on|off|end` allows remote terminals on this machine (off by
default), turns them off, or ends the open ones; see [remote terminal](remote-terminal.md).

## 4. Keep it running

On a Mac, `python3 scripts/xenia-host.py install worker` runs the worker as a launch agent
from a release and keeps it updated; see [host updates](host-updates.md). On Windows,
`xenia service install` does the same with Scheduled Tasks; see
[Windows background service](#windows-background-service) below. The recipes below
are for Linux or for running a build of your own.

These are starting
points; they have not been verified on a real machine, so check the worker shows
online after a reboot before relying on one.

**Linux (systemd user service)**, `~/.config/systemd/user/xenia-worker.service`:

```ini
[Unit]
Description=Xenia worker
After=network-online.target

[Service]
Environment=XENIA_STOP_FILE=%h/.xenia-worker/stop
ExecStartPre=/bin/rm -f %h/.xenia-worker/stop
ExecStart=%h/.local/bin/xenia worker
ExecStop=/usr/bin/touch %h/.xenia-worker/stop
TimeoutStopSec=infinity
Restart=on-failure

[Install]
WantedBy=default.target
```

Then `systemctl --user enable --now xenia-worker` and
`loginctl enable-linger "$USER"` so it runs without a login session. Agent CLIs
must find their sign-in and be on the service's `PATH`; add
`Environment=PATH=…` if needed.

**macOS (LaunchAgent)**, `~/Library/LaunchAgents/com.example.xenia-worker.plist`
with `ProgramArguments` of `/path/to/xenia` and `worker`, `PATH` under
`EnvironmentVariables`, and `KeepAlive` set to `true`. Load it with
`launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.example.xenia-worker.plist`.
A LaunchAgent runs only while that user is logged in; on an unattended Mac mini
turn on automatic login, or use the desktop [Xenia Worker app](desktop-workers.md),
which already starts and stops the engine for you.

### Windows background service

On Windows, after pairing (`xenia pair SERVER`, or `xenia worker adopt` from the
Xenia Worker app), run from PowerShell:

```powershell
xenia service install            # copies this engine and starts the worker in the background
xenia service status
xenia service update --check     # is a newer release available?
xenia service update [--retry]   # what the hourly updater task runs
xenia service uninstall          # removes the tasks; releases, settings and data stay
```

It needs no administrator rights. `install` copies the running engine to
`%LOCALAPPDATA%\Xenia\worker-service\releases\<version>\xenia.exe` and creates two
Scheduled Tasks for the signed-in user, both run through `conhost.exe --headless` so no
console window appears: **Xenia Worker** starts at sign-in and restarts after a failure,
and **Xenia Worker Updater** checks GitHub releases hourly. Because tasks do not inherit
a terminal's environment, `install` records the stop file and, if `XENIA_PROJECTS_ROOT`
is set, the projects root in `worker.json` (`stop_file`, `projects_root`); without one the
worker uses `%USERPROFILE%\projects`. It also saves the effective local policy (worker.json `policy`, including any `XENIA_ALLOWED_PROJECTS`, `XENIA_ALLOW_*` or `XENIA_CAPACITY` set in that terminal), so the service never runs with fewer limits than the worker you ran by hand. The tasks always use the default folders, so `install` refuses while `XENIA_WORKER_HOME` or `XENIA_SERVICE_HOME` is set.

An update waits while a job is running, checks the download against the release's
`SHA256SUMS`, drains the worker through its stop file, switches the task to the new engine
and waits up to two minutes for it to answer on the control channel with the new version.
If it does not, the worker goes back to the previous engine and that version is skipped
until `xenia service update --retry`. `state.json` in the service folder records the
current, previous and skipped versions and the last run.

Not yet verified on a Windows machine: CI checks that Task Scheduler accepts both task
definitions and runs the update logic against fakes; a real sign-in start, a restart
after a crash and an update between two published Windows releases still need checking.
Releases before the first one with an `x86_64-pc-windows-msvc` archive cannot be
updated to, so install from that release or later.

## Security notes

- `~/.xenia-worker/credential` is the worker's identity. Anyone who reads it can
  claim work as that node. Keep it owned by the worker account, out of backups
  others can read, and never commit it. On Windows it uses the user profile's
  default permissions.
- Revoking the node in **Nodes** invalidates it immediately. Delete
  `~/.xenia-worker` afterwards.
- Pairing and the worker connect out to the controller. The worker opens no
  inbound port.
- The pairing request endpoint needs no login, so only expose the controller on a
  private network such as your tailnet. Codes expire after five minutes, and at
  most 32 can be waiting at once.
