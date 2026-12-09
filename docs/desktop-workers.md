# Desktop workers

Xenia's worker engine can be controlled through native desktop applications on macOS and Windows. The app connects the worker directly to the controller over HTTPS. An optional legacy SSH tunnel remains available. **Stop worker** stops accepting new work and waits for active jobs to finish; the app stays open while it drains. Cancel an individual job in the web interface if it needs to stop sooner. Pending reports remain in the worker database for the next start if the controller is unavailable.

These applications are early builds. The macOS app has been built and tested with a synthetic local controller, including connection and start/stop controls. A staged release bundle was built, replaced, and ad-hoc signature-verified in a disposable checkout; its bundled engine passed synthetic Codex and Claude control integration tests. The Windows WPF application has been cross-built, but the Windows engine, SSH integration, installation, and runtime have not yet been tested on a Windows machine. The macOS build is ad-hoc signed but not Developer ID signed or notarized; the Windows package is unsigned, and there is no automatic updater or operating-system service. Do not treat these as release-ready installers.

## Prerequisites on each worker

1. Install Git, Rust/Cargo, and at least one of Codex CLI or Claude Code; authenticate the runner as the worker user. Confirm that `git`, `codex`, and/or `claude` work in a terminal. Runner credentials stay on the worker.
2. Prepare Git checkouts at `<projects root>/<project>/<repository>`, each with a commit. Use disposable projects until the remaining recovery and security work is complete.
3. Enter a unique **Node ID**, node name, projects directory and capacity in the desktop app. Set **Controller URL** to the controller's HTTPS origin, for example `https://controller.example.ts.net:8443`. Connect the computer to the same private network/VPN first.
4. Select **Request access**. In the controller web app's **Nodes** view, the worker appears under **Connect a worker** with the eight-character code it shows; choose **Approve**. Names and platforms are self-reported; approve only a request you initiated. Requests expire after five minutes. No credential needs to be copied.
5. Wait for the desktop app to confirm the credential was saved in Keychain or Windows Credential Manager, then select **Start worker**. Confirm the worker is online in **Nodes**. Existing node IDs cannot be overwritten; revoke an old credential only after stopping and inspecting its worker. Cancellation and expiry do not erase an existing enrollment.

The worker generates a random credential locally, sends its digest in the request,
and activates it by proving possession after approval. The HTTPS server certificate
and hostname are verified. Redirects are refused. The HTTP controller remains on
loopback behind your HTTPS proxy; do not expose its raw port. See the
[node enrollment protocol](node-enrollment.md) for lifecycle and limits.

### Local permissions and project assignment

The desktop app owns the machine’s runner permissions, project allowlist,
automatic checkout/setup/Docker permissions and hard concurrency ceiling. The
controller displays these read-only and can lower capacity. Stop and restart the
worker to apply local changes. Automatic checkout, setup scripts and Docker are
disabled by default. See [project environments](project-environments.md) before
assigning a managed project. Existing manual checkouts remain supported.

### Optional legacy SSH connections

Leave **Controller URL** blank to use the original local-port settings. For a
remote SSH tunnel, configure the OpenSSH client, verify the host key and set up
noninteractive key-based login separately. The app uses `BatchMode=yes` and cannot
answer password, passphrase or host-trust prompts. **Controller URL** takes
precedence over these settings; SSH and Remote Login are not required for HTTPS.

### Prepare a Mac controller for legacy SSH

The HTTPS address used by the phone and the SSH endpoint used by a worker are
separate services. A working phone login does not prove SSH is available.
On a Mac controller, enable **System Settings → General → Sharing → Remote Login**
and allow access for the intended account. This enables remote SSH access; the
operator should make that system-settings change directly. See
[Apple's Remote Login guide](https://support.apple.com/en-au/guide/mac-help/mchlp1066/mac).
Keep the connection on the intended private network or VPN.

From Windows PowerShell, first check the chosen SSH endpoint, replacing this
example hostname and port with your configuration:

```powershell
Test-NetConnection -ComputerName controller.example.ts.net -Port 22
```

If `TcpTestSucceeded` is false, resolve the listener, private-network connection,
and firewall before starting the worker. Configure key-based SSH and verify the
server's host-key fingerprint separately; the controller's public Ed25519 host-key
fingerprint can be displayed on the Mac with
`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`. Then verify that the Windows
client can connect without an interactive prompt:

```powershell
ssh -o BatchMode=yes controller-alias exit
```

Here `controller-alias` is your SSH client configuration entry, including the Mac
account, hostname, identity and a custom SSH port if applicable. Use that alias in
**SSH host** in Xenia Worker. Set **Controller port on SSH host** to the actual
loopback HTTP controller port, and **Local controller port** to a free port on
Windows. These are HTTP tunnel ports, separate from the SSH server's port. A
passphrase-protected key must already be unlocked in an SSH agent that the
Windows app can use. SSH server policy must permit the required local forwarding.

The app displays **Running** when the worker process is running; check the controller's Nodes page to confirm that the node is actually online. Startup and connection errors are written to the worker log. Release scripts remap common local build paths; the macOS script also strips debug metadata and checks its executables for the builder's home and source paths. Review artifacts before public distribution. The equivalent Windows path-remapping and packaging still need verification on Windows.

If an SSH tunnel exits, the desktop app reports the disconnect and retries with increasing delays, including while the worker is stopping and delivering queued reports. SSH keepalives help detect a stalled connection. The worker continues running while disconnected and persists reports for delivery after reconnection; an offline worker cannot receive cancellation requests. Reconnection does not undo lease takeover or automatically resolve work marked unknown. The macOS retry behavior has been exercised with fake processes; Windows runtime verification remains outstanding.

Both desktop apps have separate **Interactive Codex approvals** and **Interactive Claude questions and approvals** settings. They are off by default and take effect when the worker next starts. These transports are experimental: test only with disposable repositories, and review [their current limitations](approval-protocol.md) before enabling them. The Claude Bash approval display cannot determine the shell's current directory. Native Windows behavior has not yet been verified.

## macOS

1. Install the Xcode command-line tools and Rust. From the source repository on the Mac, run:

   ```sh
   ./scripts/build-macos-app.sh
   ```

2. The app is `dist/XeniaWorker.app`. Move or copy it to a user-controlled Applications folder if desired, taking care not to overwrite an existing installation. The build is ad-hoc signed but not Developer ID signed or notarized; distribution signing and Gatekeeper-ready packaging are not yet provided.
3. Open **Xenia Worker**. Enter the enrolled **Node ID**, a display name, projects directory, and credential. The credential is saved in macOS Keychain; other settings are stored in user preferences. The bundled engine stores its database and log in `~/Library/Application Support/XeniaWorker/`.
4. For a controller on the same Mac, leave **SSH host** blank and use local controller port `8080`. For a remote controller, use its HTTPS URL and the request/approval flow above. The port settings apply only when Controller URL is blank.
5. If the agent executable is outside the usual user and Homebrew paths, put its directory in **Additional runner PATH**. Select **Start worker**. The menu-bar item also provides start and stop controls once configuration is saved. Select **Stop worker** and wait for the status to become stopped before quitting.

6. To keep the worker running when the app quits, stop it, open the menu bar panel and select **Install background worker**. The app hands its pairing and local permissions to `~/.xenia-worker` (`xenia-engine worker adopt`, the same node, no new approval), then its bundled `xenia-host.py` installs the latest release as the `org.xenia.host.worker` launch agent with the hourly updater. It needs the controller's HTTPS address (an SSH tunnel only lives as long as the app) and `/usr/bin/python3` from the command-line tools. Afterwards the panel shows the installed version and **Check for updates**; local permissions change with `xenia worker allow` and `block` (docs/headless-workers.md).

Both the app build script and `./script/build_and_run.sh --verify` refuse to rebuild while a Xenia Worker process is running or if they cannot check its status. The build stages and signs a replacement before publishing it; if publishing fails it attempts to restore the previous bundle. Stop active work and quit the worker before rebuilding.

For local development, `XENIA_SIGNING_IDENTITY` can select an existing code-signing identity when running the macOS build script. Keep that value in your local environment, outside the repository. Consistently signing updates with the same trusted identity and bundle identifier can preserve Keychain recognition; changing from ad-hoc signing may require another approval. A modified executable cannot reuse its previous signature. The default remains ad-hoc signing, and this option does not notarize the app or guarantee Gatekeeper acceptance.

## Windows

1. Transfer a copy of the source tree to Windows over a trusted channel. From the controller source tree, `./scripts/make-source-archive.sh` creates `dist/xenia-source.tar.gz` without build output, databases, or the Git directory. Extract it on Windows. Install Git for Windows, Rust using the Windows MSVC toolchain, Visual Studio C++ Build Tools, the .NET 8 SDK, and the desired agent CLI(s). OpenSSH Client is needed only if you choose legacy SSH tunneling. Verify the setup in PowerShell.
2. From the source repository in PowerShell, build and install the x64 app:

   ```powershell
   .\scripts\build-windows-app.ps1
   .\scripts\install-windows-app.ps1
   ```

   The build creates `dist\windows-worker`; the installer copies it to the current user's Local AppData Programs folder and creates a Start-menu shortcut. It does not require administrator rights. The installer stages and SHA-256 verifies the package before replacing that destination. Stop active work and quit the app before updating; the installer refuses a running app or engine. New app versions and the installer share an exclusive lock, which also prevents opening two desktop instances against the same worker database. A failure attempts to restore the prior app and shortcut; if recovery itself fails, the error identifies the retained backup path. Successful upgrades retain the previous app and shortcut for manual rollback. The current script targets `win-x64` and is not tested on Windows ARM. The package is unsigned.
   To exercise the native Windows command launcher with a disposable fake runner, install Python 3 and run `cargo build` followed by `python tests\windows_runner.py`. This checks prompt delivery and follow-ups without consuming agent credits; it does not replace a test with the installed Codex or Claude CLI.
3. Open **Xenia Worker** from Start. Enter a unique node ID, display name, projects root such as `C:\Users\<user>\projects`, capacity and controller HTTPS URL; then request access and approve it in Nodes. The credential is saved in Windows Credential Manager. Settings, worker database, and `worker.log` are in `%LOCALAPPDATA%\XeniaWorker`.
4. For a controller on another machine, use the HTTPS URL. No SSH server, SSH keys, Windows inbound port or Mac Remote Login is needed. Existing manual worker credentials remain supported for local/headless diagnostics.
5. Select **Start worker**, then check Nodes in the web app. The app lives in the notification area: closing the settings window only hides it. Left-click the Xenia icon for the flyout (node, state, Pause or Resume, Rescan, Open controller, one Off / On / Auto control per project, Settings and Quit); right-click it for Pause, Open controller, Settings and Quit. **Quit** stops a worker the app started after its active jobs finish; a background worker keeps running. Once configured, the app opens straight to the notification area. To keep the worker running when the app is closed, stop the app's worker and choose **Install background worker** in the flyout: the app hands its pairing and permissions to `xenia worker adopt`, then `xenia service install` runs it from Task Scheduler at sign-in and updates it hourly (see [headless workers](headless-workers.md#windows-background-service)). The flyout then shows the installed version and **Check for updates**, and hides **Start worker**.

To verify installation behavior without running a real agent, run
`powershell -NoProfile -File tests\windows_install.ps1` from the source tree.
The test uses temporary directories and simulated failure points; on Windows it
also creates and inspects a real temporary Start-menu-format shortcut. Portable
PowerShell tests on macOS validate filesystem rollback logic, not Windows file
locking, WPF startup, Credential Manager, or the target machine's installation.

Upgrades leave previous application directories named `.xenia-previous-<id>`
beside the installed app, and previous shortcut files with the same prefix beside
the Start-menu shortcut. These contain program files, not worker settings. Keep
them until the new app has connected and completed a task. For a manual rollback,
quit the app, move the current application directory aside, and move the chosen
previous directory back to `%LOCALAPPDATA%\Programs\XeniaWorker`. The normal
shortcut still points to that location. Restore the matching previous `.lnk` if
the shortcut is missing or damaged. Do not change `%LOCALAPPDATA%\XeniaWorker`,
which holds settings and the worker database. Retained application backups consume
disk space; remove old versions manually after verifying the replacement. Never
delete `desktop.lock` to bypass a running app: close the app or installer instead.

The Windows worker uses a Windows job object for process-tree cancellation. A small helper waits for job assignment before starting the runner, so the runner's normal child processes inherit the job. Prompts are sent over standard input rather than passed through the command line, including when an installed runner uses a `.cmd` launcher. Its behavior with installed agent versions, Windows job policies, and shell-script launchers must be verified on the target machine before production use.

## Recovery and security

If the app or computer is killed instead of stopped normally, an agent may outlive its supervisor on some platforms. The controller holds the node lease for up to 30 seconds after the last heartbeat; after takeover it marks active work uncertain and prevents the previous instance from claiming more work. Inspect and stop any surviving processes before resolving the job or starting follow-up work. Avoid running two worker instances with the same node ID or database: the lease protects claims, but it does not stop an already running agent. The database is bound to the configured node ID. To change identities, first stop the worker and ensure its pending reports have reached the controller, then retain the old database as a backup and configure a separate database for the new node. The desktop apps use a fixed database location, so move the old database and its SQLite WAL and shared-memory files together before starting the new identity; do not move them while the worker is running.

Both apps place the worker credential in the child process environment while it runs. Protect the operating-system account and logs. HTTPS encrypts direct cross-machine connections; optional SSH encrypts legacy tunnels. Local processes on either endpoint remain trusted. The controller is single-user and its browser token gives full operator access. See [installation and usage](installation.md) for the controller, HTTPS proxy example, detailed limitations, and backup guidance.
