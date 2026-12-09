//! `xenia service install|update|status|uninstall`: the background worker service on Windows.
//!
//! The macOS service is `scripts/xenia-host.py` (launchd); this is its Windows counterpart, in the
//! engine so it needs no Python. Two Scheduled Tasks for the signed-in user run without a console
//! window (`conhost.exe --headless`): "Xenia Worker" at sign-in, restarted on failure, and
//! "Xenia Worker Updater" hourly. Releases live in `%LOCALAPPDATA%\Xenia\worker-service\releases\
//! <version>\xenia.exe`; `state.json` names the current and previous version and any version that
//! failed to start here.
//!
//! An update waits until the worker is idle, verifies the download against the release's
//! SHA256SUMS, drains the worker through its stop file, switches the task to the new engine and
//! checks that it answers on the control channel with the new version within a minute; if not,
//! it goes back to the previous engine and skips that version until `update --retry`.
//!
//! Everything here except the `Tasks`, `Releases` and `Worker` boundaries is plain logic, tested
//! on every platform.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

const REPOSITORY: &str = "dalbrecht/xenia";
const TARGET: &str = "x86_64-pc-windows-msvc";
pub const WORKER_TASK: &str = "Xenia Worker";
pub const UPDATER_TASK: &str = "Xenia Worker Updater";

/// Scheduled Tasks (or a fake in tests).
pub trait Tasks {
    /// Creates or replaces the worker task so it runs `engine worker`.
    fn register_worker(&self, engine: &Path) -> Result<(), String>;
    /// Creates or replaces the hourly updater task, which runs `engine service update`.
    fn register_updater(&self, engine: &Path) -> Result<(), String>;
    fn run_worker(&self) -> Result<(), String>;
    fn remove(&self) -> Result<(), String>;
}

/// Published releases (or a fake in tests).
pub trait Releases {
    fn latest_tag(&self) -> Result<String, String>;
    /// Downloads `name` from the release `tag` into `to`.
    fn download(&self, tag: &str, name: &str, to: &Path) -> Result<(), String>;
    /// Unpacks a release archive into `to` (Windows' own tar.exe reads .tar.gz).
    fn unpack(&self, archive: &Path, to: &Path) -> Result<(), String>;
}

/// The running worker's control channel (or a fake in tests).
pub trait Worker {
    /// The worker's `status` reply, or None when no worker answers.
    fn status(&self) -> Option<Value>;
}

pub struct Service<'a> {
    pub home: PathBuf,
    /// The worker's stop file; the worker reads it from worker.json `stop_file`.
    pub stop_file: PathBuf,
    pub tasks: &'a dyn Tasks,
    pub releases: &'a dyn Releases,
    pub worker: &'a dyn Worker,
    pub wait: &'a dyn Fn(Duration),
    /// How long to wait for a drained worker to stop, and for a new one to answer.
    pub patience: Duration,
}

pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let core = text.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

fn asset_name(tag: &str) -> String {
    format!("xenia-{tag}-{TARGET}.tar.gz")
}

fn sha256_hex(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// The expected checksum for `name` in a SHA256SUMS file (`<hex>  <name>` lines).
fn expected_checksum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name).then(|| hash.trim().to_ascii_lowercase())
    })
}

impl Service<'_> {
    fn state_path(&self) -> PathBuf {
        self.home.join("state.json")
    }
    fn state(&self) -> Value {
        std::fs::read(self.state_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}))
    }
    fn save(&self, state: &Value) -> Result<(), String> {
        let path = self.state_path();
        let staged = self.home.join("state.json.new");
        std::fs::write(&staged, format!("{state:#}\n"))
            .and_then(|()| std::fs::rename(&staged, &path))
            .map_err(|e| format!("{}: {e}", path.display()))
    }
    fn engine(&self, version: &str) -> PathBuf {
        self.home
            .join("releases")
            .join(version)
            .join(if cfg!(windows) { "xenia.exe" } else { "xenia" })
    }
    fn record(&self, mut outcome: Value) -> Result<Value, String> {
        let mut state = self.state();
        outcome["at"] = json!(crate::now());
        state["last_run"] = outcome.clone();
        self.save(&state)?;
        Ok(outcome)
    }

    /// Installs the engine at `engine` (this app's own copy) as version `version` and starts it.
    pub fn install(&self, engine: &Path, version: &str) -> Result<Value, String> {
        parse_version(version).ok_or("This engine has no release version")?;
        if self.state()["current"].is_string() {
            return Err("The background worker is already installed; use `xenia service update`, or `uninstall` first".into());
        }
        std::fs::create_dir_all(self.home.join("releases").join(version))
            .map_err(|e| format!("{}: {e}", self.home.display()))?;
        let target = self.engine(version);
        if engine != target {
            std::fs::copy(engine, &target)
                .map_err(|e| format!("Copying the engine to {}: {e}", target.display()))?;
        }
        self.tasks.register_worker(&target)?;
        self.tasks.register_updater(&target)?;
        let _ = std::fs::remove_file(&self.stop_file);
        self.tasks.run_worker()?;
        let mut state = self.state();
        state["current"] = json!(version);
        self.save(&state)?;
        self.record(json!({"result": "installed", "to": version}))
    }

    /// Installs the latest release if it is newer. `retry` also tries versions skipped after
    /// they failed to start here.
    pub fn update(&self, check_only: bool, retry: bool) -> Result<Value, String> {
        let mut state = self.state();
        let current = state["current"]
            .as_str()
            .ok_or("The background worker is not installed; install it from the Xenia Worker app first")?
            .to_owned();
        let tag = self.releases.latest_tag()?;
        let latest = tag.trim_start_matches('v').to_owned();
        let (Some(have), Some(want)) = (parse_version(&current), parse_version(&latest)) else {
            return Err(format!("Cannot compare versions {current} and {latest}"));
        };
        if want <= have {
            return self.record(json!({"result": "up_to_date", "version": current}));
        }
        let skipped = state["skipped"].as_array().cloned().unwrap_or_default();
        if !retry && skipped.iter().any(|v| v == latest.as_str()) {
            return self.record(json!({"result": "skipped", "version": latest, "reason": "it failed to start here before; run `xenia service update --retry`"}));
        }
        if check_only {
            return Ok(json!({"result": "available", "from": current, "to": latest}));
        }
        if self
            .worker
            .status()
            .is_some_and(|s| s["running"].as_u64().unwrap_or(0) > 0)
        {
            return self.record(json!({"result": "deferred", "to": latest, "reason": "the worker is running a job; the next hourly check retries"}));
        }
        let release = self.home.join("releases").join(&latest);
        if !self.engine(&latest).exists() {
            self.fetch(&tag, &release)?;
        }
        // Drain: the worker stops at its next pass and releases its lease.
        std::fs::write(&self.stop_file, b"update\n")
            .map_err(|e| format!("{}: {e}", self.stop_file.display()))?;
        let stopped = self.until(|| self.worker.status().is_none());
        let _ = std::fs::remove_file(&self.stop_file);
        if !stopped {
            return self.record(json!({"result": "deferred", "to": latest, "reason": "the worker did not stop in time; the next hourly check retries"}));
        }
        self.tasks.register_worker(&self.engine(&latest))?;
        self.tasks.run_worker()?;
        if self.until(|| {
            self.worker
                .status()
                .is_some_and(|s| s["version"] == latest.as_str())
        }) {
            self.tasks.register_updater(&self.engine(&latest))?;
            state["previous"] = json!(current);
            state["current"] = json!(latest);
            state["skipped"] = json!(skipped
                .into_iter()
                .filter(|v| v != latest.as_str())
                .collect::<Vec<_>>());
            self.save(&state)?;
            return self.record(json!({"result": "updated", "from": current, "to": latest}));
        }
        // The new engine did not come up: go back and remember not to try it again.
        let _ = std::fs::write(&self.stop_file, b"rollback\n");
        self.until(|| self.worker.status().is_none());
        let _ = std::fs::remove_file(&self.stop_file);
        self.tasks.register_worker(&self.engine(&current))?;
        self.tasks.run_worker()?;
        let mut skipped = skipped;
        if !skipped.iter().any(|v| v == latest.as_str()) {
            skipped.push(json!(latest));
        }
        state["skipped"] = json!(skipped);
        self.save(&state)?;
        self.record(json!({"result": "rolled_back", "from": current, "to": latest}))
    }

    fn fetch(&self, tag: &str, release: &Path) -> Result<(), String> {
        let downloads = self.home.join("downloads");
        std::fs::create_dir_all(&downloads).map_err(|e| format!("{}: {e}", downloads.display()))?;
        let name = asset_name(tag);
        let archive = downloads.join(&name);
        let sums = downloads.join(format!("SHA256SUMS-{tag}"));
        self.releases.download(tag, &name, &archive)?;
        self.releases.download(tag, "SHA256SUMS", &sums)?;
        let sums_text =
            std::fs::read_to_string(&sums).map_err(|e| format!("{}: {e}", sums.display()))?;
        let expected = expected_checksum(&sums_text, &name)
            .ok_or(format!("{tag} has no Windows engine in its SHA256SUMS"))?;
        if sha256_hex(&archive)? != expected {
            let _ = std::fs::remove_file(&archive);
            return Err(format!(
                "{name} does not match its published checksum; not installing it"
            ));
        }
        let unpacked = downloads.join(format!("unpack-{tag}"));
        let _ = std::fs::remove_dir_all(&unpacked);
        std::fs::create_dir_all(&unpacked).map_err(|e| format!("{}: {e}", unpacked.display()))?;
        self.releases.unpack(&archive, &unpacked)?;
        // The archive holds one directory, xenia-<tag>-<target>/, with the engine and VERSION.
        let inner = unpacked.join(format!("xenia-{tag}-{TARGET}"));
        let engine = inner.join(if cfg!(windows) { "xenia.exe" } else { "xenia" });
        if !engine.is_file() {
            return Err(format!(
                "{name} has no engine; it may not be a Windows release"
            ));
        }
        let _ = std::fs::remove_dir_all(release);
        std::fs::rename(&inner, release).map_err(|e| format!("{}: {e}", release.display()))?;
        let _ = std::fs::remove_dir_all(&unpacked);
        let _ = std::fs::remove_file(&archive);
        Ok(())
    }

    fn until(&self, mut done: impl FnMut() -> bool) -> bool {
        let step = Duration::from_secs(2);
        let mut waited = Duration::ZERO;
        loop {
            if done() {
                return true;
            }
            if waited >= self.patience {
                return false;
            }
            (self.wait)(step);
            waited += step;
        }
    }

    pub fn status(&self) -> Value {
        let state = self.state();
        let worker = self.worker.status();
        json!({
            "installed": state["current"],
            "previous": state["previous"],
            "skipped": state["skipped"],
            "last_run": state["last_run"],
            "worker_version": worker.as_ref().map(|s| s["version"].clone()),
            "worker_running": worker.is_some(),
        })
    }

    /// Removes both tasks; releases, state and the worker's own data stay.
    pub fn uninstall(&self) -> Result<Value, String> {
        if self.worker.status().is_some() {
            std::fs::write(&self.stop_file, b"uninstall\n")
                .map_err(|e| format!("{}: {e}", self.stop_file.display()))?;
            self.until(|| self.worker.status().is_none());
            let _ = std::fs::remove_file(&self.stop_file);
        }
        self.tasks.remove()?;
        let mut state = self.state();
        if let Some(object) = state.as_object_mut() {
            object.remove("current");
        }
        self.save(&state)?;
        self.record(json!({"result": "uninstalled", "kept": self.home.display().to_string()}))
    }
}

/// The task XML for the signed-in user: runs hidden, never times out, one instance.
fn task_xml(engine: &Path, arguments: &str, hourly: bool) -> String {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let trigger = if hourly {
        "<TimeTrigger><StartBoundary>2026-01-01T00:00:00</StartBoundary><Repetition><Interval>PT1H</Interval></Repetition><Enabled>true</Enabled></TimeTrigger>"
    } else {
        "<LogonTrigger><Enabled>true</Enabled></LogonTrigger>"
    };
    let restart = if hourly {
        ""
    } else {
        "<RestartOnFailure><Interval>PT1M</Interval><Count>999</Count></RestartOnFailure>"
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>{trigger}</Triggers>
  <Principals><Principal id="Author"><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Hidden>true</Hidden>{restart}
  </Settings>
  <Actions Context="Author"><Exec><Command>conhost.exe</Command><Arguments>--headless "{engine}" {arguments}</Arguments></Exec></Actions>
</Task>
"#,
        engine = escape(&engine.display().to_string()),
        arguments = escape(arguments),
    )
}

/// Scheduled Tasks through schtasks.exe.
pub struct SchtasksTasks {
    pub scratch: PathBuf,
}

impl SchtasksTasks {
    fn schtasks(args: &[&str]) -> Result<(), String> {
        let output = std::process::Command::new("schtasks.exe")
            .args(args)
            .output()
            .map_err(|e| format!("schtasks.exe: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "schtasks {}: {}",
                args.first().unwrap_or(&""),
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }
    fn create(&self, name: &str, xml: String) -> Result<(), String> {
        // schtasks reads the XML as UTF-16 (with a byte order mark), as the header says.
        let path = self.scratch.join(format!("{}.xml", name.replace(' ', "-")));
        let mut bytes = vec![0xFF, 0xFE];
        for unit in xml.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        let result = Self::schtasks(&[
            "/Create",
            "/TN",
            name,
            "/XML",
            &path.display().to_string(),
            "/F",
        ]);
        let _ = std::fs::remove_file(&path);
        result
    }
}

impl Tasks for SchtasksTasks {
    fn register_worker(&self, engine: &Path) -> Result<(), String> {
        self.create(WORKER_TASK, task_xml(engine, "worker", false))
    }
    fn register_updater(&self, engine: &Path) -> Result<(), String> {
        self.create(UPDATER_TASK, task_xml(engine, "service update", true))
    }
    fn run_worker(&self) -> Result<(), String> {
        Self::schtasks(&["/Run", "/TN", WORKER_TASK])
    }
    fn remove(&self) -> Result<(), String> {
        for name in [WORKER_TASK, UPDATER_TASK] {
            // A task that is already gone is fine.
            let _ = Self::schtasks(&["/End", "/TN", name]);
            let _ = Self::schtasks(&["/Delete", "/TN", name, "/F"]);
        }
        Ok(())
    }
}

/// Public GitHub releases over HTTPS.
pub struct GitHubReleases;

impl GitHubReleases {
    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(300)))
            .user_agent("xenia-service")
            .build()
            .into()
    }
}

impl Releases for GitHubReleases {
    fn latest_tag(&self) -> Result<String, String> {
        let text = Self::agent()
            .get(format!(
                "https://api.github.com/repos/{REPOSITORY}/releases/latest"
            ))
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|e| format!("Checking for releases failed: {e}"))?
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("Checking for releases failed: {e}"))?;
        let body: Value = serde_json::from_str(&text)
            .map_err(|e| format!("Checking for releases failed: {e}"))?;
        body["tag_name"]
            .as_str()
            .map(str::to_owned)
            .ok_or("The latest release has no tag".into())
    }
    fn download(&self, tag: &str, name: &str, to: &Path) -> Result<(), String> {
        let mut reply = Self::agent()
            .get(format!(
                "https://github.com/{REPOSITORY}/releases/download/{tag}/{name}"
            ))
            .call()
            .map_err(|e| format!("Downloading {name} failed: {e}"))?;
        let bytes = reply
            .body_mut()
            .with_config()
            .limit(256 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| format!("Downloading {name} failed: {e}"))?;
        std::fs::write(to, bytes).map_err(|e| format!("{}: {e}", to.display()))
    }
    fn unpack(&self, archive: &Path, to: &Path) -> Result<(), String> {
        let status = std::process::Command::new("tar")
            .arg("-xzf")
            .arg(archive)
            .arg("-C")
            .arg(to)
            .status()
            .map_err(|e| format!("tar: {e}"))?;
        status
            .success()
            .then_some(())
            .ok_or(format!("Unpacking {} failed", archive.display()))
    }
}

/// The running worker, asked over its control channel.
pub struct ControlChannel {
    pub worker_home: PathBuf,
}

impl Worker for ControlChannel {
    fn status(&self) -> Option<Value> {
        crate::worker_control::request(&self.worker_home, json!({"command": "status"})).ok()
    }
}

fn service_home() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("XENIA_SERVICE_HOME").filter(|d| !d.is_empty()) {
        return Ok(dir.into());
    }
    std::env::var_os("LOCALAPPDATA")
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(&d).join("Xenia").join("worker-service"))
        .ok_or("Set LOCALAPPDATA or XENIA_SERVICE_HOME".into())
}

pub const USAGE: &str = "Usage: xenia service install | update [--check] [--retry] | status | uninstall\nRuns the worker in the background on Windows (Scheduled Tasks) and keeps it updated. On macOS use scripts/xenia-host.py.";

/// `xenia service ...`.
pub fn cli(args: &[String]) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("`xenia service` manages Windows Scheduled Tasks. On macOS use scripts/xenia-host.py (or the Xenia Worker menu bar app); on Linux see docs/headless-workers.md.".into());
    }
    let home = service_home()?;
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    let worker_home =
        crate::enrollment::worker_home().ok_or("Set USERPROFILE or XENIA_WORKER_HOME")?;
    let stop_file = home.join("stop");
    let tasks = SchtasksTasks {
        scratch: home.clone(),
    };
    let worker = ControlChannel {
        worker_home: worker_home.clone(),
    };
    let service = Service {
        home: home.clone(),
        stop_file: stop_file.clone(),
        tasks: &tasks,
        releases: &GitHubReleases,
        worker: &worker,
        wait: &std::thread::sleep,
        patience: Duration::from_secs(120),
    };
    let flag = |name: &str| args.iter().any(|a| a == name);
    let outcome = match args.first().map(String::as_str) {
        Some("install") => {
            // Why: Scheduled Tasks start without this process's environment, so a worker or
            // updater started by them would use the default folders, not these.
            if let Some(name) = ["XENIA_WORKER_HOME", "XENIA_SERVICE_HOME"]
                .into_iter()
                .find(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
            {
                return Err(format!("{name} is set, but the background service always uses the default folder (%USERPROFILE%\\.xenia-worker and %LOCALAPPDATA%\\Xenia\\worker-service). Unset it to install the service."));
            }
            if crate::enrollment::worker_identity().is_err() {
                return Err(format!("No paired worker in {}. Pair it in the Xenia Worker app (or `xenia pair SERVER`) first.", worker_home.display()));
            }
            crate::enrollment::save_service_settings(&stop_file)?;
            let engine = std::env::current_exe().map_err(|e| e.to_string())?;
            service.install(&engine, env!("CARGO_PKG_VERSION"))?
        }
        Some("update") => service.update(flag("--check"), flag("--retry"))?,
        Some("status") => service.status(),
        Some("uninstall") => service.uninstall()?,
        _ => return Err(USAGE.into()),
    };
    println!("{outcome:#}");
    if outcome["result"] == "rolled_back" {
        return Err(format!(
            "Version {} did not start, so the worker went back to {}",
            outcome["to"].as_str().unwrap_or("?"),
            outcome["from"].as_str().unwrap_or("?")
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct FakeTasks {
        log: RefCell<Vec<String>>,
    }
    impl Tasks for FakeTasks {
        fn register_worker(&self, engine: &Path) -> Result<(), String> {
            self.log
                .borrow_mut()
                .push(format!("worker {}", engine.display()));
            Ok(())
        }
        fn register_updater(&self, engine: &Path) -> Result<(), String> {
            self.log
                .borrow_mut()
                .push(format!("updater {}", engine.display()));
            Ok(())
        }
        fn run_worker(&self) -> Result<(), String> {
            self.log.borrow_mut().push("run".into());
            Ok(())
        }
        fn remove(&self) -> Result<(), String> {
            self.log.borrow_mut().push("remove".into());
            Ok(())
        }
    }

    struct FakeReleases {
        tag: String,
        archive: Vec<u8>,
        sums: String,
    }
    impl Releases for FakeReleases {
        fn latest_tag(&self) -> Result<String, String> {
            Ok(self.tag.clone())
        }
        fn download(&self, _: &str, name: &str, to: &Path) -> Result<(), String> {
            let bytes = if name == "SHA256SUMS" {
                self.sums.as_bytes().to_vec()
            } else {
                self.archive.clone()
            };
            std::fs::write(to, bytes).map_err(|e| e.to_string())
        }
        fn unpack(&self, _: &Path, to: &Path) -> Result<(), String> {
            let inner = to.join(format!("xenia-{}-{TARGET}", self.tag));
            std::fs::create_dir_all(&inner).unwrap();
            std::fs::write(
                inner.join(if cfg!(windows) { "xenia.exe" } else { "xenia" }),
                b"new engine",
            )
            .unwrap();
            Ok(())
        }
    }

    /// A worker that answers with `version` until the stop file appears, then is gone until the
    /// task is run again, after which it answers with whatever `next` says.
    struct FakeWorker<'a> {
        stop_file: PathBuf,
        version: RefCell<Option<String>>,
        running_jobs: Cell<u64>,
        tasks: &'a FakeTasks,
        next: RefCell<Option<String>>,
    }
    impl Worker for FakeWorker<'_> {
        fn status(&self) -> Option<Value> {
            if self.stop_file.exists() {
                *self.version.borrow_mut() = None;
            }
            if self.version.borrow().is_none() && !self.stop_file.exists() {
                let runs = self
                    .tasks
                    .log
                    .borrow()
                    .iter()
                    .filter(|l| *l == "run")
                    .count();
                if runs > 0 {
                    *self.version.borrow_mut() = self.next.borrow().clone();
                }
            }
            self.version
                .borrow()
                .as_ref()
                .map(|v| json!({"version": v, "running": self.running_jobs.get()}))
        }
    }

    fn home() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xs-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn engine_name() -> &'static str {
        if cfg!(windows) {
            "xenia.exe"
        } else {
            "xenia"
        }
    }

    fn release(tag: &str, archive: &[u8]) -> FakeReleases {
        use sha2::{Digest, Sha256};
        let hex: String = Sha256::digest(archive)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        FakeReleases {
            tag: tag.into(),
            archive: archive.to_vec(),
            sums: format!(
                "ffff  xenia-{tag}-aarch64-apple-darwin.tar.gz\n{hex}  {}\n",
                asset_name(tag)
            ),
        }
    }

    fn service<'a>(
        home: &Path,
        tasks: &'a FakeTasks,
        releases: &'a FakeReleases,
        worker: &'a FakeWorker<'a>,
    ) -> Service<'a> {
        Service {
            home: home.to_path_buf(),
            stop_file: home.join("stop"),
            tasks,
            releases,
            worker,
            wait: &|_| {},
            patience: Duration::from_secs(10),
        }
    }

    fn installed(home: &Path, tasks: &FakeTasks) {
        let source = home.join("app-engine");
        std::fs::write(&source, b"app engine").unwrap();
        let releases = release("v0.5.0", b"");
        let worker = FakeWorker {
            stop_file: home.join("stop"),
            version: RefCell::new(None),
            running_jobs: Cell::new(0),
            tasks,
            next: RefCell::new(Some("0.5.0".into())),
        };
        let outcome = service(home, tasks, &releases, &worker)
            .install(&source, "0.5.0")
            .unwrap();
        assert_eq!(outcome["result"], "installed");
    }

    #[test]
    fn versions_compare_by_number() {
        assert_eq!(parse_version("v0.10.2"), Some((0, 10, 2)));
        assert_eq!(parse_version("1.2.3-rc.1"), Some((1, 2, 3)));
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(
            expected_checksum("ABC  a.tar.gz\ndef *b.tar.gz\n", "b.tar.gz").as_deref(),
            Some("def")
        );
        assert_eq!(expected_checksum("abc  a.tar.gz\n", "b.tar.gz"), None);
    }

    #[test]
    fn install_copies_the_engine_registers_both_tasks_and_refuses_twice() {
        let home = home();
        let tasks = FakeTasks::default();
        installed(&home, &tasks);
        let engine = home.join("releases").join("0.5.0").join(engine_name());
        assert_eq!(std::fs::read(&engine).unwrap(), b"app engine");
        let log = tasks.log.borrow().clone();
        assert_eq!(
            log,
            vec![
                format!("worker {}", engine.display()),
                format!("updater {}", engine.display()),
                "run".into()
            ]
        );
        let releases = release("v0.5.0", b"");
        let worker = FakeWorker {
            stop_file: home.join("stop"),
            version: RefCell::new(None),
            running_jobs: Cell::new(0),
            tasks: &tasks,
            next: RefCell::new(None),
        };
        let again = service(&home, &tasks, &releases, &worker)
            .install(&engine, "0.5.0")
            .unwrap_err();
        assert!(again.contains("already installed"), "{again}");
    }

    #[test]
    fn update_switches_to_a_verified_release_once_the_new_engine_answers() {
        let home = home();
        let tasks = FakeTasks::default();
        installed(&home, &tasks);
        let releases = release("v0.6.0", b"archive bytes");
        let worker = FakeWorker {
            stop_file: home.join("stop"),
            version: RefCell::new(Some("0.5.0".into())),
            running_jobs: Cell::new(0),
            tasks: &tasks,
            next: RefCell::new(Some("0.6.0".into())),
        };
        let service = service(&home, &tasks, &releases, &worker);
        assert_eq!(service.update(true, false).unwrap()["result"], "available");
        let outcome = service.update(false, false).unwrap();
        assert_eq!(outcome["result"], "updated", "{outcome}");
        let engine = home.join("releases").join("0.6.0").join(engine_name());
        assert_eq!(std::fs::read(&engine).unwrap(), b"new engine");
        assert!(tasks
            .log
            .borrow()
            .contains(&format!("updater {}", engine.display())));
        assert!(!home.join("stop").exists());
        let status = service.status();
        assert_eq!(status["installed"], "0.6.0");
        assert_eq!(status["previous"], "0.5.0");
        assert_eq!(
            service.update(false, false).unwrap()["result"],
            "up_to_date"
        );
    }

    #[test]
    fn update_waits_for_a_busy_worker_and_refuses_a_bad_checksum() {
        let home = home();
        let tasks = FakeTasks::default();
        installed(&home, &tasks);
        let mut releases = release("v0.6.0", b"archive bytes");
        let worker = FakeWorker {
            stop_file: home.join("stop"),
            version: RefCell::new(Some("0.5.0".into())),
            running_jobs: Cell::new(1),
            tasks: &tasks,
            next: RefCell::new(Some("0.6.0".into())),
        };
        assert_eq!(
            service(&home, &tasks, &releases, &worker)
                .update(false, false)
                .unwrap()["result"],
            "deferred"
        );
        worker.running_jobs.set(0);
        releases.archive = b"tampered".to_vec();
        let error = service(&home, &tasks, &releases, &worker)
            .update(false, false)
            .unwrap_err();
        assert!(
            error.contains("does not match its published checksum"),
            "{error}"
        );
        assert_eq!(
            service(&home, &tasks, &releases, &worker).status()["installed"],
            "0.5.0"
        );
    }

    #[test]
    fn a_release_that_does_not_start_rolls_back_and_is_skipped_until_retry() {
        let home = home();
        let tasks = FakeTasks::default();
        installed(&home, &tasks);
        let releases = release("v0.6.0", b"archive bytes");
        // The new engine never answers with its version; the old one does after the rollback.
        let worker = FakeWorker {
            stop_file: home.join("stop"),
            version: RefCell::new(Some("0.5.0".into())),
            running_jobs: Cell::new(0),
            tasks: &tasks,
            next: RefCell::new(Some("0.5.0".into())),
        };
        let service = service(&home, &tasks, &releases, &worker);
        let outcome = service.update(false, false).unwrap();
        assert_eq!(outcome["result"], "rolled_back", "{outcome}");
        let old = home.join("releases").join("0.5.0").join(engine_name());
        assert_eq!(
            tasks.log.borrow().iter().rev().nth(1).unwrap(),
            &format!("worker {}", old.display())
        );
        assert_eq!(service.status()["installed"], "0.5.0");
        assert_eq!(service.update(false, false).unwrap()["result"], "skipped");
        *worker.next.borrow_mut() = Some("0.6.0".into());
        assert_eq!(service.update(false, true).unwrap()["result"], "updated");
        assert_eq!(service.status()["skipped"], json!([]));
    }

    #[test]
    fn uninstall_stops_the_worker_and_removes_the_tasks_but_keeps_the_files() {
        let home = home();
        let tasks = FakeTasks::default();
        installed(&home, &tasks);
        let releases = release("v0.5.0", b"");
        let worker = FakeWorker {
            stop_file: home.join("stop"),
            version: RefCell::new(Some("0.5.0".into())),
            running_jobs: Cell::new(0),
            tasks: &tasks,
            next: RefCell::new(None),
        };
        let service = service(&home, &tasks, &releases, &worker);
        assert_eq!(service.uninstall().unwrap()["result"], "uninstalled");
        assert_eq!(tasks.log.borrow().last().unwrap(), "remove");
        assert!(home
            .join("releases")
            .join("0.5.0")
            .join(engine_name())
            .exists());
        assert_eq!(service.status()["installed"], Value::Null);
        assert!(service
            .update(false, false)
            .unwrap_err()
            .contains("not installed"));
    }

    /// The real Task Scheduler accepts both task definitions (Windows CI runs this).
    #[cfg(windows)]
    #[test]
    fn task_scheduler_accepts_both_tasks() {
        let tasks = SchtasksTasks { scratch: home() };
        let engine = std::env::current_exe().unwrap();
        for (kind, xml) in [
            ("worker", task_xml(&engine, "worker", false)),
            ("updater", task_xml(&engine, "service update", true)),
        ] {
            let name = format!("Xenia Test {kind} {}", uuid::Uuid::new_v4().simple());
            tasks.create(&name, xml).unwrap();
            SchtasksTasks::schtasks(&["/Query", "/TN", &name]).unwrap();
            SchtasksTasks::schtasks(&["/Delete", "/TN", &name, "/F"]).unwrap();
        }
    }

    #[test]
    fn the_task_runs_hidden_and_escapes_its_path() {
        let xml = task_xml(Path::new(r"C:\Users\A & B\xenia.exe"), "worker", false);
        assert!(
            xml.contains(r#"--headless "C:\Users\A &amp; B\xenia.exe" worker"#),
            "{xml}"
        );
        assert!(
            xml.contains("<LogonTrigger>")
                && xml.contains("<RestartOnFailure>")
                && xml.contains("<Hidden>true</Hidden>")
        );
        let updater = task_xml(Path::new(r"C:\x\xenia.exe"), "service update", true);
        assert!(
            updater.contains("<Interval>PT1H</Interval>") && !updater.contains("RestartOnFailure")
        );
    }
}
