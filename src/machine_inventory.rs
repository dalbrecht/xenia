//! Machine inventory: what a worker machine has installed and checked out.
//!
//! The worker scans at start, every [`SCAN_INTERVAL`] and when the controller asks,
//! and sends the result in the heartbeat until the controller echoes its hash. Only
//! names, versions, executable directories, repository state under the projects
//! root and sanitized remote URLs leave the machine: never file contents or
//! environment values. Inventory is secondary to the heartbeat, so a rejected
//! report is answered with a reason instead of failing the heartbeat.
use hyper::Method;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often a worker rescans on its own.
pub const SCAN_INTERVAL: Duration = Duration::from_secs(15 * 60);
/// The largest report the controller stores.
pub const MAX_REPORT_BYTES: usize = 256 * 1024;
/// The most repositories a report lists.
pub const MAX_REPOSITORIES: usize = 200;
/// How long one version probe may run before it is killed.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
/// Report format version; the controller refuses others.
pub const FORMAT_VERSION: u64 = 1;

type Result<T> = std::result::Result<T, String>;

/// Command-line agents a worker can run.
const AGENTS: &[(&str, &str, &[&str])] = &[
    ("Claude Code", "claude", &["--version"]),
    ("Codex", "codex", &["--version"]),
];

/// Developer tools, in the order the controller shows them. Adding one is one line.
const TOOLS: &[(&str, &str, &[&str])] = &[
    ("Git", "git", &["--version"]),
    ("GitHub CLI", "gh", &["--version"]),
    ("Rust", "rustc", &["--version"]),
    ("Cargo", "cargo", &["--version"]),
    ("Node", "node", &["--version"]),
    ("pnpm", "pnpm", &["--version"]),
    ("npm", "npm", &["--version"]),
    ("Python", "python3", &["--version"]),
    ("Python", "python", &["--version"]),
    ("Swift", "swift", &["--version"]),
    ("Xcode", "xcodebuild", &["-version"]),
    (".NET", "dotnet", &["--version"]),
    ("Go", "go", &["version"]),
    ("Docker", "docker", &["--version"]),
    ("gantry", "gantry", &["version"]),
];

/// What the scan reads from the machine; tests substitute a fake.
pub trait Probe {
    /// Directory holding `program` on the worker's PATH, if it is there.
    fn locate(&self, program: &str) -> Option<PathBuf>;
    /// First line of `program args` output, if it ran successfully in time.
    fn output(&self, program: &Path, args: &[&str]) -> Option<String>;
    /// Whether a file or directory exists.
    fn exists(&self, path: &Path) -> bool;
    /// Version of a macOS app bundle from its Info.plist.
    fn bundle_version(&self, app: &Path) -> Option<String>;
    /// Child directories of `dir`, sorted by name.
    fn children(&self, dir: &Path) -> Vec<PathBuf>;
    /// Trimmed stdout of `git -C repo args`, if it succeeded in time.
    fn git(&self, repo: &Path, args: &[&str]) -> Option<String>;
    /// An environment variable naming a directory (HOME, LOCALAPPDATA, ...).
    fn env_dir(&self, name: &str) -> Option<PathBuf>;
}

/// The first version-looking token: digits with at least one dot, an optional
/// leading `v` dropped (`git version 2.47.1` gives `2.47.1`).
pub fn first_version(text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace() || c == ',' || c == '(' || c == ')')
        .map(|t| {
            t.strip_prefix("go")
                .unwrap_or(t)
                .trim_start_matches(['v', 'V'])
        })
        .find(|t| {
            t.contains('.')
                && t.starts_with(|c: char| c.is_ascii_digit())
                && t.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        })
        .map(|t| t.trim_end_matches('.').to_owned())
}

/// Removes credentials from a remote URL, so a token embedded in
/// `https://user:token@host/repo` never leaves the machine.
pub fn sanitize_remote(remote: &str) -> String {
    let remote = remote.trim();
    if let Some((scheme, rest)) = remote.split_once("://") {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        return if path.is_empty() {
            format!("{scheme}://{host}")
        } else {
            format!("{scheme}://{host}/{path}")
        };
    }
    remote.to_owned()
}

fn program_entry(probe: &dyn Probe, name: &str, program: &str, args: &[&str]) -> Option<Value> {
    let dir = probe.locate(program)?;
    let version = probe
        .output(&dir.join(program), args)
        .and_then(|line| first_version(&line));
    Some(json!({"name":name,"program":program,"version":version,"path":dir.display().to_string()}))
}

fn programs(probe: &dyn Probe, list: &[(&str, &str, &[&str])]) -> Vec<Value> {
    let mut found: Vec<Value> = Vec::new();
    for (name, program, args) in list {
        // python3 and python both map to Python; keep the first one found.
        if found.iter().any(|f| f["name"] == *name) {
            continue;
        }
        if let Some(entry) = program_entry(probe, name, program, args) {
            found.push(entry);
        }
    }
    found
}

/// Known editor and app install locations for `os`, as (name, path) candidates.
pub fn app_candidates(os: &str, probe: &dyn Probe) -> Vec<(String, PathBuf)> {
    let mut candidates = Vec::new();
    match os {
        "macos" => {
            const BUNDLES: &[(&str, &str)] = &[
                ("Xcode", "Xcode.app"),
                ("Visual Studio Code", "Visual Studio Code.app"),
                ("Cursor", "Cursor.app"),
                ("Windsurf", "Windsurf.app"),
                ("Zed", "Zed.app"),
                ("Android Studio", "Android Studio.app"),
                ("IntelliJ IDEA", "IntelliJ IDEA.app"),
                ("IntelliJ IDEA CE", "IntelliJ IDEA CE.app"),
                ("RustRover", "RustRover.app"),
                ("WebStorm", "WebStorm.app"),
                ("PyCharm", "PyCharm.app"),
                ("PyCharm CE", "PyCharm CE.app"),
                ("CLion", "CLion.app"),
                ("GoLand", "GoLand.app"),
                ("Docker Desktop", "Docker.app"),
            ];
            let mut roots = vec![PathBuf::from("/Applications")];
            if let Some(home) = probe.env_dir("HOME") {
                roots.push(home.join("Applications"));
            }
            for (name, bundle) in BUNDLES {
                for root in &roots {
                    candidates.push(((*name).to_owned(), root.join(bundle)));
                }
            }
        }
        "windows" => {
            let local = probe.env_dir("LOCALAPPDATA");
            let program_files = probe.env_dir("ProgramFiles");
            let mut push = |name: &str, base: &Option<PathBuf>, rest: &str| {
                if let Some(base) = base {
                    candidates.push((name.to_owned(), base.join(rest)));
                }
            };
            push(
                "Visual Studio Code",
                &local,
                r"Programs\Microsoft VS Code\Code.exe",
            );
            push(
                "Visual Studio Code",
                &program_files,
                r"Microsoft VS Code\Code.exe",
            );
            push("Cursor", &local, r"Programs\cursor\Cursor.exe");
            push("Windsurf", &local, r"Programs\Windsurf\Windsurf.exe");
            push("Zed", &local, r"Programs\Zed\Zed.exe");
            push(
                "Docker Desktop",
                &program_files,
                r"Docker\Docker\Docker Desktop.exe",
            );
            for edition in ["Community", "Professional", "Enterprise"] {
                push(
                    &format!("Visual Studio 2022 {edition}"),
                    &program_files,
                    &format!(r"Microsoft Visual Studio\2022\{edition}"),
                );
            }
            if let Some(base) = &program_files {
                for dir in probe.children(&base.join("JetBrains")) {
                    if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
                        candidates.push((name.to_owned(), dir.clone()));
                    }
                }
            }
        }
        _ => {}
    }
    candidates
}

fn apps(os: &str, probe: &dyn Probe) -> Vec<Value> {
    let mut found: Vec<Value> = Vec::new();
    for (name, path) in app_candidates(os, probe) {
        if found.iter().any(|f| f["name"] == name.as_str()) || !probe.exists(&path) {
            continue;
        }
        let version = if os == "macos" {
            probe.bundle_version(&path)
        } else {
            None
        };
        found.push(json!({"name":name,"version":version}));
    }
    if os != "macos" && os != "windows" {
        // Linux editors are on PATH rather than in a known folder.
        for (name, program) in [
            ("Visual Studio Code", "code"),
            ("Cursor", "cursor"),
            ("Zed", "zed"),
            ("Windsurf", "windsurf"),
        ] {
            if probe.locate(program).is_some() {
                found.push(json!({"name":name,"version":Value::Null}));
            }
        }
    }
    found
}

fn is_repository(probe: &dyn Probe, dir: &Path) -> bool {
    probe.exists(&dir.join(".git"))
}

fn repository(probe: &dyn Probe, root: &Path, dir: &Path) -> Value {
    let relative: Vec<String> = dir
        .strip_prefix(root)
        .unwrap_or(dir)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let project = relative.first().cloned().unwrap_or_default();
    // Xenia runs work in `<root>/<project>/<repository>`; a checkout straight under the root
    // is listed but cannot be added as a project as it stands.
    let usable = relative.len() == 2;
    let name = relative.last().cloned().unwrap_or_default();
    let remote = probe
        .git(dir, &["config", "--get", "remote.origin.url"])
        .map(|r| sanitize_remote(&r));
    let branch = probe.git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let changed = probe
        .git(dir, &["status", "--porcelain", "--untracked-files=normal"])
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count());
    let (behind, ahead) = probe
        .git(
            dir,
            &["rev-list", "--left-right", "--count", "@{upstream}...HEAD"],
        )
        .and_then(|counts| {
            let mut parts = counts.split_whitespace().map(str::parse::<u64>);
            Some((parts.next()?.ok()?, parts.next()?.ok()?))
        })
        .map_or((Value::Null, Value::Null), |(b, a)| (json!(b), json!(a)));
    json!({"project":project,"repository":name,"remote":remote,"branch":branch,"changed_files":changed,"ahead":ahead,"behind":behind,"usable":usable})
}

/// Git checkouts at `<root>/<project>` or `<root>/<project>/<repository>`.
fn repositories(probe: &dyn Probe, root: &Path) -> Vec<Value> {
    let mut found = Vec::new();
    for project in probe.children(root) {
        if found.len() >= MAX_REPOSITORIES {
            break;
        }
        if is_repository(probe, &project) {
            found.push(repository(probe, root, &project));
            continue;
        }
        for repo in probe.children(&project) {
            if found.len() >= MAX_REPOSITORIES {
                break;
            }
            if is_repository(probe, &repo) {
                found.push(repository(probe, root, &repo));
            }
        }
    }
    found
}

/// Machine facts that do not need a probe: OS, CPU, memory and the projects disk.
fn machine(root: &Path) -> Value {
    let mut cpu = Value::Null;
    let mut memory = Value::Null;
    if let Ok(mut system) = sysinfo::System::new() {
        system.refresh_cpu_list(sysinfo::CpuRefreshKind::nothing());
        system.refresh_memory();
        cpu = json!({
            "brand": system.cpus().first().map(|c| c.brand().trim().to_owned()).filter(|b| !b.is_empty()),
            "logical_cores": system.cpus().len(),
            "physical_cores": sysinfo::System::physical_core_count().ok(),
        });
        memory = json!(system.total_memory());
    }
    let disk = sysinfo::Disks::new_with_refreshed_list()
        .ok()
        .and_then(|disks| {
            let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
            crate::host_metrics::disk_for(
                &root,
                disks
                    .iter()
                    .map(|d| (d.mount_point(), d.available_space(), d.total_space())),
            )
        });
    json!({
        "os": std::env::consts::OS,
        "os_version": sysinfo::System::long_os_version().ok(),
        "arch": std::env::consts::ARCH,
        "host_name": sysinfo::System::host_name().ok(),
        "user": std::env::var("USER").or_else(|_| std::env::var("USERNAME")).ok(),
        "cpu": cpu,
        "memory_total_bytes": memory,
        "disk_free_bytes": disk.map(|(free, _)| free),
        "disk_total_bytes": disk.map(|(_, total)| total),
    })
}

/// Builds a report from `machine` facts and what `probe` finds.
pub fn collect(os: &str, root: &Path, machine: Value, probe: &dyn Probe) -> Value {
    json!({
        "version": FORMAT_VERSION,
        "machine": machine,
        "agents": programs(probe, AGENTS),
        "tools": programs(probe, TOOLS),
        "apps": apps(os, probe),
        "projects_root": root.display().to_string(),
        "repositories": repositories(probe, root),
    })
}

/// A stable digest of a report, so unchanged scans are not resent.
pub fn hash(report: &Value) -> String {
    let digest = Sha256::digest(report.to_string().as_bytes());
    digest.iter().take(12).map(|b| format!("{b:02x}")).collect()
}

/// Reads the real machine.
pub struct SystemProbe;

fn run_with_timeout(mut command: Command) -> Option<String> {
    use std::io::Read;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    // Why: drain both pipes while waiting; a tool that fills a pipe buffer (git status in a
    // checkout with many changes) would otherwise block until the timeout.
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let stdout = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let stderr = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let (stdout, stderr) = (stdout.join().ok()?, stderr.join().ok()?);
                if !status.success() {
                    return None;
                }
                // Some tools (old Python) print their version on stderr.
                let text = if stdout.iter().any(|b| !b.is_ascii_whitespace()) {
                    stdout
                } else {
                    stderr
                };
                return Some(String::from_utf8_lossy(&text).trim().to_owned());
            }
            Ok(None) if started.elapsed() < COMMAND_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

impl Probe for SystemProbe {
    fn locate(&self, program: &str) -> Option<PathBuf> {
        crate::find_executable(program).and_then(|p| p.parent().map(Path::to_path_buf))
    }
    fn output(&self, program: &Path, args: &[&str]) -> Option<String> {
        // find_executable may have matched a PATHEXT suffix on Windows; resolve it again.
        let name = program.file_name()?.to_str()?;
        let resolved = crate::find_executable(name)?;
        let mut command = Command::new(resolved);
        command.args(args);
        run_with_timeout(command).map(|out| out.lines().next().unwrap_or("").to_owned())
    }
    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }
    fn bundle_version(&self, app: &Path) -> Option<String> {
        let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).ok()?;
        let after = plist
            .split("<key>CFBundleShortVersionString</key>")
            .nth(1)?;
        let value = after.split("<string>").nth(1)?.split("</string>").next()?;
        Some(value.trim().to_owned()).filter(|v| !v.is_empty() && v.len() <= 64)
    }
    fn children(&self, dir: &Path) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| e.path())
            .collect();
        dirs.sort();
        dirs
    }
    fn git(&self, repo: &Path, args: &[&str]) -> Option<String> {
        let git = crate::find_executable("git")?;
        let mut command = Command::new(git);
        command.arg("-C").arg(repo).args(args);
        // Never prompt or touch the network while inventorying.
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0");
        run_with_timeout(command)
    }
    fn env_dir(&self, name: &str) -> Option<PathBuf> {
        std::env::var_os(name).map(PathBuf::from)
    }
}

#[derive(Default)]
struct Slot {
    report: Option<Value>,
    hash: Option<String>,
    /// A rescan request the scan thread has not started yet.
    rescan: Option<i64>,
    force_send: bool,
    handled_request: Option<i64>,
    /// The latest rescan request the current report was scanned for.
    answered: Option<i64>,
}

/// The worker's latest inventory, scanned on its own thread.
#[derive(Clone, Default)]
pub struct Inventory(Arc<Mutex<Slot>>);

impl Inventory {
    /// The report to put in the heartbeat: sent while the controller's echoed hash
    /// differs from the current one, and once after any requested rescan.
    pub fn for_heartbeat(&self, controller_hash: Option<&str>) -> Option<Value> {
        let mut slot = self.0.lock().ok()?;
        let report = slot.report.clone()?;
        let hash = slot.hash.clone()?;
        if slot.force_send || controller_hash != Some(hash.as_str()) {
            slot.force_send = false;
            let mut sent = report;
            sent["hash"] = json!(hash);
            if let Some(answered) = slot.answered {
                sent["rescan_answered"] = json!(answered);
            }
            return Some(sent);
        }
        None
    }

    /// Sends the report again on the next heartbeat after one that failed, so a
    /// requested rescan is not lost with it.
    pub fn resend_after_failure(&self) {
        if let Ok(mut slot) = self.0.lock() {
            slot.force_send = slot.report.is_some();
        }
    }

    /// Acts on the controller's rescan request id once.
    pub fn on_rescan_request(&self, requested: Option<i64>) {
        let Some(requested) = requested else { return };
        if let Ok(mut slot) = self.0.lock() {
            if slot.handled_request != Some(requested) {
                slot.handled_request = Some(requested);
                slot.rescan = Some(requested);
            }
        }
    }

    /// Scans again now, asked for on the machine itself (`xenia worker rescan`).
    pub fn rescan_now(&self) {
        if let Ok(mut slot) = self.0.lock() {
            slot.rescan = Some(slot.handled_request.unwrap_or(0));
        }
    }

    fn take_rescan(&self) -> Option<i64> {
        self.0.lock().ok().and_then(|mut slot| slot.rescan.take())
    }

    /// Keeps a finished scan; `requested` is the rescan request it was started for.
    fn store(&self, report: Value, requested: Option<i64>) {
        if let Ok(mut slot) = self.0.lock() {
            slot.hash = Some(hash(&report));
            slot.report = Some(report);
            if requested.is_some() {
                slot.answered = requested;
                slot.force_send = true;
            }
        }
    }
}

/// Starts scanning on a background thread so a slow tool never delays a heartbeat.
pub fn spawn(root: &Path) -> Inventory {
    let inventory = Inventory::default();
    let (shared, root) = (inventory.clone(), root.to_path_buf());
    std::thread::spawn(move || {
        let mut requested = None;
        loop {
            let report = collect(std::env::consts::OS, &root, machine(&root), &SystemProbe);
            shared.store(report, requested);
            let started = Instant::now();
            requested = None;
            while started.elapsed() < SCAN_INTERVAL {
                std::thread::sleep(Duration::from_secs(1));
                requested = shared.take_rescan();
                if requested.is_some() {
                    break;
                }
            }
        }
    });
    inventory
}

// ----- Controller -----

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS node_inventory(node_id TEXT PRIMARY KEY, hash TEXT NOT NULL, reported_at INTEGER NOT NULL, body TEXT NOT NULL); CREATE TABLE IF NOT EXISTS node_inventory_rescan(node_id TEXT PRIMARY KEY, requested_at INTEGER NOT NULL);")
        .map_err(|e| e.to_string())
}

fn array_at_most(report: &Value, key: &str, max: usize) -> Result<()> {
    match report.get(key) {
        Some(Value::Array(items)) if items.len() <= max => Ok(()),
        Some(Value::Array(_)) => Err(format!("inventory.{key} lists more than {max} entries")),
        _ => Err(format!("inventory.{key} must be a list")),
    }
}

/// Checks a worker's report and returns its hash; the error names what to fix.
pub fn validate(report: &Value) -> Result<String> {
    if !report.is_object() {
        return Err("inventory must be an object".into());
    }
    if report.to_string().len() > MAX_REPORT_BYTES {
        return Err(format!("inventory exceeds {MAX_REPORT_BYTES} bytes"));
    }
    if report["version"].as_u64() != Some(FORMAT_VERSION) {
        return Err(format!(
            "inventory.version must be {FORMAT_VERSION}; update the worker or the controller"
        ));
    }
    if !report["machine"].is_object() {
        return Err("inventory.machine must be an object".into());
    }
    array_at_most(report, "agents", 32)?;
    array_at_most(report, "tools", 64)?;
    array_at_most(report, "apps", 64)?;
    array_at_most(report, "repositories", MAX_REPOSITORIES)?;
    report["hash"]
        .as_str()
        .filter(|h| !h.is_empty() && h.len() <= 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_owned)
        .ok_or_else(|| "inventory.hash must be a hexadecimal digest".into())
}

/// Stores the heartbeat's optional `inventory` and clears a rescan request it answers.
/// Returns the reason a report was rejected, without failing the heartbeat.
pub fn accept_from_heartbeat(
    db: &Connection,
    node: &str,
    heartbeat: &Value,
    at: i64,
) -> Option<String> {
    let report = heartbeat.get("inventory").filter(|r| !r.is_null())?;
    let result = validate(report).and_then(|hash| {
        let mut body = report.clone();
        if let Some(object) = body.as_object_mut() {
            object.remove("hash");
            object.remove("rescan_answered");
        }
        // Why: only a report scanned for the request clears it; a cached report resent after a
        // failed heartbeat must not end a rescan the worker has not seen yet.
        let answered = report["rescan_answered"].as_i64();
        db.execute(
            "INSERT INTO node_inventory(node_id,hash,reported_at,body) VALUES(?1,?2,?3,?4) ON CONFLICT(node_id) DO UPDATE SET hash=excluded.hash,reported_at=excluded.reported_at,body=excluded.body",
            params![node, hash, at, body.to_string()],
        )
        .and_then(|_| match answered {
            Some(answered) => db.execute(
                "DELETE FROM node_inventory_rescan WHERE node_id=?1 AND requested_at<=?2",
                params![node, answered],
            ),
            None => Ok(0),
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
    });
    result.err()
}

/// Fields for the heartbeat reply: the stored hash and any pending rescan request.
pub fn reply_fields(db: &Connection, node: &str, reply: &mut Value) -> Result<()> {
    let sql = |e: rusqlite::Error| e.to_string();
    let hash: Option<String> = db
        .query_row(
            "SELECT hash FROM node_inventory WHERE node_id=?1",
            [node],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?;
    let requested: Option<i64> = db
        .query_row(
            "SELECT requested_at FROM node_inventory_rescan WHERE node_id=?1",
            [node],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?;
    if let Some(hash) = hash {
        reply["inventory_hash"] = json!(hash);
    }
    if let Some(requested) = requested {
        reply["inventory_rescan"] = json!(requested);
    }
    Ok(())
}

fn node_id(body: &Value) -> Result<&str> {
    body["node_id"]
        .as_str()
        .filter(|n| !n.is_empty() && n.len() <= 128)
        .ok_or_else(|| "node_id is required".into())
}

/// `POST /api/nodes/inventory {node_id}` and `POST /api/nodes/rescan {node_id}`.
pub fn handle(
    db: &Connection,
    method: &Method,
    path: &str,
    body: &Value,
    at: i64,
) -> Result<Option<Value>> {
    if method != Method::POST {
        return Ok(None);
    }
    let sql = |e: rusqlite::Error| e.to_string();
    match path {
        "/api/nodes/inventory" => {
            let node = node_id(body)?;
            let stored: Option<(i64, String)> = db
                .query_row(
                    "SELECT reported_at,body FROM node_inventory WHERE node_id=?1",
                    [node],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(sql)?;
            let requested: Option<i64> = db
                .query_row(
                    "SELECT requested_at FROM node_inventory_rescan WHERE node_id=?1",
                    [node],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql)?;
            let (reported_at, inventory) = match stored {
                Some((at, body)) => (
                    json!(at),
                    serde_json::from_str(&body).map_err(|e| e.to_string())?,
                ),
                None => (Value::Null, Value::Null),
            };
            Ok(Some(
                json!({"node_id":node,"reported_at":reported_at,"inventory":inventory,"rescan_requested_at":requested,"now":at}),
            ))
        }
        "/api/nodes/rescan" => {
            let node = node_id(body)?;
            let known: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM nodes WHERE id=?1)",
                    [node],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            if !known {
                return Err("Unknown node; refresh Nodes and try again".into());
            }
            db.execute(
                "INSERT INTO node_inventory_rescan(node_id,requested_at) VALUES(?1,?2) ON CONFLICT(node_id) DO UPDATE SET requested_at=excluded.requested_at",
                params![node, at],
            )
            .map_err(sql)?;
            Ok(Some(json!({"ok":true,"requested_at":at})))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct FakeProbe {
        programs: HashMap<&'static str, (&'static str, &'static str)>,
        paths: HashSet<PathBuf>,
        bundles: HashMap<PathBuf, &'static str>,
        children: HashMap<PathBuf, Vec<PathBuf>>,
        git: HashMap<(PathBuf, String), &'static str>,
        env: HashMap<&'static str, PathBuf>,
    }

    impl Probe for FakeProbe {
        fn locate(&self, program: &str) -> Option<PathBuf> {
            self.programs
                .get(program)
                .map(|(dir, _)| PathBuf::from(dir))
        }
        fn output(&self, program: &Path, _args: &[&str]) -> Option<String> {
            let name = program.file_name()?.to_str()?;
            self.programs.get(name).map(|(_, out)| (*out).to_owned())
        }
        fn exists(&self, path: &Path) -> bool {
            self.paths.contains(path)
        }
        fn bundle_version(&self, app: &Path) -> Option<String> {
            self.bundles.get(app).map(|v| (*v).to_owned())
        }
        fn children(&self, dir: &Path) -> Vec<PathBuf> {
            self.children.get(dir).cloned().unwrap_or_default()
        }
        fn git(&self, repo: &Path, args: &[&str]) -> Option<String> {
            self.git
                .get(&(repo.to_path_buf(), args.join(" ")))
                .map(|v| (*v).to_owned())
        }
        fn env_dir(&self, name: &str) -> Option<PathBuf> {
            self.env.get(name).cloned()
        }
    }

    fn mac_probe() -> FakeProbe {
        let mut p = FakeProbe::default();
        p.programs
            .insert("claude", ("/Users/w/.local/bin", "2.4.1 (Claude Code)"));
        p.programs.insert("git", ("/usr/bin", "git version 2.47.1"));
        p.programs.insert(
            "rustc",
            ("/Users/w/.cargo/bin", "rustc 1.95.0 (abc 2026-10-01)"),
        );
        p.programs
            .insert("python3", ("/opt/homebrew/bin", "Python 3.13.5"));
        p.programs.insert("python", ("/usr/bin", "Python 2.7.18"));
        p.programs.insert("node", ("/opt/homebrew/bin", "v24.11.0"));
        p.paths.insert(PathBuf::from("/Applications/Xcode.app"));
        p.paths
            .insert(PathBuf::from("/Users/w/Applications/Cursor.app"));
        p.bundles
            .insert(PathBuf::from("/Applications/Xcode.app"), "26.1");
        p.env.insert("HOME", PathBuf::from("/Users/w"));
        let root = PathBuf::from("/Users/w/projects");
        let monti = root.join("monti");
        let xenia = root.join("xenia");
        let xenia_repo = xenia.join("xenia");
        p.children
            .insert(root.clone(), vec![monti.clone(), xenia.clone()]);
        p.children.insert(xenia.clone(), vec![xenia_repo.clone()]);
        p.paths.insert(monti.join(".git"));
        p.paths.insert(xenia_repo.join(".git"));
        let g = |repo: &Path, args: &str| (repo.to_path_buf(), args.to_owned());
        p.git.insert(
            g(&monti, "config --get remote.origin.url"),
            "https://dalbrecht:ghp_secret@github.com/dalbrecht/monti.git",
        );
        p.git
            .insert(g(&monti, "rev-parse --abbrev-ref HEAD"), "main");
        p.git.insert(
            g(&monti, "status --porcelain --untracked-files=normal"),
            " M src/a.rs\n?? b.txt",
        );
        p.git.insert(
            g(&monti, "rev-list --left-right --count @{upstream}...HEAD"),
            "3\t1",
        );
        p.git
            .insert(g(&xenia_repo, "rev-parse --abbrev-ref HEAD"), "main");
        p.git.insert(
            g(&xenia_repo, "status --porcelain --untracked-files=normal"),
            "",
        );
        p
    }

    #[test]
    fn should_read_versions_from_common_tool_output() {
        assert_eq!(
            first_version("git version 2.47.1").as_deref(),
            Some("2.47.1")
        );
        assert_eq!(first_version("v24.11.0").as_deref(), Some("24.11.0"));
        assert_eq!(
            first_version("rustc 1.95.0 (abc 2026-10-01)").as_deref(),
            Some("1.95.0")
        );
        assert_eq!(
            first_version("2.4.1 (Claude Code)").as_deref(),
            Some("2.4.1")
        );
        assert_eq!(
            first_version("Docker version 28.1.1, build 4eba377").as_deref(),
            Some("28.1.1")
        );
        assert_eq!(
            first_version("go version go1.24.7 linux/amd64").as_deref(),
            Some("1.24.7")
        );
        assert_eq!(first_version("no version here"), None);
    }

    #[test]
    fn should_strip_credentials_from_remote_urls() {
        assert_eq!(
            sanitize_remote("https://user:tok@github.com/a/b.git"),
            "https://github.com/a/b.git"
        );
        assert_eq!(
            sanitize_remote("https://github.com/a/b.git"),
            "https://github.com/a/b.git"
        );
        assert_eq!(
            sanitize_remote("git@github.com:a/b.git"),
            "git@github.com:a/b.git"
        );
        assert_eq!(
            sanitize_remote("ssh://git@host:22/a/b"),
            "ssh://host:22/a/b"
        );
    }

    #[test]
    fn should_collect_agents_tools_apps_and_repositories_on_macos() {
        let probe = mac_probe();
        let root = PathBuf::from("/Users/w/projects");
        let report = collect("macos", &root, json!({"os":"macos"}), &probe);
        assert_eq!(report["version"], 1);
        assert_eq!(
            report["agents"],
            json!([{"name":"Claude Code","program":"claude","version":"2.4.1","path":"/Users/w/.local/bin"}])
        );
        let tools: Vec<(&str, &str)> = report["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| (t["name"].as_str().unwrap(), t["version"].as_str().unwrap()))
            .collect();
        assert_eq!(
            tools,
            vec![
                ("Git", "2.47.1"),
                ("Rust", "1.95.0"),
                ("Node", "24.11.0"),
                ("Python", "3.13.5")
            ]
        );
        assert_eq!(
            report["apps"],
            json!([{"name":"Xcode","version":"26.1"},{"name":"Cursor","version":null}])
        );
        let repos = report["repositories"].as_array().unwrap();
        assert_eq!(repos.len(), 2);
        assert_eq!(
            repos[0],
            json!({"project":"monti","repository":"monti","remote":"https://github.com/dalbrecht/monti.git","branch":"main","changed_files":2,"ahead":1,"behind":3,"usable":false})
        );
        assert_eq!(repos[1]["project"], "xenia");
        assert_eq!(repos[1]["usable"], true);
        assert_eq!(repos[1]["repository"], "xenia");
        assert_eq!(repos[1]["remote"], Value::Null);
        assert_eq!(repos[1]["changed_files"], 0);
        assert!(!report.to_string().contains("ghp_secret"));
    }

    #[test]
    fn should_find_windows_apps_in_known_folders() {
        let mut probe = FakeProbe::default();
        let local = PathBuf::from(r"C:\Users\d\AppData\Local");
        let program_files = PathBuf::from(r"C:\Program Files");
        probe.env.insert("LOCALAPPDATA", local.clone());
        probe.env.insert("ProgramFiles", program_files.clone());
        probe
            .paths
            .insert(local.join(r"Programs\Microsoft VS Code\Code.exe"));
        probe
            .paths
            .insert(program_files.join(r"Microsoft Visual Studio\2022\Community"));
        let rider = program_files
            .join("JetBrains")
            .join("JetBrains Rider 2025.3");
        probe
            .children
            .insert(program_files.join("JetBrains"), vec![rider.clone()]);
        probe.paths.insert(rider);
        let report = collect("windows", Path::new(r"C:\p"), json!({}), &probe);
        let names: Vec<&str> = report["apps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "Visual Studio Code",
                "Visual Studio 2022 Community",
                "JetBrains Rider 2025.3"
            ]
        );
    }

    #[test]
    fn should_find_linux_editors_on_path() {
        let mut probe = FakeProbe::default();
        probe.programs.insert("code", ("/usr/bin", ""));
        let report = collect("linux", Path::new("/p"), json!({}), &probe);
        assert_eq!(
            report["apps"],
            json!([{"name":"Visual Studio Code","version":null}])
        );
    }

    #[test]
    fn should_cap_repositories() {
        let mut probe = FakeProbe::default();
        let root = PathBuf::from("/r");
        let dirs: Vec<PathBuf> = (0..MAX_REPOSITORIES + 5)
            .map(|i| root.join(format!("p{i:03}")))
            .collect();
        for d in &dirs {
            probe.paths.insert(d.join(".git"));
        }
        probe.children.insert(root.clone(), dirs);
        let report = collect("linux", &root, json!({}), &probe);
        assert_eq!(
            report["repositories"].as_array().unwrap().len(),
            MAX_REPOSITORIES
        );
    }

    #[test]
    fn should_send_until_the_controller_echoes_the_hash() {
        let inventory = Inventory::default();
        assert!(
            inventory.for_heartbeat(None).is_none(),
            "nothing before the first scan"
        );
        let report =
            json!({"version":1,"machine":{},"agents":[],"tools":[],"apps":[],"repositories":[]});
        inventory.store(report.clone(), None);
        let sent = inventory.for_heartbeat(None).unwrap();
        let digest = sent["hash"].as_str().unwrap().to_owned();
        assert_eq!(digest, hash(&report));
        assert!(
            inventory.for_heartbeat(Some("other")).is_some(),
            "resent while unacknowledged"
        );
        assert!(
            inventory.for_heartbeat(Some(&digest)).is_none(),
            "quiet once acknowledged"
        );
    }

    #[test]
    fn should_rescan_once_per_request_and_send_even_when_unchanged() {
        let inventory = Inventory::default();
        let report = json!({"version":1});
        inventory.store(report.clone(), None);
        let digest = hash(&report);
        inventory.on_rescan_request(Some(7));
        assert_eq!(inventory.take_rescan(), Some(7));
        inventory.on_rescan_request(Some(7));
        assert_eq!(
            inventory.take_rescan(),
            None,
            "the same request is handled once"
        );
        // Resent before the requested scan finishes: it does not claim to answer it.
        inventory.resend_after_failure();
        assert!(inventory
            .for_heartbeat(Some(&digest))
            .unwrap()
            .get("rescan_answered")
            .is_none());
        inventory.store(report, Some(7));
        assert_eq!(
            inventory.for_heartbeat(Some(&digest)).unwrap()["rescan_answered"],
            7,
            "a requested scan is always sent and names its request"
        );
        assert!(inventory.for_heartbeat(Some(&digest)).is_none());
        inventory.on_rescan_request(None);
        assert_eq!(inventory.take_rescan(), None);
        inventory.resend_after_failure();
        assert!(
            inventory.for_heartbeat(Some(&digest)).is_some(),
            "resent after a failed heartbeat"
        );
    }

    fn controller() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE nodes(id TEXT PRIMARY KEY); INSERT INTO nodes VALUES('mini');",
        )
        .unwrap();
        setup(&db).unwrap();
        db
    }

    fn valid_report() -> Value {
        json!({"version":1,"machine":{"os":"macos"},"agents":[],"tools":[],"apps":[],"repositories":[],"hash":"abc123"})
    }

    #[test]
    fn should_reject_malformed_reports_with_a_named_field() {
        assert!(validate(&json!([])).unwrap_err().contains("object"));
        let mut r = valid_report();
        r["version"] = json!(2);
        assert!(validate(&r).unwrap_err().contains("inventory.version"));
        let mut r = valid_report();
        r["machine"] = json!("x");
        assert!(validate(&r).unwrap_err().contains("inventory.machine"));
        let mut r = valid_report();
        r["tools"] = json!({});
        assert!(validate(&r).unwrap_err().contains("inventory.tools"));
        let mut r = valid_report();
        r["apps"] = json!(vec![json!({}); 65]);
        assert!(validate(&r).unwrap_err().contains("more than 64"));
        let mut r = valid_report();
        r["hash"] = json!("not hex!");
        assert!(validate(&r).unwrap_err().contains("inventory.hash"));
        let mut r = valid_report();
        r["machine"]["pad"] = json!("x".repeat(MAX_REPORT_BYTES));
        assert!(validate(&r).unwrap_err().contains("exceeds"));
        assert_eq!(validate(&valid_report()).unwrap(), "abc123");
    }

    #[test]
    fn should_store_reports_serve_them_and_answer_rescans() {
        let db = controller();
        let mut reply = json!({});
        reply_fields(&db, "mini", &mut reply).unwrap();
        assert_eq!(reply, json!({}));
        let empty = handle(
            &db,
            &Method::POST,
            "/api/nodes/inventory",
            &json!({"node_id":"mini"}),
            5,
        )
        .unwrap()
        .unwrap();
        assert_eq!(empty["inventory"], Value::Null);

        handle(
            &db,
            &Method::POST,
            "/api/nodes/rescan",
            &json!({"node_id":"mini"}),
            10,
        )
        .unwrap();
        let mut reply = json!({});
        reply_fields(&db, "mini", &mut reply).unwrap();
        assert_eq!(reply["inventory_rescan"], 10);

        // A cached report (no rescan_answered) is stored but leaves the request open.
        assert_eq!(
            accept_from_heartbeat(&db, "mini", &json!({"inventory":valid_report()}), 11),
            None
        );
        let mut reply = json!({});
        reply_fields(&db, "mini", &mut reply).unwrap();
        assert_eq!(reply["inventory_rescan"], 10);
        let mut answer = valid_report();
        answer["rescan_answered"] = json!(10);
        assert_eq!(
            accept_from_heartbeat(&db, "mini", &json!({"inventory":answer}), 12),
            None
        );
        let mut reply = json!({});
        reply_fields(&db, "mini", &mut reply).unwrap();
        assert_eq!(
            reply,
            json!({"inventory_hash":"abc123"}),
            "the report answered the rescan"
        );

        let served = handle(
            &db,
            &Method::POST,
            "/api/nodes/inventory",
            &json!({"node_id":"mini"}),
            20,
        )
        .unwrap()
        .unwrap();
        assert_eq!(served["reported_at"], 12);
        assert_eq!(served["inventory"]["machine"]["os"], "macos");
        assert!(served["inventory"].get("hash").is_none());
        assert!(served["inventory"].get("rescan_answered").is_none());
        assert_eq!(served["rescan_requested_at"], Value::Null);
    }

    #[test]
    fn should_keep_a_newer_rescan_request_and_report_rejections() {
        let db = controller();
        let mut older = valid_report();
        older["rescan_answered"] = json!(20);
        handle(
            &db,
            &Method::POST,
            "/api/nodes/rescan",
            &json!({"node_id":"mini"}),
            30,
        )
        .unwrap();
        assert_eq!(
            accept_from_heartbeat(&db, "mini", &json!({"inventory":older}), 40),
            None
        );
        let mut reply = json!({});
        reply_fields(&db, "mini", &mut reply).unwrap();
        assert_eq!(
            reply["inventory_rescan"], 30,
            "an older report does not answer a newer request"
        );
        let error =
            accept_from_heartbeat(&db, "mini", &json!({"inventory":{"version":9}}), 40).unwrap();
        assert!(error.contains("inventory.version"));
        assert_eq!(accept_from_heartbeat(&db, "mini", &json!({}), 40), None);
    }

    #[test]
    fn should_refuse_unknown_nodes_and_other_routes() {
        let db = controller();
        assert!(handle(
            &db,
            &Method::POST,
            "/api/nodes/rescan",
            &json!({"node_id":"ghost"}),
            1
        )
        .unwrap_err()
        .contains("Unknown node"));
        assert!(
            handle(&db, &Method::POST, "/api/nodes/inventory", &json!({}), 1)
                .unwrap_err()
                .contains("node_id")
        );
        assert!(
            handle(&db, &Method::GET, "/api/nodes/inventory", &json!({}), 1)
                .unwrap()
                .is_none()
        );
        assert!(handle(&db, &Method::POST, "/api/other", &json!({}), 1)
            .unwrap()
            .is_none());
    }

    #[test]
    fn should_run_a_real_command_and_time_out_cleanly() {
        let probe = SystemProbe;
        #[cfg(unix)]
        {
            let dir = probe.locate("sh").expect("sh on PATH");
            assert_eq!(
                probe
                    .output(&dir.join("sh"), &["-c", "echo 'tool 1.2.3'; echo second"])
                    .as_deref(),
                Some("tool 1.2.3")
            );
            assert_eq!(probe.output(&dir.join("sh"), &["-c", "exit 3"]), None);
        }
        assert!(probe.children(Path::new("/definitely/not/here")).is_empty());
        assert_eq!(
            probe.bundle_version(Path::new("/definitely/not/here.app")),
            None
        );
    }
}
