//! The worker's half of the remote terminal (see `remote_terminal` for the controller's).
//!
//! While the machine allows terminals (worker.json `allow_terminal`, off by default), one thread
//! long-polls the controller for events and runs each session's shell in a pseudo-terminal as
//! the worker's own OS user, in its home folder. The shell does not inherit the worker's
//! `XENIA_*` settings, so the worker credential never reaches it. At most two sessions run;
//! one ends after 30 minutes with no input or output, when the controller ends it, or from the
//! machine itself (`end_terminal` on the control channel, the panel's End button).
use crate::remote_terminal::{IDLE_LIMIT, MAX_PER_NODE};
use portable_pty::{native_pty_system, Child, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Sends a session's output (or its exit) to the controller; false when the controller no
/// longer knows the session.
type Report = Arc<dyn Fn(&str, &str, bool) -> bool + Send + Sync>;

struct Local {
    master: Box<dyn MasterPty + Send>,
    /// Input goes through the session's own writer thread, so a program that stops reading
    /// blocks only that thread, never the session map, the poll loop or `end`.
    input: SyncSender<Vec<u8>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    started: i64,
    activity: Instant,
}

/// The running sessions, shared with the control channel.
#[derive(Clone, Default)]
pub struct Terminals {
    sessions: Arc<Mutex<HashMap<String, Local>>>,
    allowed: Arc<AtomicBool>,
}

fn size(event: &Value) -> PtySize {
    let get = |k: &str, d: u64| {
        event[k]
            .as_u64()
            .filter(|v| (2..=1000).contains(v))
            .unwrap_or(d) as u16
    };
    PtySize {
        rows: get("rows", 24),
        cols: get("cols", 80),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// The longest prefix of `bytes` that is whole UTF-8, so a character split across two reads is
/// sent once, whole, with the next read.
fn complete_utf8(bytes: &[u8]) -> usize {
    match std::str::from_utf8(bytes) {
        Ok(_) => bytes.len(),
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        Err(_) => bytes.len(),
    }
}

fn shell() -> CommandBuilder {
    let mut command = if cfg!(windows) {
        let mut c = CommandBuilder::new("powershell.exe");
        c.arg("-NoLogo");
        if let Some(home) = std::env::var_os("USERPROFILE") {
            c.cwd(home);
        }
        c
    } else {
        // The user's login shell, started in their home folder.
        CommandBuilder::new_default_prog()
    };
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("XENIA_") {
            command.env_remove(key);
        }
    }
    command.env("TERM", "xterm-256color");
    command.env("XENIA_REMOTE_TERMINAL", "1");
    command
}

impl Terminals {
    pub fn set_allowed(&self, allowed: bool) {
        // Why: the flag changes under the session lock that `open` inserts under, so an open
        // already in flight when the owner turns terminals off cannot add a shell afterwards.
        let ended: Vec<Local> = match self.sessions.lock() {
            Ok(mut sessions) => {
                self.allowed.store(allowed, Ordering::SeqCst);
                if allowed {
                    Vec::new()
                } else {
                    sessions.drain().map(|(_, local)| local).collect()
                }
            }
            Err(_) => {
                self.allowed.store(allowed, Ordering::SeqCst);
                Vec::new()
            }
        };
        for mut local in ended {
            let _ = local.killer.kill();
        }
    }

    fn ids(&self) -> Vec<String> {
        self.sessions
            .lock()
            .map(|s| s.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// The open sessions, for `status` (the panel's ring and banner).
    pub fn list(&self) -> Value {
        let sessions = self.sessions.lock();
        let mut list: Vec<Value> = sessions
            .map(|s| {
                s.iter()
                    .map(|(id, l)| json!({"id": id, "started": l.started}))
                    .collect()
            })
            .unwrap_or_default();
        list.sort_by_key(|s| s["started"].as_i64());
        json!(list)
    }

    /// Stops a session's shell; its reader thread then reports the exit.
    pub fn end(&self, id: &str) -> bool {
        let Some(mut local) = self.sessions.lock().ok().and_then(|mut s| s.remove(id)) else {
            return false;
        };
        let _ = local.killer.kill();
        true
    }

    /// The control channel's `end_terminal` command.
    pub fn answer(&self, request: &Value) -> Value {
        match request["id"].as_str() {
            Some(id) if self.end(id) => json!({"ok": true, "message": "Terminal session ended"}),
            Some(_) => json!({"ok": false, "error": "No such terminal session on this machine"}),
            None => {
                let ids = self.ids();
                for id in &ids {
                    self.end(id);
                }
                json!({"ok": true, "message": format!("Ended {} terminal session(s)", ids.len())})
            }
        }
    }

    fn open(&self, event: &Value, report: &Report) -> Result<(), String> {
        let id = event["id"]
            .as_str()
            .ok_or("Terminal open without an id")?
            .to_owned();
        if !self.allowed.load(Ordering::SeqCst) {
            return Err("This machine no longer allows remote terminals".into());
        }
        if self.sessions.lock().map_err(|e| e.to_string())?.len() >= MAX_PER_NODE {
            return Err("Two terminals are already open on this machine".into());
        }
        let pair = native_pty_system()
            .openpty(size(event))
            .map_err(|e| e.to_string())?;
        let child: Box<dyn Child + Send + Sync> = pair
            .slave
            .spawn_command(shell())
            .map_err(|e| e.to_string())?;
        drop(pair.slave);
        let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let mut killer = child.clone_killer();
        let (input, queued) = sync_channel::<Vec<u8>>(INPUT_QUEUE);
        {
            let mut sessions = self.sessions.lock().map_err(|e| e.to_string())?;
            // Checked again under the lock `set_allowed` takes; see there.
            let refusal = if !self.allowed.load(Ordering::SeqCst) {
                Some("This machine no longer allows remote terminals")
            } else if sessions.len() >= MAX_PER_NODE {
                Some("Two terminals are already open on this machine")
            } else {
                None
            };
            if let Some(refusal) = refusal {
                drop(sessions);
                let _ = killer.kill();
                let mut child = child;
                let _ = child.wait();
                return Err(refusal.into());
            }
            sessions.insert(
                id.clone(),
                Local {
                    master: pair.master,
                    input,
                    killer,
                    started: crate::now(),
                    activity: Instant::now(),
                },
            );
        }
        std::thread::spawn(move || write_input(writer, queued));
        let (sessions, report) = (self.sessions.clone(), report.clone());
        std::thread::spawn(move || pump(&id, reader, child, &sessions, &*report));
        Ok(())
    }

    fn apply(&self, event: &Value, report: &Report) {
        let id = event["id"].as_str().unwrap_or_default();
        match event["type"].as_str() {
            Some("open") => {
                if let Err(error) = self.open(event, report) {
                    report(
                        id,
                        &format!("\r\nXenia could not start a shell: {error}\r\n"),
                        true,
                    );
                }
            }
            Some("input") => {
                let input = self.sessions.lock().ok().and_then(|mut sessions| {
                    sessions.get_mut(id).map(|local| {
                        local.activity = Instant::now();
                        local.input.clone()
                    })
                });
                let data = event["data"].as_str().unwrap_or("").as_bytes().to_vec();
                if let Some(Err(TrySendError::Full(_))) = input.map(|i| i.try_send(data)) {
                    report(
                        id,
                        "\r\n[Xenia: input dropped; the program is not reading what is typed]\r\n",
                        false,
                    );
                }
            }
            Some("resize") => {
                if let Ok(sessions) = self.sessions.lock() {
                    if let Some(local) = sessions.get(id) {
                        let _ = local.master.resize(size(event));
                    }
                }
            }
            Some("end") => {
                self.end(id);
            }
            _ => {}
        }
    }

    fn end_idle(&self) {
        let idle: Vec<String> = self
            .sessions
            .lock()
            .map(|s| {
                s.iter()
                    .filter(|(_, l)| l.activity.elapsed() > Duration::from_secs(IDLE_LIMIT as u64))
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default();
        for id in idle {
            self.end(&id);
        }
    }
}

/// Input chunks a session holds while its program is not reading; more is dropped, and said so.
const INPUT_QUEUE: usize = 256;

/// Writes a session's input to its pseudo-terminal until the session ends (its sender drops)
/// or the terminal closes.
fn write_input(mut writer: Box<dyn Write + Send>, queued: std::sync::mpsc::Receiver<Vec<u8>>) {
    for data in queued {
        if writer
            .write_all(&data)
            .and_then(|()| writer.flush())
            .is_err()
        {
            break;
        }
    }
}

/// Copies what the shell prints to the controller until it exits, then reports the exit.
fn pump(
    id: &str,
    mut reader: Box<dyn Read + Send>,
    mut child: Box<dyn Child + Send + Sync>,
    sessions: &Mutex<HashMap<String, Local>>,
    report: &(dyn Fn(&str, &str, bool) -> bool + Send + Sync),
) {
    let mut buffer = vec![0u8; 16 * 1024];
    let mut pending: Vec<u8> = Vec::new();
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        pending.extend_from_slice(&buffer[..read]);
        let whole = complete_utf8(&pending);
        if whole == 0 {
            continue;
        }
        let text = String::from_utf8_lossy(&pending[..whole]).into_owned();
        pending.drain(..whole);
        if let Ok(mut s) = sessions.lock() {
            if let Some(local) = s.get_mut(id) {
                local.activity = Instant::now();
            }
        }
        // The controller no longer knows this session (ended there): stop the shell.
        if !report(id, &text, false) {
            if let Ok(mut s) = sessions.lock() {
                if let Some(mut local) = s.remove(id) {
                    let _ = local.killer.kill();
                }
            }
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    if let Ok(mut s) = sessions.lock() {
        s.remove(id);
    }
    report(id, &String::from_utf8_lossy(&pending), true);
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(28)))
        .max_redirects(0)
        .proxy(None)
        .http_status_as_error(false)
        .build()
        .into()
}

fn call(
    agent: &ureq::Agent,
    url: &str,
    token: &str,
    path: &str,
    body: Value,
) -> Result<(u16, Value), String> {
    let mut reply = agent
        .post(format!("{}{path}", url.trim_end_matches('/')))
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .send(body.to_string())
        .map_err(|e| format!("Controller connection failed: {e}"))?;
    let status = reply.status().as_u16();
    let text = reply
        .body_mut()
        .with_config()
        .limit(4_000_000)
        .read_to_string()
        .map_err(|e| e.to_string())?;
    Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
}

/// Starts the terminal thread; it polls only while the machine allows terminals.
pub fn spawn(url: String, token: String, node: String, allowed: bool) -> Terminals {
    let terminals = Terminals::default();
    terminals.allowed.store(allowed, Ordering::SeqCst);
    let worker = terminals.clone();
    std::thread::spawn(move || {
        let agent = agent();
        let report: Report = {
            let (agent, url, token, node) =
                (agent.clone(), url.clone(), token.clone(), node.clone());
            Arc::new(move |id: &str, data: &str, exited: bool| {
                if data.is_empty() && !exited {
                    return true;
                }
                let body = json!({"node_id": node, "id": id, "data": data, "exited": exited});
                // Why: the bytes are already drained from the shell, so a lost delivery would
                // drop output; retry briefly, and if the controller stays unreachable end the
                // session (false) rather than carry on with a gap the browser cannot see.
                for wait in [1, 2, 4, 8, 0] {
                    match call(
                        &agent,
                        &url,
                        &token,
                        "/api/worker/terminal/output",
                        body.clone(),
                    ) {
                        Ok((404, _)) => return false,
                        Ok((status, _)) if status < 500 => return true,
                        _ if wait == 0 => return false,
                        _ => std::thread::sleep(Duration::from_secs(wait)),
                    }
                }
                false
            })
        };
        let mut after = 0u64;
        loop {
            worker.end_idle();
            if !worker.allowed.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_secs(3));
                continue;
            }
            match call(
                &agent,
                &url,
                &token,
                "/api/worker/terminal/poll",
                json!({"node_id": node, "after": after}),
            ) {
                Ok((200, reply)) => {
                    // A poll answered after the owner turned terminals off opens nothing; `open`
                    // checks again under the session lock.
                    for item in reply["events"].as_array().into_iter().flatten() {
                        if item["seq"].as_u64().is_some_and(|seq| seq > after) {
                            worker.apply(&item["event"], &report);
                        }
                    }
                    after = reply["next"].as_u64().unwrap_or(after);
                }
                _ => std::thread::sleep(Duration::from_secs(3)),
            }
        }
    });
    terminals
}

impl crate::worker_control::TerminalControl for Terminals {
    fn list(&self) -> Value {
        Terminals::list(self)
    }
    fn answer(&self, request: &Value) -> Value {
        Terminals::answer(self, request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_split_character_waits_for_the_rest() {
        let snowman = "a☃".as_bytes();
        assert_eq!(complete_utf8(&snowman[..2]), 1);
        assert_eq!(complete_utf8(snowman), 4);
        // Bytes that can never be UTF-8 are passed on (shown as replacement characters).
        assert_eq!(complete_utf8(&[0xff, b'a']), 2);
    }

    #[test]
    fn the_shell_never_sees_the_workers_settings() {
        std::env::set_var("XENIA_TERMINAL_TEST_SECRET", "x");
        let command = shell();
        assert!(command.get_env("XENIA_TERMINAL_TEST_SECRET").is_none());
        assert_eq!(
            command.get_env("TERM").and_then(|v| v.to_str()),
            Some("xterm-256color")
        );
        std::env::remove_var("XENIA_TERMINAL_TEST_SECRET");
    }

    #[cfg(unix)]
    #[test]
    fn a_session_runs_a_shell_and_reports_its_exit() {
        let terminals = Terminals::default();
        terminals.set_allowed(true);
        let seen: Arc<Mutex<(String, bool)>> = Arc::default();
        let sink = seen.clone();
        let report: Report = Arc::new(move |_, data, exited| {
            let mut s = sink.lock().unwrap();
            s.0.push_str(data);
            s.1 |= exited;
            true
        });
        terminals.apply(
            &json!({"type": "open", "id": "t1", "cols": 80, "rows": 24}),
            &report,
        );
        assert_eq!(terminals.list().as_array().unwrap().len(), 1);
        terminals.apply(
            &json!({"type": "input", "id": "t1", "data": "echo xenia-$((40+2))\r"}),
            &report,
        );
        let deadline = Instant::now() + Duration::from_secs(20);
        while !seen.lock().unwrap().0.contains("xenia-42") && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            seen.lock().unwrap().0.contains("xenia-42"),
            "{}",
            seen.lock().unwrap().0
        );
        assert_eq!(terminals.answer(&json!({"id": "t1"}))["ok"], true);
        while !seen.lock().unwrap().1 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(seen.lock().unwrap().1, "the exit was not reported");
        assert_eq!(terminals.list(), json!([]));
    }

    #[cfg(unix)]
    #[test]
    fn turning_terminals_off_ends_sessions_and_refuses_new_ones() {
        let terminals = Terminals::default();
        let seen: Arc<Mutex<String>> = Arc::default();
        let sink = seen.clone();
        let report: Report = Arc::new(move |_, data, _| {
            sink.lock().unwrap().push_str(data);
            true
        });
        let open = json!({"type": "open", "id": "t1", "cols": 80, "rows": 24});
        terminals.apply(&open, &report);
        assert_eq!(terminals.list(), json!([]), "opened while not allowed");
        assert!(seen.lock().unwrap().contains("no longer allows"));
        terminals.set_allowed(true);
        terminals.apply(&open, &report);
        assert_eq!(terminals.list().as_array().unwrap().len(), 1);
        terminals.set_allowed(false);
        assert_eq!(terminals.list(), json!([]));
        // Input for an ended session goes nowhere, without blocking.
        terminals.apply(&json!({"type": "input", "id": "t1", "data": "x"}), &report);
    }
}
