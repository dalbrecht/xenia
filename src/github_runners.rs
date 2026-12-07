//! GitHub Actions self-hosted runners on a worker's machine: report them and start or
//! stop their services when the operator asks.
//!
//! Node-local permission: only runner directories listed in `XENIA_GITHUB_RUNNERS` on the
//! machine itself are reported or controlled. The controller can ask; it cannot add a runner.
use hyper::Method;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Result<T> = std::result::Result<T, String>;

/// How often a worker re-reads its runners' service state.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(30);
/// Most runners one node may report.
pub const MAX_RUNNERS: usize = 32;
/// A command the worker has not answered within this many seconds is marked failed.
pub const COMMAND_TIMEOUT_SECONDS: i64 = 180;

/// One configured runner.
#[derive(Debug, Clone, PartialEq)]
pub struct Runner {
    /// The runner's name on GitHub (`agentName` in `.runner`).
    pub name: String,
    /// Repository or organization it serves (`gitHubUrl`).
    pub url: String,
    /// Its directory, holding `.runner`, `.service` and `svc.sh`.
    pub dir: PathBuf,
    /// Service identifier written by `svc.sh install` (`.service`), if installed.
    pub service: Option<String>,
}

/// Reads a runner directory's `.runner` and `.service` files.
pub fn read_runner(dir: &Path) -> Result<Runner> {
    let text = std::fs::read_to_string(dir.join(".runner"))
        .map_err(|e| format!("{}: no readable .runner file ({e})", dir.display()))?;
    // Why: the runner writes `.runner` with a UTF-8 byte-order mark on Windows.
    let config: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| format!("{}: .runner is not valid JSON", dir.display()))?;
    let name = config["agentName"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or_else(|| format!("{}: .runner has no agentName", dir.display()))?;
    let service = std::fs::read_to_string(dir.join(".service"))
        .ok()
        .map(|s| s.trim_start_matches('\u{feff}').trim().to_owned())
        .filter(|s| !s.is_empty());
    Ok(Runner {
        name: name.to_owned(),
        url: config["gitHubUrl"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(256)
            .collect(),
        dir: dir.to_path_buf(),
        service,
    })
}

/// The runner directories this machine allows, from `XENIA_GITHUB_RUNNERS` (a path list).
pub fn configured_dirs() -> Vec<PathBuf> {
    std::env::var_os("XENIA_GITHUB_RUNNERS")
        .map(|v| {
            std::env::split_paths(&v)
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// What a service manager said about a runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    Stopped,
    NotInstalled,
    Unknown,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Stopped => "stopped",
            State::NotInstalled => "not_installed",
            State::Unknown => "unknown",
        }
    }
}

/// Reads `svc.sh status` output on macOS: `Started:` with a PID line, or `Stopped`.
pub fn parse_launchd_status(output: &str) -> State {
    if output.contains("not installed") {
        State::NotInstalled
    } else if output.contains("Started:") {
        State::Running
    } else if output.contains("Stopped") {
        State::Stopped
    } else {
        State::Unknown
    }
}

/// Reads `systemctl is-active` output.
pub fn parse_systemd_status(output: &str) -> State {
    match output.trim() {
        "active" | "activating" | "reloading" => State::Running,
        "inactive" | "failed" | "deactivating" => State::Stopped,
        _ => State::Unknown,
    }
}

/// Reads `sc.exe query` output.
pub fn parse_windows_status(output: &str) -> State {
    if output.contains("1060") {
        State::NotInstalled
    } else if output.contains("RUNNING") || output.contains("START_PENDING") {
        State::Running
    } else if output.contains("STOPPED") || output.contains("STOP_PENDING") {
        State::Stopped
    } else {
        State::Unknown
    }
}

/// The program and arguments that query, start or stop a runner on `os`.
pub fn service_command(os: &str, runner: &Runner, action: &str) -> Option<(String, Vec<String>)> {
    match os {
        "macos" => Some(("./svc.sh".into(), vec![action.into()])),
        "linux" => {
            let unit = runner.service.clone()?;
            Some(if action == "status" {
                ("systemctl".into(), vec!["is-active".into(), unit])
            } else {
                // Why: system units need root; `-n` fails at once instead of prompting.
                (
                    "sudo".into(),
                    vec!["-n".into(), "systemctl".into(), action.into(), unit],
                )
            })
        }
        "windows" => {
            let service = runner.service.clone()?;
            let verb = if action == "status" { "query" } else { action };
            Some(("sc.exe".into(), vec![verb.into(), service]))
        }
        _ => None,
    }
}

fn run(runner: &Runner, action: &str) -> Result<String> {
    let os = std::env::consts::OS;
    let (program, args) = service_command(os, runner, action)
        .ok_or("The runner service is not installed; run svc.sh install on this machine")?;
    let output = Command::new(&program)
        .args(&args)
        .current_dir(&runner.dir)
        .output()
        .map_err(|e| format!("Could not run {program}: {e}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // Why: `systemctl is-active` exits non-zero for a stopped unit; its output still answers.
    if action == "status" || output.status.success() {
        Ok(text)
    } else {
        Err(format!(
            "{program} {action} failed: {}",
            text.trim().chars().take(300).collect::<String>()
        ))
    }
}

fn state_of(runner: &Runner) -> State {
    let os = std::env::consts::OS;
    if os != "macos" && runner.service.is_none() {
        return State::NotInstalled;
    }
    match (os, run(runner, "status")) {
        ("macos", Ok(out)) => parse_launchd_status(&out),
        ("linux", Ok(out)) => parse_systemd_status(&out),
        ("windows", Ok(out)) => parse_windows_status(&out),
        _ => State::Unknown,
    }
}

/// The report for one runner, as sent in the heartbeat.
pub fn report(runner: &Runner, state: State) -> Value {
    json!({"name":runner.name,"url":runner.url,"state":state.as_str()})
}

/// Worker side: refreshes runner state in the background and executes commands.
#[derive(Clone, Default)]
pub struct Agent {
    dirs: Vec<PathBuf>,
    report: Arc<Mutex<Option<Value>>>,
    results: Arc<Mutex<Vec<Value>>>,
}

impl Agent {
    /// Starts refreshing the runners in `dirs`; with none configured, it reports nothing.
    pub fn spawn(dirs: Vec<PathBuf>) -> Self {
        let agent = Agent {
            dirs,
            ..Agent::default()
        };
        if !agent.dirs.is_empty() {
            let background = agent.clone();
            std::thread::spawn(move || loop {
                background.refresh();
                std::thread::sleep(REFRESH_INTERVAL);
            });
        }
        agent
    }

    fn runners(&self) -> Vec<std::result::Result<Runner, String>> {
        self.dirs
            .iter()
            .take(MAX_RUNNERS)
            .map(|d| read_runner(d))
            .collect()
    }

    fn refresh(&self) {
        let list: Vec<Value> = self
            .runners()
            .into_iter()
            .map(|r| match r {
                Ok(runner) => report(&runner, state_of(&runner)),
                Err(error) => {
                    eprintln!("GitHub runner: {error}");
                    Value::Null
                }
            })
            .filter(|v| !v.is_null())
            .collect();
        if let Ok(mut slot) = self.report.lock() {
            *slot = Some(Value::Array(list));
        }
    }

    /// The newest runner list, once per refresh.
    pub fn take_report(&self) -> Option<Value> {
        self.report.lock().ok().and_then(|mut slot| slot.take())
    }

    /// Finished command results, each sent once.
    pub fn take_results(&self) -> Vec<Value> {
        self.results
            .lock()
            .map(|mut r| std::mem::take(&mut *r))
            .unwrap_or_default()
    }

    /// Puts back results a failed heartbeat did not deliver.
    pub fn return_results(&self, undelivered: Vec<Value>) {
        if let Ok(mut results) = self.results.lock() {
            results.extend(undelivered);
        }
    }

    /// Runs the controller's start and stop requests on a separate thread.
    pub fn execute(&self, commands: &Value) {
        let Some(commands) = commands.as_array().filter(|c| !c.is_empty()) else {
            return;
        };
        let (agent, commands) = (self.clone(), commands.clone());
        std::thread::spawn(move || {
            for command in commands {
                let outcome = agent.perform(&command);
                if let Ok(mut results) = agent.results.lock() {
                    results.push(
                        json!({"id":command["id"],"ok":outcome.is_ok(),"error":outcome.err()}),
                    );
                }
            }
            agent.refresh();
        });
    }

    fn perform(&self, command: &Value) -> Result<()> {
        let action = command["action"]
            .as_str()
            .filter(|a| matches!(*a, "start" | "stop"))
            .ok_or("Unknown runner action")?;
        let name = command["runner"].as_str().unwrap_or("");
        let runner = self
            .runners()
            .into_iter()
            .flatten()
            .find(|r| r.name == name)
            .ok_or("This runner is not listed in XENIA_GITHUB_RUNNERS on the machine")?;
        run(&runner, action).map(|_| ())
    }
}

// ---------- Controller side ----------

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS runner_commands(id TEXT PRIMARY KEY, node_id TEXT NOT NULL, runner TEXT NOT NULL, action TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'pending', error TEXT, created INTEGER NOT NULL, finished INTEGER); CREATE INDEX IF NOT EXISTS runner_commands_node ON runner_commands(node_id,state);")
        .map_err(|e| e.to_string())?;
    if let Err(e) = db.execute(
        "ALTER TABLE nodes ADD COLUMN github_runners TEXT NOT NULL DEFAULT '[]'",
        [],
    ) {
        if !e.to_string().contains("duplicate column name") {
            return Err(e.to_string());
        }
    }
    Ok(())
}

fn short(v: &Value, key: &str) -> Result<String> {
    v[key]
        .as_str()
        .filter(|s| s.len() <= 256)
        .map(str::to_owned)
        .ok_or_else(|| format!("github_runners.{key} must be text up to 256 bytes"))
}

/// Checks a worker's runner list.
pub fn validate_report(v: &Value) -> Result<Value> {
    let list = v.as_array().ok_or("github_runners must be a list")?;
    if list.len() > MAX_RUNNERS {
        return Err(format!("At most {MAX_RUNNERS} GitHub runners per node"));
    }
    let mut out = Vec::new();
    for runner in list {
        let state = short(runner, "state")?;
        if !matches!(
            state.as_str(),
            "running" | "stopped" | "not_installed" | "unknown"
        ) {
            return Err("github_runners.state is not a known state".into());
        }
        let name = short(runner, "name")?;
        if name.is_empty() {
            return Err("github_runners.name must not be empty".into());
        }
        out.push(json!({"name":name,"url":short(runner,"url")?,"state":state}));
    }
    Ok(Value::Array(out))
}

/// Handles a heartbeat's runner fields; returns commands to hand to the worker and, if the
/// report was rejected, why. Never fails the heartbeat for a bad runner report.
pub fn on_heartbeat(
    db: &Connection,
    node: &str,
    v: &Value,
    at: i64,
) -> Result<(Value, Option<String>)> {
    let sql = |e: rusqlite::Error| e.to_string();
    let mut rejected = None;
    if let Some(reported) = v.get("github_runners").filter(|r| !r.is_null()) {
        match validate_report(reported) {
            Ok(list) => {
                db.execute(
                    "UPDATE nodes SET github_runners=?2 WHERE id=?1",
                    params![node, list.to_string()],
                )
                .map_err(sql)?;
            }
            Err(error) => rejected = Some(error),
        }
    }
    if let Some(results) = v.get("runner_results").and_then(Value::as_array) {
        for result in results.iter().take(64) {
            let ok = result["ok"] == true;
            let error: Option<String> = result["error"]
                .as_str()
                .map(|e| e.chars().take(500).collect());
            db.execute(
                "UPDATE runner_commands SET state=?3,error=?4,finished=?5 WHERE id=?1 AND node_id=?2 AND state='sent'",
                params![result["id"].as_str().unwrap_or(""), node, if ok { "done" } else { "failed" }, error, at],
            )
            .map_err(sql)?;
        }
    }
    db.execute(
        "UPDATE runner_commands SET state='failed',error='The machine did not answer; check its Xenia worker is running',finished=?2 WHERE node_id=?1 AND state IN ('pending','sent') AND created<?3",
        params![node, at, at - COMMAND_TIMEOUT_SECONDS],
    )
    .map_err(sql)?;
    let commands = crate::list_params(
        db,
        "SELECT id,runner,action FROM runner_commands WHERE node_id=?1 AND state='pending' ORDER BY created",
        &["id", "runner", "action"],
        [node],
    )?;
    db.execute(
        "UPDATE runner_commands SET state='sent' WHERE node_id=?1 AND state='pending'",
        [node],
    )
    .map_err(sql)?;
    Ok((commands, rejected))
}

/// Operator routes: `GET /api/github-runners` and `POST /api/github-runners/control`.
pub fn handle(
    db: &Connection,
    method: &Method,
    path: &str,
    v: &Value,
    at: i64,
) -> Result<Option<Value>> {
    let sql = |e: rusqlite::Error| e.to_string();
    match (method, path) {
        (&Method::GET, "/api/github-runners") => {
            let mut nodes = crate::list_params(
                db,
                "SELECT id,name,github_runners FROM nodes ORDER BY name",
                &["node_id", "name", "runners"],
                [],
            )?;
            for node in nodes.as_array_mut().into_iter().flatten() {
                node["runners"] = serde_json::from_str(node["runners"].as_str().unwrap_or("[]"))
                    .unwrap_or(json!([]));
                node["commands"] = crate::list_params(
                    db,
                    "SELECT id,runner,action,state,error,created,finished FROM runner_commands WHERE node_id=?1 ORDER BY created DESC LIMIT 10",
                    &["id", "runner", "action", "state", "error", "created", "finished"],
                    [node["node_id"].as_str().unwrap_or("")],
                )?;
            }
            Ok(Some(json!({"nodes":nodes,"now":at})))
        }
        (&Method::POST, "/api/github-runners/control") => {
            let node = crate::field(v, "node_id")?;
            let runner = crate::field(v, "runner")?;
            let action = crate::field(v, "action")?;
            if !matches!(action, "start" | "stop") {
                return Err("action must be start or stop".into());
            }
            let reported: Option<String> = db
                .query_row(
                    "SELECT github_runners FROM nodes WHERE id=?1",
                    [node],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql)?;
            let reported = reported.ok_or("Node not found")?;
            let known = serde_json::from_str::<Value>(&reported)
                .ok()
                .and_then(|l| l.as_array().cloned())
                .unwrap_or_default()
                .iter()
                .any(|r| r["name"] == runner);
            if !known {
                return Err("That machine does not report this runner; list it in XENIA_GITHUB_RUNNERS there".into());
            }
            let busy: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM runner_commands WHERE node_id=?1 AND runner=?2 AND state IN ('pending','sent'))",
                    params![node, runner],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            if busy {
                return Err("A start or stop for this runner is already in progress".into());
            }
            let id = crate::id();
            db.execute(
                "INSERT INTO runner_commands(id,node_id,runner,action,created) VALUES(?1,?2,?3,?4,?5)",
                params![id, node, runner, action, at],
            )
            .map_err(sql)?;
            Ok(Some(json!({"id":id})))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE nodes(id TEXT PRIMARY KEY, name TEXT NOT NULL); INSERT INTO nodes VALUES('n','mini');").unwrap();
        setup(&db).unwrap();
        setup(&db).unwrap();
        db
    }

    struct Dir(PathBuf);
    impl Dir {
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn runner_dir(name: &str, service: Option<&str>) -> Dir {
        let dir = Dir(std::env::temp_dir().join(format!("xenia-runner-{}", crate::id())));
        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(
            dir.path().join(".runner"),
            format!(
                "\u{feff}{{\"agentName\":\"{name}\",\"gitHubUrl\":\"https://github.com/o/r\"}}"
            ),
        )
        .unwrap();
        if let Some(service) = service {
            std::fs::write(dir.path().join(".service"), format!("{service}\n")).unwrap();
        }
        dir
    }

    #[test]
    fn should_read_runner_files_including_a_byte_order_mark() {
        let dir = runner_dir("mac-arm64", Some("actions.runner.o-r.mac-arm64"));
        let runner = read_runner(dir.path()).unwrap();
        assert_eq!(runner.name, "mac-arm64");
        assert_eq!(runner.url, "https://github.com/o/r");
        assert_eq!(
            runner.service.as_deref(),
            Some("actions.runner.o-r.mac-arm64")
        );
        assert!(read_runner(Path::new("/nonexistent-xenia"))
            .unwrap_err()
            .contains(".runner"));
        std::fs::write(dir.path().join(".runner"), "{}").unwrap();
        assert!(read_runner(dir.path()).unwrap_err().contains("agentName"));
        std::fs::write(dir.path().join(".runner"), "nope").unwrap();
        assert!(read_runner(dir.path()).unwrap_err().contains("JSON"));
    }

    #[test]
    fn should_parse_each_service_manager() {
        assert_eq!(
            parse_launchd_status("\nStarted:\n123 0 actions.runner.x\n"),
            State::Running
        );
        assert_eq!(parse_launchd_status("\nStopped\n"), State::Stopped);
        assert_eq!(parse_launchd_status("not installed"), State::NotInstalled);
        assert_eq!(parse_launchd_status("??"), State::Unknown);
        assert_eq!(parse_systemd_status("active\n"), State::Running);
        assert_eq!(parse_systemd_status("inactive\n"), State::Stopped);
        assert_eq!(parse_systemd_status(""), State::Unknown);
        assert_eq!(parse_windows_status("STATE : 4 RUNNING"), State::Running);
        assert_eq!(parse_windows_status("STATE : 1 STOPPED"), State::Stopped);
        assert_eq!(
            parse_windows_status("[SC] OpenService FAILED 1060"),
            State::NotInstalled
        );
        assert_eq!(parse_windows_status(""), State::Unknown);
    }

    #[test]
    fn should_pick_the_service_command_per_platform() {
        let runner = read_runner(runner_dir("r", Some("unit")).path()).unwrap();
        assert_eq!(
            service_command("macos", &runner, "stop").unwrap(),
            ("./svc.sh".into(), vec!["stop".into()])
        );
        assert_eq!(
            service_command("linux", &runner, "start").unwrap().1,
            vec!["-n", "systemctl", "start", "unit"]
        );
        assert_eq!(
            service_command("linux", &runner, "status").unwrap().1,
            vec!["is-active", "unit"]
        );
        assert_eq!(
            service_command("windows", &runner, "status").unwrap(),
            ("sc.exe".into(), vec!["query".into(), "unit".into()])
        );
        let bare = Runner {
            service: None,
            ..runner
        };
        assert!(service_command("windows", &bare, "start").is_none());
        assert!(service_command("freebsd", &bare, "start").is_none());
    }

    #[test]
    fn should_validate_reports_and_name_the_field() {
        let good = json!([{"name":"r","url":"u","state":"running","extra":1}]);
        assert_eq!(
            validate_report(&good).unwrap(),
            json!([{"name":"r","url":"u","state":"running"}])
        );
        for (bad, field) in [
            (json!({}), "list"),
            (json!([{"name":"r","url":"u","state":"flying"}]), "state"),
            (json!([{"name":"","url":"u","state":"running"}]), "name"),
            (json!([{"name":"r","state":"running"}]), "url"),
            (
                Value::Array(vec![json!({"name":"r","url":"u","state":"running"}); 33]),
                "At most",
            ),
        ] {
            assert!(
                validate_report(&bad).unwrap_err().contains(field),
                "{field}"
            );
        }
    }

    #[test]
    fn should_queue_deliver_and_finish_commands() {
        let db = db();
        let control = |runner: &str, action: &str| {
            handle(
                &db,
                &Method::POST,
                "/api/github-runners/control",
                &json!({"node_id":"n","runner":runner,"action":action}),
                100,
            )
        };
        assert!(control("r", "start")
            .unwrap_err()
            .contains("does not report"));
        let (none, rejected) = on_heartbeat(
            &db,
            "n",
            &json!({"github_runners":[{"name":"r","url":"u","state":"stopped"}]}),
            90,
        )
        .unwrap();
        assert_eq!((none, rejected), (json!([]), None));
        assert!(control("r", "restart")
            .unwrap_err()
            .contains("start or stop"));
        assert!(handle(
            &db,
            &Method::POST,
            "/api/github-runners/control",
            &json!({"node_id":"x","runner":"r","action":"start"}),
            100
        )
        .unwrap_err()
        .contains("Node not found"));
        let id = control("r", "start").unwrap().unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(control("r", "stop")
            .unwrap_err()
            .contains("already in progress"));

        let (commands, _) = on_heartbeat(&db, "n", &json!({}), 110).unwrap();
        assert_eq!(commands, json!([{"id":id,"runner":"r","action":"start"}]));
        let (again, _) = on_heartbeat(&db, "n", &json!({}), 111).unwrap();
        assert_eq!(again, json!([]));
        on_heartbeat(&db, "n", &json!({"runner_results":[{"id":id,"ok":false,"error":"sudo: a password is required"}]}), 120).unwrap();

        let listed = handle(&db, &Method::GET, "/api/github-runners", &json!({}), 130)
            .unwrap()
            .unwrap();
        let node = &listed["nodes"][0];
        assert_eq!(node["runners"][0]["state"], "stopped");
        assert_eq!(node["commands"][0]["state"], "failed");
        assert_eq!(node["commands"][0]["error"], "sudo: a password is required");

        let second = control("r", "start").unwrap().unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        on_heartbeat(&db, "n", &json!({}), 140).unwrap();
        on_heartbeat(
            &db,
            "n",
            &json!({"runner_results":[{"id":second,"ok":true,"error":null}]}),
            150,
        )
        .unwrap();
        let third = control("r", "stop").unwrap().unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        on_heartbeat(&db, "n", &json!({}), 100 + COMMAND_TIMEOUT_SECONDS + 200).unwrap();
        let listed = handle(&db, &Method::GET, "/api/github-runners", &json!({}), 0)
            .unwrap()
            .unwrap();
        let states: Vec<_> = listed["nodes"][0]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["id"].as_str().unwrap().to_owned(),
                    c["state"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        assert!(states.contains(&(second, "done".into())));
        assert!(states.contains(&(third, "failed".into())));
        assert!(handle(&db, &Method::GET, "/api/state", &json!({}), 0)
            .unwrap()
            .is_none());
    }

    #[test]
    fn should_keep_the_heartbeat_when_a_report_is_bad() {
        let db = db();
        let (_, rejected) = on_heartbeat(&db, "n", &json!({"github_runners":"nope"}), 1).unwrap();
        assert!(rejected.unwrap().contains("list"));
    }

    #[test]
    fn should_report_and_refuse_unlisted_runners_on_the_worker() {
        let dir = runner_dir("r", None);
        let agent = Agent {
            dirs: vec![
                dir.path().to_path_buf(),
                PathBuf::from("/nonexistent-xenia"),
            ],
            ..Agent::default()
        };
        agent.refresh();
        let report = agent.take_report().unwrap();
        assert_eq!(report.as_array().unwrap().len(), 1);
        assert_eq!(report[0]["name"], "r");
        assert!(agent.take_report().is_none());
        assert!(agent
            .perform(&json!({"runner":"other","action":"start"}))
            .unwrap_err()
            .contains("XENIA_GITHUB_RUNNERS"));
        assert!(agent
            .perform(&json!({"runner":"r","action":"restart"}))
            .unwrap_err()
            .contains("Unknown"));
        agent.execute(&json!([{"id":"c1","runner":"other","action":"stop"}]));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut results = Vec::new();
        while results.is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            results = agent.take_results();
        }
        assert_eq!(results[0]["id"], "c1");
        assert_eq!(results[0]["ok"], false);
        agent.return_results(results);
        assert_eq!(agent.take_results().len(), 1);
        agent.execute(&json!([]));
        assert!(Agent::spawn(Vec::new()).take_report().is_none());
    }
}
