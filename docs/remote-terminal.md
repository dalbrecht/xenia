# Remote terminal

The controller can open a shell on a worker machine, relayed through the controller. Nothing
listens on the worker: it connects out, like it does for work.

## Turning it on

Remote terminals are off on every machine until its owner allows them, on that machine:

```sh
xenia worker terminal on     # allow; saved as worker.json policy.allow_terminal
xenia worker terminal off    # stop allowing; open sessions end
xenia worker terminal end    # end the sessions open now
xenia worker status          # "Terminal: allowed, 1 open"
```

`XENIA_ALLOW_TERMINAL=1` does the same for one run. The controller cannot turn it on.

In the Mac and Windows worker apps it is **Allow remote terminal** under Settings > Local
permissions, off by default; installing the background worker saves it into the worker's policy.
While a session is open the menu bar or tray icon gets an orange ring and the panel shows
"Remote terminal open" with **End**, which ends every session on that machine.

## Who can open one

A browser can open a terminal only when all of these hold:

1. The machine allows it, and its worker is connected.
2. The request came through `tailscale serve` with a login listed in `XENIA_TAILSCALE_LOGINS`
   (see [installation](installation.md#existing-tailscale-network)). The controller token alone is refused, even
   on the tailnet, because it has no sign-in time.
3. The browser signed in with Tailscale no longer ago than the **terminal sign-in limit**:
   30 days by default, settable from 1 hour to 90 days, or no limit, for long trips away.
   Changing the limit needs the same proof. A sign-in that is too old just needs a fresh
   Tailscale sign-in.

At most two sessions run per machine. A session ends after 30 minutes with no input or output,
when the browser stops reading for two minutes, when the worker stops connecting for one, from
the browser, or from the machine.

## What runs

The worker user's login shell (PowerShell on Windows) in a pseudo-terminal, in their home
folder, as that user: it can do whatever that user can. The shell does not inherit the worker's
`XENIA_*` settings, so the worker credential never reaches it; it gets `TERM=xterm-256color`
and `XENIA_REMOTE_TERMINAL=1`.

## What is recorded

The controller keeps who opened each session (the Tailscale login), on which machine, when it
started and ended, and why it ended (`ended_in_browser`, `exited`, `idle`, `browser_closed`,
`worker_offline`). It never stores what was typed or shown; it holds the last 256 KB of output
in memory only while the session is open, so a reconnecting page can catch up.

## API

Browser (device credential from a Tailscale sign-in, through `tailscale serve`), all `POST`:

| Path | Body | Reply |
|---|---|---|
| `/api/terminal/status` | `{node_id}` | `allowed_on_machine`, `worker_connected`, `access {ok, reason, message}`, `sign_in_limit`, `open`, `log` |
| `/api/terminal/open` | `{node_id, cols?, rows?}` | `{id}` |
| `/api/terminal/write` | `{id, data?, cols?, rows?}` | `{ok}` |
| `/api/terminal/read` | `{id, after}` | waits up to 20 s: `{data, next, ended, dropped}` |
| `/api/terminal/end` | `{id}` | `{ok}` |
| `/api/terminal/settings` | `{max_sign_in_age: seconds or null}` | `{sign_in_limit}` |

`status` needs only a signed-in browser, so the page can explain a refusal. Refusals carry a
`reason` (`terminal_needs_tailscale`, `terminal_needs_tailscale_sign_in`,
`terminal_sign_in_too_old`, `terminal_not_allowed_on_machine`, `terminal_worker_offline`,
`terminal_limit`, `terminal_not_found`) and a message that says what to do.

Worker (its own credential): `/api/worker/terminal/poll {node_id, after}` waits up to 20 s for
`open`, `input`, `resize` and `end` events; `/api/worker/terminal/output {node_id, id, data,
exited}` sends what the shell printed.

## Verified

`python3 tests/remote_terminal.py` runs a real controller, worker and shell on Linux, macOS and
Windows CI; `tests/node_terminal_ui.cjs` opens, types in and ends a session from the node page's
Terminal tab in Chromium and WebKit at phone and desktop widths. Not yet verified: a session
through a real `tailscale serve`, and the ring and banner in the Mac and Windows apps (CI compiles
them; nobody has looked at them on a real desktop yet).
