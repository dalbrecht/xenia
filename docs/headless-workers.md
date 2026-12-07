# Headless workers

A headless worker is a computer with no Xenia desktop app: a server, a Mac mini
in a closet, a Linux box reached over SSH. It joins a controller with the same
request-and-approve flow the desktop apps use. The worker asks for access, you
compare a short code and approve it from the web app or your phone, and the worker
keeps its own credential in a private file. You never copy a secret between
machines.

The [node enrollment protocol](node-enrollment.md) describes what the controller
stores and checks. This page is the operator recipe.

## What you need

- The controller running and reachable from the worker over **HTTPS** with a
  certificate from a public CA. A Tailscale Serve name such as
  `https://controller-mac.example.ts.net:8443` works; see
  [Existing Tailscale network](installation.md#existing-tailscale-network) to
  set it up on the controller.
- Tailscale (or another private network) on the worker, logged in to the same
  tailnet. Check with `curl -sI https://controller-mac.example.ts.net:8443/`.
- The `xenia` binary on the worker. Build it there with
  `./scripts/build-release.sh`, or copy `target/release/xenia` from a machine
  with the same OS and CPU.
- Git, the agent CLIs you want this worker to run (`claude`, `codex`), signed in
  as the account that will run the worker, and checkouts under the projects root
  as `<projects root>/<project>/<repository>`.

A bare IP address such as `https://100.101.102.103:8443` does not work: the
worker verifies the certificate's hostname, and Tailscale certificates name the
MagicDNS host, not the IP. Plain `http://` is accepted only for a worker on the
controller's own machine (`127.0.0.1` or `localhost`). There is no option to skip
certificate checks.

## 1. Request access from the worker

Pick a node ID that is unique on this controller (letters, digits, `-`, `_`,
`.`), and a private place for the credential file. The directory must exist; the
file must not.

```sh
mkdir -p ~/.local/share/xenia-worker && chmod 700 ~/.local/share/xenia-worker
export XENIA_CONTROLLER=https://controller-mac.example.ts.net:8443
export XENIA_NODE_ID=closet-mini
export XENIA_NODE_NAME='Closet mini'
export XENIA_CREDENTIAL_FILE=~/.local/share/xenia-worker/credential
xenia pair
```

`xenia pair` prints the request as one JSON line on stdout and a hint on stderr:

```
Approve node closet-mini with code 7F3A9C21 in Xenia Nodes within 5 minutes. Waiting…
```

Leave it running. The request lasts five minutes.

## 2. Approve it

In the Xenia web app or the installed phone app, open **Nodes**. The request shows
the node ID, name, platform and code. Check the code matches what the worker
printed, then approve it. Names and platform strings are labels the worker chose;
the code is what ties the request to the machine in front of you.

From a terminal on the controller instead, with the operator token:

```sh
TOKEN=$(cat ~/.local/share/xenia/controller-token)
curl -s -X POST -H "Authorization: Bearer $TOKEN" -d '{}' \
  http://127.0.0.1:8080/api/node-pairing/list
curl -s -X POST -H "Authorization: Bearer $TOKEN" \
  -d '{"id":"<request id>","code":"7F3A9C21","decision":"approved"}' \
  http://127.0.0.1:8080/api/node-pairing/decide
```

Within a few seconds `xenia pair` writes the credential to the file, owner-only
(`0600` on macOS and Linux), prints
`{"state":"completed","node_id":"closet-mini","credential_file":"…"}` and exits.
With `XENIA_CREDENTIAL_FILE` set, the credential never appears on stdout or
stderr, so the output is safe to log.

If the request is rejected, expires or you press Ctrl-C, the file is removed and
you can run `xenia pair` again. If the file already exists, `xenia pair` refuses
to start: either the worker is already paired (go to step 3), or revoke the node
in **Nodes**, delete the file, and pair again.

## 3. Start the worker

Use the same controller, node ID and credential file. `xenia worker` reads the
file when `XENIA_WORKER_TOKEN` is not set, and refuses a file other users can
read.

```sh
export XENIA_CONTROLLER=https://controller-mac.example.ts.net:8443
export XENIA_NODE_ID=closet-mini
export XENIA_NODE_NAME='Closet mini'
export XENIA_CREDENTIAL_FILE=~/.local/share/xenia-worker/credential
export XENIA_WORKER_DB=~/.local/share/xenia-worker/worker.db
export XENIA_PROJECTS_ROOT=~/projects
export XENIA_CAPACITY=1
xenia worker
```

The node turns online in **Nodes**. Change its capacity there. Local permissions
(`XENIA_ALLOW_PROJECT_CHECKOUT`, `XENIA_ALLOW_SETUP_SCRIPTS`,
`XENIA_ALLOW_CONTAINERS`, `XENIA_GITHUB_RUNNERS`) are set in the worker's own
environment and cannot be raised from the controller; see
[project environments](project-environments.md). Keep `XENIA_WORKER_DB` between
restarts: it holds reports that have not reached the controller yet.

To stop the worker cleanly, set `XENIA_STOP_FILE` to a path before starting and
create that file; the worker finishes active jobs and exits.

## 4. Keep it running

Xenia does not install a service for headless workers yet. These are starting
points; they have not been verified on a real machine, so check the worker shows
online after a reboot before relying on one.

**Linux (systemd user service)** — `~/.config/systemd/user/xenia-worker.service`:

```ini
[Unit]
Description=Xenia worker
After=network-online.target

[Service]
Environment=XENIA_CONTROLLER=https://controller-mac.example.ts.net:8443
Environment=XENIA_NODE_ID=closet-mini
Environment=XENIA_CREDENTIAL_FILE=%h/.local/share/xenia-worker/credential
Environment=XENIA_WORKER_DB=%h/.local/share/xenia-worker/worker.db
Environment=XENIA_PROJECTS_ROOT=%h/projects
Environment=XENIA_STOP_FILE=%h/.local/share/xenia-worker/stop
ExecStartPre=/bin/rm -f %h/.local/share/xenia-worker/stop
ExecStart=%h/.local/bin/xenia worker
ExecStop=/usr/bin/touch %h/.local/share/xenia-worker/stop
TimeoutStopSec=infinity
Restart=on-failure

[Install]
WantedBy=default.target
```

Then `systemctl --user enable --now xenia-worker` and
`loginctl enable-linger "$USER"` so it runs without a login session. Agent CLIs
must find their sign-in and be on the service's `PATH`; add
`Environment=PATH=…` if needed.

**macOS (LaunchAgent)** — `~/Library/LaunchAgents/com.example.xenia-worker.plist`
with `ProgramArguments` of `/path/to/xenia` and `worker`, the same variables under
`EnvironmentVariables` (absolute paths; launchd does not expand `~`), and
`KeepAlive` set to `true`. Load it with
`launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.example.xenia-worker.plist`.
A LaunchAgent runs only while that user is logged in; on an unattended Mac mini
turn on automatic login, or use the desktop [Xenia Worker app](desktop-workers.md),
which already starts and stops the engine for you.

## Security notes

- The credential file is the worker's identity. Anyone who reads it can claim
  work as that node. Keep it in a `0700` directory owned by the worker account,
  out of backups that others can read, and never commit it.
- Revoking the node in **Nodes** invalidates the file immediately. Delete the
  file afterwards.
- Pairing and the worker connect out to the controller. The worker opens no
  inbound port.
- The pairing request endpoint needs no login, so only expose the controller on a
  private network such as your tailnet.
