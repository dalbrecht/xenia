//! The worker's local control channel, for `xenia worker status|pause|resume|rescan|allow|block|queue`
//! and the desktop panel apps.
//!
//! On macOS and Linux it is a Unix socket, `control.sock` in the worker home, readable only by
//! the worker's user. On Windows it is a loopback TCP port with a random secret, both written to
//! `control.json` in the worker home (inside the user's profile); a request without the secret is
//! refused. One JSON request per connection, one JSON reply.
//!
//! The channel is best-effort: if it cannot start (another worker on this machine already holds
//! it), the worker logs why and keeps working.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_REQUEST_BYTES: u64 = 16 * 1024;

/// State the worker loop and the channel share.
#[derive(Default)]
pub struct Shared {
    paused: AtomicBool,
    rescan: AtomicBool,
    reload: AtomicBool,
    status: Mutex<Value>,
    pause_file: Option<PathBuf>,
    /// This machine's queues as the controller last reported them.
    queues: Mutex<Vec<Value>>,
    /// Queue changes made here that the controller has not acknowledged yet.
    queue_changes: Mutex<Vec<Value>>,
    /// Answers `end_terminal` and lists open terminal sessions for `status`.
    terminals: Mutex<Option<TerminalHook>>,
}

/// The worker's terminal sessions, as the control channel sees them.
pub trait TerminalControl: Send + Sync {
    fn list(&self) -> Value;
    fn answer(&self, request: &Value) -> Value;
}
type TerminalHook = Arc<dyn TerminalControl>;

#[derive(Clone, Default)]
pub struct Control(Arc<Shared>);

impl Control {
    /// Paused survives a restart through a `paused` file in the worker home.
    fn new(home: Option<&Path>) -> Self {
        let pause_file = home.map(|h| h.join("paused"));
        let paused = pause_file.as_ref().is_some_and(|p| p.exists());
        Self(Arc::new(Shared {
            paused: AtomicBool::new(paused),
            pause_file,
            ..Shared::default()
        }))
    }
    pub fn paused(&self) -> bool {
        self.0.paused.load(Ordering::SeqCst)
    }
    fn set_paused(&self, paused: bool) -> Result<(), String> {
        if let Some(file) = &self.0.pause_file {
            let result = if paused {
                std::fs::write(file, b"paused\n")
            } else {
                match std::fs::remove_file(file) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    other => other,
                }
            };
            result.map_err(|e| format!("Could not save the pause at {}: {e}", file.display()))?;
        }
        self.0.paused.store(paused, Ordering::SeqCst);
        Ok(())
    }
    /// True once after `rescan` was asked for.
    pub fn take_rescan(&self) -> bool {
        self.0.rescan.swap(false, Ordering::SeqCst)
    }
    /// True once after the local policy changed on disk.
    pub fn take_reload(&self) -> bool {
        self.0.reload.swap(false, Ordering::SeqCst)
    }
    pub fn set_terminals(&self, terminals: TerminalHook) {
        if let Ok(mut slot) = self.0.terminals.lock() {
            *slot = Some(terminals);
        }
    }
    fn terminals(&self) -> Option<TerminalHook> {
        self.0.terminals.lock().ok().and_then(|t| t.clone())
    }
    /// What `status` reports; the worker loop refreshes it every pass.
    pub fn publish(&self, status: Value) {
        if let Ok(mut slot) = self.0.status.lock() {
            *slot = status;
        }
    }

    /// Records the controller's view of this machine's queues, keeping changes made here that
    /// are still on their way so the panel never flips back while one is in flight.
    pub fn set_queues(&self, reported: &Value) {
        let Some(list) = reported.as_array() else {
            return;
        };
        let mut queues = list.clone();
        if let Ok(pending) = self.0.queue_changes.lock() {
            for change in pending.iter() {
                if let Some(q) = queues
                    .iter_mut()
                    .find(|q| q["project_id"] == change["project_id"])
                {
                    q["mode"] = change["mode"].clone();
                    q["pending"] = json!(true);
                }
            }
        }
        if let Ok(mut slot) = self.0.queues.lock() {
            *slot = queues;
        }
    }
    /// The queue changes to send with the next heartbeat; give them back with
    /// `return_queue_changes` if it fails.
    pub fn take_queue_changes(&self) -> Vec<Value> {
        self.0
            .queue_changes
            .lock()
            .map(|mut c| std::mem::take(&mut *c))
            .unwrap_or_default()
    }
    pub fn return_queue_changes(&self, mut changes: Vec<Value>) {
        if let Ok(mut pending) = self.0.queue_changes.lock() {
            // A newer change for the same project, made while the heartbeat was out, wins.
            changes.retain(|c| !pending.iter().any(|p| p["project_id"] == c["project_id"]));
            changes.append(&mut pending);
            *pending = changes;
        }
    }

    /// `queue {project, mode}`: `project` is the name or ID the controller reported.
    fn set_queue(&self, request: &Value) -> Value {
        let Some(mode) = request["mode"]
            .as_str()
            .filter(|m| matches!(*m, "off" | "on" | "auto"))
        else {
            return json!({"ok": false, "error": "Choose a queue setting: off, on or auto"});
        };
        let wanted = request["project"].as_str().unwrap_or("");
        let Ok(mut queues) = self.0.queues.lock() else {
            return json!({"ok": false, "error": "The worker is busy; try again"});
        };
        if queues.is_empty() {
            return json!({"ok": false, "error": "The controller has not sent this machine's queues yet; wait until it connects and try again"});
        }
        let Some(queue) = queues
            .iter_mut()
            .find(|q| q["project_id"] == wanted || q["name"] == wanted)
        else {
            let names: Vec<&str> = queues.iter().filter_map(|q| q["name"].as_str()).collect();
            return json!({"ok": false, "error": format!("No project {wanted:?} on this controller; choose one of: {}", names.join(", "))});
        };
        match queue["state"].as_str() {
            Some("blocked") => {
                return json!({"ok": false, "error": format!("This machine blocks {}; allow it first with `xenia worker allow {}`", queue["name"].as_str().unwrap_or(wanted), queue["name"].as_str().unwrap_or(wanted))})
            }
            Some("not_checked_out") => {
                return json!({"ok": false, "error": "This machine has no checkout of the project; assign it to this machine in the controller's Nodes screen first"})
            }
            _ => {}
        }
        queue["mode"] = json!(mode);
        queue["pending"] = json!(true);
        // `based_on` lets the controller drop this change if the cell changed since we saw it.
        let change =
            json!({"project_id": queue["project_id"], "mode": mode, "based_on": queue["updated"]});
        let queue = queue.clone();
        drop(queues);
        if let Ok(mut pending) = self.0.queue_changes.lock() {
            pending.retain(|c| c["project_id"] != change["project_id"]);
            pending.push(change);
        }
        json!({"ok": true, "queue": queue, "message": "Saved; the controller shows it within a few seconds"})
    }

    /// Answers one request.
    pub fn answer(&self, request: &Value) -> Value {
        let status = || {
            let mut status = self
                .0
                .status
                .lock()
                .map(|s| s.clone())
                .unwrap_or(Value::Null);
            if !status.is_object() {
                status = json!({});
            }
            status["paused"] = json!(self.paused());
            status["queues"] = json!(self.0.queues.lock().map(|q| q.clone()).unwrap_or_default());
            status["terminals"] = self.terminals().map_or(json!([]), |t| t.list());
            status["ok"] = json!(true);
            status
        };
        match request["command"].as_str() {
            Some("status") => status(),
            Some(command @ ("pause" | "resume")) => match self.set_paused(command == "pause") {
                Ok(()) => status(),
                Err(error) => json!({"ok": false, "error": error}),
            },
            Some("rescan") => {
                self.0.rescan.store(true, Ordering::SeqCst);
                json!({"ok": true, "message": "Rescan started; the controller shows it within a minute"})
            }
            Some("reload") => {
                self.0.reload.store(true, Ordering::SeqCst);
                json!({"ok": true})
            }
            Some("queue") => self.set_queue(request),
            Some("end_terminal") => match self.terminals() {
                Some(terminals) => terminals.answer(request),
                None => json!({"ok": false, "error": "No terminal sessions on this machine"}),
            },
            _ => {
                json!({"ok": false, "error": "Unknown command; use status, pause, resume, rescan, reload, queue or end_terminal"})
            }
        }
    }
}

fn read_request(stream: impl std::io::Read) -> Result<Value, String> {
    let mut line = String::new();
    BufReader::new(stream.take(MAX_REQUEST_BYTES))
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|_| "Request must be one line of JSON".into())
}

fn serve_one<S: std::io::Read + Write>(control: &Control, mut stream: S, secret: Option<&str>) {
    let reply = match read_request(&mut stream) {
        Ok(request) => {
            if secret.is_some_and(|s| request["secret"].as_str() != Some(s)) {
                json!({"ok": false, "error": "Refused: wrong control secret"})
            } else {
                control.answer(&request)
            }
        }
        Err(error) => json!({"ok": false, "error": error}),
    };
    let _ = writeln!(stream, "{reply}");
}

/// Where the channel lives for this worker home.
pub fn endpoint(home: &Path) -> PathBuf {
    if let Some(path) = std::env::var_os("XENIA_CONTROL_SOCKET").filter(|p| !p.is_empty()) {
        return path.into();
    }
    home.join(if cfg!(windows) {
        "control.json"
    } else {
        "control.sock"
    })
}

/// Starts the channel for the worker whose home is `home`. Never fails the worker.
pub fn start(home: Option<&Path>) -> Control {
    let control = Control::new(home);
    let Some(home) = home else {
        eprintln!("Control channel off: set HOME or XENIA_WORKER_HOME");
        return control;
    };
    if let Err(error) = std::fs::create_dir_all(home).and_then(|_| restrict_dir(home)) {
        eprintln!("Control channel off: {}: {error}", home.display());
        return control;
    }
    if let Err(error) = listen(&control, &endpoint(home)) {
        eprintln!("Control channel off: {error}");
    }
    control
}

#[cfg(unix)]
fn restrict_dir(home: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(home, std::fs::Permissions::from_mode(0o700))
}
#[cfg(not(unix))]
fn restrict_dir(_: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn listen(control: &Control, path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            return Err(format!(
                "another worker already answers on {}",
                path.display()
            ));
        }
        std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let listener = UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let control = control.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            serve_one(&control, stream, None);
        }
    });
    Ok(())
}

#[cfg(not(unix))]
fn listen(control: &Control, path: &Path) -> Result<(), String> {
    use std::net::{TcpListener, TcpStream};
    if let Ok(existing) = std::fs::read(path) {
        if let Some(port) = serde_json::from_slice::<Value>(&existing)
            .ok()
            .and_then(|v| v["port"].as_u64())
        {
            if TcpStream::connect(("127.0.0.1", port as u16)).is_ok() {
                return Err(format!(
                    "another worker already answers on the port in {}",
                    path.display()
                ));
            }
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let secret = uuid::Uuid::new_v4().simple().to_string();
    std::fs::write(path, json!({"port": port, "secret": secret}).to_string())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let control = control.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            serve_one(&control, stream, Some(&secret));
        }
    });
    Ok(())
}

/// Sends one request to the running worker and returns its reply.
pub fn request(home: &Path, mut request: Value) -> Result<Value, String> {
    let path = endpoint(home);
    let not_running = |e: std::io::Error| {
        format!(
            "No worker is running for {} ({e}). Start it with `xenia worker`, or check that its service is loaded.",
            home.display()
        )
    };
    #[cfg(unix)]
    let mut stream = std::os::unix::net::UnixStream::connect(&path).map_err(not_running)?;
    #[cfg(not(unix))]
    let mut stream = {
        let saved: Value = std::fs::read(&path)
            .map_err(not_running)
            .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))?;
        request["secret"] = saved["secret"].clone();
        let port = saved["port"].as_u64().ok_or("control.json has no port")? as u16;
        std::net::TcpStream::connect(("127.0.0.1", port)).map_err(not_running)?
    };
    #[cfg(unix)]
    let _ = &mut request;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    writeln!(stream, "{request}").map_err(|e| e.to_string())?;
    let reply = read_request(&mut stream).map_err(|_| "The worker sent no answer".to_owned())?;
    if reply["ok"] == false {
        return Err(reply["error"]
            .as_str()
            .unwrap_or("The worker refused")
            .to_owned());
    }
    Ok(reply)
}

fn print_status(reply: &Value) {
    let text = |k: &str| reply[k].as_str().unwrap_or("unknown").to_owned();
    println!("Node:        {} ({})", text("name"), text("node"));
    println!("Controller:  {}", text("controller"));
    println!(
        "State:       {}{}",
        if reply["paused"] == true {
            "paused"
        } else {
            "taking work"
        },
        if reply["connected"] == false {
            ", controller unreachable"
        } else {
            ""
        }
    );
    println!(
        "Running:     {} of {}",
        reply["running"].as_u64().unwrap_or(0),
        reply["capacity"].as_u64().unwrap_or(0)
    );
    let allowed = reply["policy"]["projects"]
        .as_array()
        .filter(|p| !p.is_empty())
        .map(|p| {
            p.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_else(|| "every project".into());
    println!("Allowed:     {allowed}");
    let open = reply["terminals"].as_array().map_or(0, Vec::len);
    println!(
        "Terminal:    {}",
        match (reply["policy"]["terminal"] == true, open) {
            (false, _) => "off (`xenia worker terminal on` allows it)".to_owned(),
            (true, 0) => "allowed, none open".to_owned(),
            (true, n) => format!("allowed, {n} open (`xenia worker terminal end` ends them)"),
        }
    );
    println!("Version:     {}", text("version"));
    let queues = reply["queues"].as_array().cloned().unwrap_or_default();
    if !queues.is_empty() {
        println!("Queues:");
        for q in &queues {
            println!(
                "  {:<24} {}",
                q["name"].as_str().unwrap_or("?"),
                queue_label(q)
            );
        }
    }
}

/// How one queue reads in `xenia worker status`.
fn queue_label(queue: &Value) -> String {
    match queue["state"].as_str() {
        Some("blocked") => "blocked on this machine".into(),
        Some("not_checked_out") => "not checked out here".into(),
        _ => {
            let mode = match queue["mode"].as_str() {
                Some("off") => "Off",
                Some("auto") => "Auto (picks up ready tickets)",
                _ => "On",
            };
            if queue["pending"] == true {
                format!("{mode}, sending to the controller")
            } else {
                mode.into()
            }
        }
    }
}

/// Changes worker.json's allowed projects; an empty list means every project.
fn change_allowed(project: &str, allow: bool) -> Result<(bool, Vec<String>), String> {
    if !crate::component(project) || project.len() > 128 {
        return Err("Name a project directory, like `xenia worker allow monti`".into());
    }
    let mut policy = crate::enrollment::saved_policy()?;
    if !policy.is_object() {
        policy = json!({});
    }
    let current = crate::policy::Policy::from_sources(&|_| None, &policy)?.projects;
    let mut projects = current.clone();
    if allow {
        // An empty list allows every project, so the first allow starts a list of one.
        if !projects.iter().any(|p| p == project) {
            projects.push(project.to_owned());
        }
    } else if projects.is_empty() {
        return Err(
            "Every project is allowed here; list the ones to keep with `xenia worker allow NAME` (the first one starts the list)"
                .into(),
        );
    } else {
        projects.retain(|p| p != project);
        if projects.is_empty() {
            return Err("That would allow no project at all; stop the worker instead".into());
        }
    }
    projects.sort();
    policy["allowed_projects"] = json!(projects);
    crate::enrollment::save_policy(policy)?;
    Ok((current.is_empty(), projects))
}

/// `xenia worker status|pause|resume|rescan|allow NAME|block NAME`.
pub fn cli(args: &[String]) -> Result<(), String> {
    let home = crate::enrollment::worker_home().ok_or("Set HOME or XENIA_WORKER_HOME")?;
    let command = args.first().map(String::as_str).unwrap_or("");
    match command {
        "status" => {
            print_status(&request(&home, json!({"command": "status"}))?);
            Ok(())
        }
        "pause" | "resume" => {
            let reply = request(&home, json!({"command": command}))?;
            println!(
                "{}",
                if reply["paused"] == true {
                    "Paused: runs in progress finish; no new work starts until `xenia worker resume`."
                } else {
                    "Resumed: this machine takes work again."
                }
            );
            Ok(())
        }
        "rescan" => {
            let reply = request(&home, json!({"command": "rescan"}))?;
            println!("{}", reply["message"].as_str().unwrap_or("Rescan started"));
            Ok(())
        }
        "allow" | "block" => {
            let project = args
                .get(1)
                .ok_or("Name a project, like `xenia worker allow monti`")?;
            let (was_open, projects) = change_allowed(project, command == "allow")?;
            if was_open {
                println!("Every project was allowed here; now only the listed ones are.");
            }
            println!("Allowed on this machine: {}", projects.join(", "));
            match request(&home, json!({"command": "reload"})) {
                Ok(_) => println!("The running worker picked up the change."),
                Err(_) => println!("Saved; the worker uses it when it next starts."),
            }
            Ok(())
        }
        "terminal" => {
            let allow = match args.get(1).map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                Some("end") => {
                    let reply = request(&home, json!({"command": "end_terminal"}))?;
                    println!("{}", reply["message"].as_str().unwrap_or("Ended"));
                    return Ok(());
                }
                _ => {
                    return Err(
                        "Use `xenia worker terminal on`, `off`, or `end` (ends open sessions)"
                            .into(),
                    )
                }
            };
            let mut policy = crate::enrollment::saved_policy()?;
            if !policy.is_object() {
                policy = json!({});
            }
            policy["allow_terminal"] = json!(allow);
            crate::enrollment::save_policy(policy)?;
            println!(
                "{}",
                if allow {
                    "Remote terminals allowed: the controller can open a shell here as this user, through Tailscale, after a recent sign-in."
                } else {
                    "Remote terminals off; open sessions end."
                }
            );
            match request(&home, json!({"command": "reload"})) {
                Ok(_) => println!("The running worker picked up the change."),
                Err(_) => println!("Saved; the worker uses it when it next starts."),
            }
            Ok(())
        }
        "queue" => {
            let (Some(project), Some(mode)) = (args.get(1), args.get(2)) else {
                return Err("Name a project and a setting, like `xenia worker queue monti auto` (off, on or auto)".into());
            };
            let reply = request(
                &home,
                json!({"command": "queue", "project": project, "mode": mode}),
            )?;
            println!(
                "{}: {}. {}",
                reply["queue"]["name"].as_str().unwrap_or(project),
                queue_label(&reply["queue"]),
                reply["message"].as_str().unwrap_or("")
            );
            Ok(())
        }
        "adopt" => {
            // The desktop app hands its pairing to the background service: token on stdin.
            let mut flags = std::collections::HashMap::new();
            let mut rest = args[1..].iter();
            while let Some(flag) = rest.next() {
                let value = rest.next().ok_or(format!("{flag} needs a value"))?;
                flags.insert(flag.as_str(), value.as_str());
            }
            let controller = flags.get("--controller").ok_or(ADOPT_USAGE)?;
            let node = flags.get("--node-id").ok_or(ADOPT_USAGE)?;
            let mut token = String::new();
            BufReader::new(std::io::Read::take(std::io::stdin(), 256))
                .read_line(&mut token)
                .map_err(|e| e.to_string())?;
            let path = crate::enrollment::adopt(
                &home,
                controller,
                node,
                flags.get("--name").copied().unwrap_or(""),
                &token,
                flags.get("--database").map(std::path::Path::new),
                &|name| std::env::var(name).ok(),
            )?;
            println!(
                "Saved {}; install the service with `xenia-host.py install worker`.",
                path.display()
            );
            Ok(())
        }
        "--allow-help" | "help" | "-h" | "--help" => Err(USAGE.into()),
        _ => Err(USAGE.into()),
    }
}

const ADOPT_USAGE: &str =
    "Usage: xenia worker adopt --controller URL --node-id ID [--name NAME] [--database APP_WORKER_DB] (credential on stdin)";

pub const USAGE: &str = "Usage: xenia worker [status | pause | resume | rescan | allow PROJECT | block PROJECT | queue PROJECT off|on|auto | terminal on|off|end]\nWith no command, runs the worker.";

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xc-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn should_pause_across_restarts_and_report_status() {
        let dir = home();
        let control = Control::new(Some(&dir));
        assert!(!control.paused());
        control.publish(json!({"node": "mini", "running": 1}));
        let reply = control.answer(&json!({"command": "pause"}));
        assert_eq!(reply["paused"], true);
        assert_eq!(reply["node"], "mini");
        assert!(Control::new(Some(&dir)).paused(), "a restart stays paused");
        assert_eq!(
            control.answer(&json!({"command": "resume"}))["paused"],
            false
        );
        assert!(!Control::new(Some(&dir)).paused());
        assert_eq!(control.answer(&json!({"command": "status"}))["running"], 1);
    }

    #[test]
    fn should_hand_rescan_and_reload_to_the_loop_once() {
        let control = Control::new(None);
        assert!(!control.take_rescan());
        control.answer(&json!({"command": "rescan"}));
        assert!(control.take_rescan());
        assert!(!control.take_rescan());
        control.answer(&json!({"command": "reload"}));
        assert!(control.take_reload());
        assert!(!control.take_reload());
        let refused = control.answer(&json!({"command": "format-disk"}));
        assert_eq!(refused["ok"], false);
    }

    #[test]
    fn should_queue_a_change_for_the_controller_and_keep_it_until_acknowledged() {
        let control = Control::new(None);
        let early =
            control.answer(&json!({"command": "queue", "project": "monti", "mode": "auto"}));
        assert!(
            early["error"].as_str().unwrap().contains("not sent"),
            "{early}"
        );
        control.set_queues(&json!([
            {"project_id": "p1", "name": "monti", "mode": "on", "state": "ready", "updated": 5},
            {"project_id": "p2", "name": "xenia", "mode": "on", "state": "blocked"},
            {"project_id": "p3", "name": "jesinia", "mode": "on", "state": "not_checked_out"}
        ]));
        let reply =
            control.answer(&json!({"command": "queue", "project": "monti", "mode": "auto"}));
        assert_eq!(reply["queue"]["mode"], "auto", "{reply}");
        assert_eq!(reply["queue"]["pending"], true);
        let blocked = control.answer(&json!({"command": "queue", "project": "p2", "mode": "on"}));
        assert!(blocked["error"]
            .as_str()
            .unwrap()
            .contains("xenia worker allow xenia"));
        let absent = control.answer(&json!({"command": "queue", "project": "p3", "mode": "on"}));
        assert!(absent["error"].as_str().unwrap().contains("assign it"));
        let unknown = control.answer(&json!({"command": "queue", "project": "nope", "mode": "on"}));
        assert!(unknown["error"]
            .as_str()
            .unwrap()
            .contains("monti, xenia, jesinia"));
        let bad = control.answer(&json!({"command": "queue", "project": "monti", "mode": "maybe"}));
        assert_eq!(bad["ok"], false);
        // A stale report from before the change does not flip the panel back.
        control.set_queues(
            &json!([{"project_id": "p1", "name": "monti", "mode": "on", "state": "ready"}]),
        );
        assert_eq!(
            control.answer(&json!({"command": "status"}))["queues"][0]["mode"],
            "auto"
        );
        let sent = control.take_queue_changes();
        assert_eq!(
            sent,
            vec![json!({"project_id": "p1", "mode": "auto", "based_on": 5})]
        );
        // The heartbeat failed while a newer change was made: the newer one wins.
        control.answer(&json!({"command": "queue", "project": "monti", "mode": "off"}));
        control.return_queue_changes(sent);
        assert_eq!(
            control.take_queue_changes(),
            vec![json!({"project_id": "p1", "mode": "off", "based_on": null})]
        );
        control.set_queues(
            &json!([{"project_id": "p1", "name": "monti", "mode": "off", "state": "ready"}]),
        );
        let status = control.answer(&json!({"command": "status"}));
        assert_eq!(status["queues"][0]["pending"], Value::Null);
        assert_eq!(queue_label(&status["queues"][0]), "Off");
    }

    #[test]
    fn should_refuse_a_request_without_the_secret() {
        let control = Control::new(None);
        let mut io = std::io::Cursor::new(b"{\"command\":\"pause\"}\n".to_vec());
        let mut out = Vec::new();
        struct Duplex<'a>(&'a mut std::io::Cursor<Vec<u8>>, &'a mut Vec<u8>);
        impl std::io::Read for Duplex<'_> {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                self.0.read(b)
            }
        }
        impl Write for Duplex<'_> {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.1.write(b)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        serve_one(&control, Duplex(&mut io, &mut out), Some("s3cret"));
        let reply: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(reply["ok"], false);
        assert!(!control.paused());
    }

    #[cfg(unix)]
    #[test]
    fn should_answer_over_a_private_socket_and_refuse_a_second_worker() {
        use std::os::unix::fs::PermissionsExt;
        let dir = home();
        // Keep the socket path short: Unix socket paths are limited to about 100 bytes.
        let path = endpoint(&dir);
        let control = Control::new(Some(&dir));
        listen(&control, &path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        control.publish(json!({"node": "mini"}));
        let reply = request(&dir, json!({"command": "pause"})).unwrap();
        assert_eq!(reply["paused"], true);
        assert!(control.paused());
        let second = Control::new(Some(&dir));
        assert!(listen(&second, &path)
            .unwrap_err()
            .contains("another worker"));
        let error = request(&home(), json!({"command": "status"})).unwrap_err();
        assert!(error.contains("No worker is running"), "{error}");
    }
}
