# Development verification

Always-on lifecycle coverage is in `python3 tests/always_on.py`, with synthetic
agents and disposable repositories. `tests/agents_ui.cjs` is included in the
Chromium/WebKit matrix at 320 and 1440 pixels. See [always-on agents](always-on-agents.md)
for protocol guarantees, limits, deployment and recovery semantics.

User installations need the Rust binary and the selected agent CLIs, not Node.js
or browser-test dependencies. The checks below are for contributors and release
verification. Run them from the source repository with disposable fixtures.

## Controller and worker checks

```sh
cargo fmt --check
cargo test --locked
cargo build --locked
python3 tests/e2e.py
python3 tests/approval_api.py
python3 tests/job_messages_e2e.py   # steer, queue and interrupt through both adapters
python3 tests/history_api.py
python3 tests/node_metrics_api.py
python3 tests/github_runners_api.py
python3 tests/monti_link_api.py
python3 tests/run_controller.py
python3 tests/worker_agents_api.py
python3 tests/learned_skills_e2e.py   # propose, approve, install for both runners, refine, retire
python3 tests/pairing_api.py
python3 tests/cors_api.py
python3 tests/node_pairing.py
python3 tests/worker_transport.py
python3 tests/project_assignment_api.py
python3 tests/project_environments.py
python3 tests/xenia_host.py   # release updater with fake launchd and releases
```

The integration tests start temporary controllers and synthetic runners. They do
not require an authenticated provider or submit model requests. Native Windows
launcher checks are separate: run `python tests/windows_runner.py` on Windows
after building the debug engine. Windows installation rollback checks use
`powershell -NoProfile -File tests/windows_install.ps1`. The latter mocks
publication failures and, on Windows, additionally checks a real temporary shortcut.

## Mobile and desktop browser checks

Install Node.js 20 or newer and use the checked-in npm lockfile. Playwright is
pinned as a development dependency; browser downloads happen only during setup.

```sh
cargo build --locked
npm ci
npx playwright install chromium webkit
npm run test:browser
XENIA_TEST_BROWSER=webkit npm run test:browser
```

On Linux, use `npx playwright install --with-deps chromium webkit` when the host
needs browser system libraries. In PowerShell, select WebKit with
`$env:XENIA_TEST_BROWSER = 'webkit'` before `npm run test:browser`, then remove that
environment variable to return to Chromium. Browser availability depends on the
host platform; use the supported download reported by Playwright.

Each suite runs approval and question interactions at 390 and 320 pixels,
mobile/desktop sign-out and stale-response checks, one-use device pairing,
camera decoding and cleanup, history navigation at 320 and 1440 pixels, and independent job/worktree states
at both widths, including queued/running icon and color distinctions, text
contrast and reduced-motion behavior.
Network fault-injection checks disable service workers so request interception
is deterministic in both engines. A separate case keeps service workers enabled
and verifies installation assets and offline shell loading on a trustworthy
loopback origin; it makes no TLS claim. Fixtures use temporary databases and synthetic credentials, not your running
controller or real projects. The camera test substitutes a canvas video stream;
it never requests access to real camera hardware. No external QR service or
model provider is contacted by these tests.

The test runner stops on failure, has a three-minute timeout per case, and
terminates its test process group on Unix during cancellation or timeout. Each
individual test also closes its browser and controller in its cleanup path.
The GitHub Actions browser matrix runs the same commands separately for Chromium
and WebKit on Ubuntu. Local success does not establish that a hosted CI run has
passed; record that run separately when available.

WebKit browser checks provide Safari-engine evidence. They do not verify iPhone
camera permissions, Home Screen storage isolation, VPN connectivity, installation,
or mobile process suspension. Complete those steps on a real device using the
[installation guide](installation.md). Cross-compiling the WPF app similarly does
not replace the native Windows checks in the [desktop guide](desktop-workers.md).
Keep screenshots and logs containing real hostnames or project data outside the
public repository.

The camera test uses real canvas streams and QR decoding. On headless Linux
WebKit it supplies deterministic video frames because native canvas-stream
playback can remain pending. Set `XENIA_TEST_SYNTHETIC_VIDEO=1` to exercise that
fixture on another host. This does not validate an actual camera or replace
installed-phone testing. Database fixtures explicitly close SQLite connections
after committing so Windows can remove temporary database files.

Real container fixtures require an already-running Docker engine and Compose.
Run `XENIA_TEST_DOCKER=1 python3 tests/project_environments.py`; when system temp
is not mounted into the engine, set `XENIA_TEST_ROOT` to an already-shared writable
directory. The test removes its own containers and fixture image. It does not
change engine mounts, start Docker or install a runtime.

## UI design contracts

Run `npm run ui:install` once with Go 1.27+, then `npm run ui:check`.
After editing tokens, screen references or rulings, run `npm run ui:generate`
and review generated changes before checking. CI checks formatting, strict lint,
generated drift, contrast and the Gantry gate independently of browser behavior.
See [UI-Jig workflow and platform boundaries](ui-jig.md).

`npm run ui:fidelity` (after `cargo build`) captures the node pages from a demo
controller and fails one that drifts from its comp past its accepted baseline.
Verified 2026-12-08 in a Linux container on Airframe 0.17.0, Starboard 0.5.0 and
Gantry 0.11.0: Node inventory measured 0.474 and Node queues 0.535 (baselines 0.51
and 0.57); `ui:check` reported 0 errors. Not verified: CI's own scores (font rendering
may differ), WebKit (the check runs on Chromium only), and native screens, which have
no capture harness and are excused under `evidence.uncaptured`.
