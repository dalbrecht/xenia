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
3. The browser's device credential came from **Sign in with Tailscale** as that same login (a
   device paired by QR code does not count, since the controller token can mint one), no
   longer ago than the **terminal sign-in limit**: 30 days by default, settable from 1 hour to
   90 days, or no limit. Device credentials themselves expire after 30 days, so a limit above
   that changes nothing. Changing the limit needs the same proof, and who changed it last is
   kept. A sign-in that is too old just needs a fresh Tailscale sign-in.

Only the browser that opened a session can read or type in it; any signed-in browser can end it.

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
| `/api/terminal/status` | `{node_id}` | `allowed_on_machine`, `worker_connected`, `access {ok, reason, message}`, `sign_in_limit`, `sign_in_limit_changed {by, at}`, `open`, `log` |
| `/api/terminal/open` | `{node_id, cols?, rows?}` | `{id}` |
| `/api/terminal/write` | `{id, data?, cols?, rows?}` | `{ok}` |
| `/api/terminal/read` | `{id, after}` | waits up to 20 s: `{data, next, ended, dropped}` |
| `/api/terminal/end` | `{id}` | `{ok}` |
| `/api/terminal/settings` | `{max_sign_in_age: seconds or null}` | `{sign_in_limit}` |

`status` needs only a signed-in browser, so the page can explain a refusal. Refusals carry a
`reason` (`terminal_needs_tailscale`, `terminal_needs_tailscale_sign_in`,
`terminal_sign_in_too_old`, `terminal_not_allowed_on_machine`, `terminal_worker_offline`,
`terminal_limit`, `terminal_not_found`, and `terminal_busy` (429: over 1 MB of typed input is
waiting for the worker)) and a message that says what to do.

Worker (its own credential): `/api/worker/terminal/poll {node_id, after}` waits up to 20 s for
`open`, `input`, `resize` and `end` events; `/api/worker/terminal/output {node_id, id, data,
exited}` sends what the shell printed.

## Verified

`python3 tests/remote_terminal.py` runs a real controller, worker and shell on Linux, macOS and
Windows CI; `tests/node_terminal_ui.cjs` opens, types in and ends a session from the node page's
Terminal tab in Chromium and WebKit at phone and desktop widths. Not yet verified: a session
through a real `tailscale serve`, and the ring and banner in the Mac and Windows apps (CI compiles
them; nobody has looked at them on a real desktop yet).

## Security review (2026-12-09)

Required by the [worker presence spec](worker-presence-spec.md) before the terminal is turned on
anywhere. Reviewed: authentication, Tailscale identity, session isolation, input and output,
limits and the audit log, on the controller (`src/remote_terminal.rs`), the worker
(`src/terminal_worker.rs`) and the page (`web/terminal.js`).

Holds as designed:

- **Identity headers cannot be spoofed from the network.** The controller only binds loopback,
  and `tailscale serve` removes any `Tailscale-User-*` header a client sends before adding its
  own; Funnel and tagged devices get none. The controller token alone is refused.
- **The machine decides.** The worker refuses `open` unless its own `allow_terminal` is on,
  checked again under the lock that turning it off takes; the controller cannot turn it on.
- **The shell never sees the worker's credential** (`XENIA_*` removed), runs as the worker
  user, and output reaches the page only through xterm.js, never as HTML.
- **Bounded:** two sessions per machine, 64 KB per keystroke batch, 512 KB per output chunk,
  256 KB of held output, 4096 queued events, 30-minute idle, two-minute browser and one-minute
  worker timeouts. Unauthenticated requests are refused before any long poll.
- **Audit is metadata only** and a failed audit write never breaks the session.

Fixed in this review:

- A QR-paired device counted as a Tailscale sign-in, and a credential issued to one allowed
  login worked for another. Device credentials now record their Tailscale login; only those
  count, and only for that login. Devices signed in before this change need one fresh sign-in.
- Any signed-in browser could read or type in another browser's session given its id (the
  status call lists ids). Sessions are now bound to the device that opened them.
- A worker slow to collect input let the controller queue up to 256 MB per machine; typed
  input waiting is now capped at 1 MB (`terminal_busy`).
- The page had no content security policy or framing protection: one injected script in
  rendered agent output could read the device credential, and another site could frame the
  Terminal tab. The page now runs only its own scripts and cannot be framed.
- Changing the sign-in limit was not recorded; who and when is now kept.

Accepted risks:

- **Anything running on the controller host can act as you.** Loopback is the trust boundary:
  any local process or OS user on the controller host can send the Tailscale header and mint
  a device credential. Same-user code can already read the controller token and run agent work
  on every worker, so this mostly matters for other OS users, CI runners or agents running as
  another user on that host. Keep the controller host single-user and run no untrusted jobs on it.
- **A shell is the worker user.** It can read that user's files, keys and agent credentials.
  Allow terminals only on machines where that user is fine to expose to the controller.
- **Background programs can outlive a session**: ending a session stops its shell, and
  programs started with `nohup` or as daemons keep running, as in any SSH session.
- **The device credential lives in the browser's local storage** for 30 days; signing out
  revokes it, and Pair phone > Paired devices revokes any device.

