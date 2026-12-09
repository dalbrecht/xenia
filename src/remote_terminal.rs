//! Remote terminal: the controller relays a shell on a worker machine to the browser.
//!
//! Nothing listens on the worker. The worker long-polls `/api/worker/terminal/poll` for events
//! (open, input, resize, end) and posts what the shell prints to `/api/worker/terminal/output`;
//! the browser posts keystrokes to `/api/terminal/write` and long-polls `/api/terminal/read`.
//! Every exchange is an ordinary HTTPS request, so it works through `tailscale serve` and the
//! controller's own connection limits, and needs no WebSocket stack.
//!
//! A session needs, in this order: the machine allows it (worker.json `allow_terminal`, off by
//! default), the browser came through Tailscale with an allowed login, and it signed in with
//! that login no longer ago than the terminal sign-in limit (1 hour to 90 days or none,
//! default 30 days). The controller token alone is not enough, since it has no sign-in time.
//! At most two sessions run per node; a session ends after 30 minutes without input or output,
//! when the browser stops reading for two minutes, or when the worker stops polling for one.
//! The audit log keeps who, when, how long and how it ended; never what was typed or shown.
use crate::{digest, id, now, response, Db, HttpResponse};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub const MAX_PER_NODE: usize = 2;
pub const IDLE_LIMIT: i64 = 30 * 60;
const BROWSER_GONE: i64 = 120;
const WORKER_GONE: i64 = 60;
const KEEP_ENDED: i64 = 10 * 60;
const BUFFER_BYTES: usize = 256 * 1024;
const MAX_INPUT: usize = 64 * 1024;
const MAX_OUTPUT: usize = 512 * 1024;
/// Input waiting for a worker that is slow to collect it; past this, writes are refused rather
/// than letting one node's queue hold up to 4096 full-size chunks in the controller's memory.
const MAX_PENDING_INPUT: usize = 1024 * 1024;
/// Long polls answer well inside the controller's 30-second connection limit.
pub const POLL: Duration = Duration::from_secs(20);
pub const DEFAULT_SIGN_IN_AGE: i64 = 30 * 24 * 60 * 60;
const MIN_SIGN_IN_AGE: i64 = 60 * 60;
const MAX_SIGN_IN_AGE: i64 = 90 * 24 * 60 * 60;

pub fn setup(db: &rusqlite::Connection) -> Result<(), String> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS terminal_sessions(id TEXT PRIMARY KEY, node_id TEXT NOT NULL, opened_by TEXT NOT NULL, started INTEGER NOT NULL, ended INTEGER, end_reason TEXT);
         CREATE INDEX IF NOT EXISTS terminal_sessions_node ON terminal_sessions(node_id, started);
         CREATE TABLE IF NOT EXISTS terminal_settings(id INTEGER PRIMARY KEY CHECK(id=1), max_sign_in_age INTEGER);",
    )
    .map_err(|e| e.to_string())?;
    // Who last changed the sign-in limit and when, for the audit log.
    for column in ["changed_by TEXT", "changed_at INTEGER"] {
        if let Err(error) = db.execute(
            &format!("ALTER TABLE terminal_settings ADD COLUMN {column}"),
            [],
        ) {
            if !error.to_string().contains("duplicate column name") {
                return Err(error.to_string());
            }
        }
    }
    Ok(())
}

/// Who last changed the sign-in limit and when, if anyone has.
fn sign_in_limit_change(db: &rusqlite::Connection) -> Result<Value, String> {
    Ok(db
        .query_row(
            "SELECT changed_by,changed_at FROM terminal_settings WHERE id=1 AND changed_by IS NOT NULL",
            [],
            |r| {
                Ok(json!({"by": r.get::<_, String>(0)?, "at": r.get::<_, i64>(1)?}))
            },
        )
        .optional()
        .map_err(|e| e.to_string())?
        .unwrap_or(Value::Null))
}

/// The sign-in limit in seconds, or None for no limit.
pub fn sign_in_limit(db: &rusqlite::Connection) -> Result<Option<i64>, String> {
    let row: Option<Option<i64>> = db
        .query_row(
            "SELECT max_sign_in_age FROM terminal_settings WHERE id=1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(row.unwrap_or(Some(DEFAULT_SIGN_IN_AGE)))
}

fn save_sign_in_limit(
    db: &rusqlite::Connection,
    limit: Option<i64>,
    by: &str,
    at: i64,
) -> Result<(), String> {
    if limit.is_some_and(|l| !(MIN_SIGN_IN_AGE..=MAX_SIGN_IN_AGE).contains(&l)) {
        return Err("The sign-in limit must be between 1 hour and 90 days, or no limit".into());
    }
    db.execute(
        "INSERT INTO terminal_settings(id,max_sign_in_age,changed_by,changed_at) VALUES(1,?1,?2,?3) ON CONFLICT(id) DO UPDATE SET max_sign_in_age=excluded.max_sign_in_age,changed_by=excluded.changed_by,changed_at=excluded.changed_at",
        params![limit, by, at],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Why this browser may not open a terminal, or the login it may open one as.
pub fn browser_access(
    db: &rusqlite::Connection,
    supplied: &str,
    root: &str,
    tailscale_refusal: Option<&'static str>,
    login: Option<&str>,
    at: i64,
) -> Result<Result<String, &'static str>, String> {
    if tailscale_refusal.is_some() {
        return Ok(Err("terminal_needs_tailscale"));
    }
    let login = login.unwrap_or_default().trim().to_owned();
    if supplied == root {
        return Ok(Err("terminal_needs_tailscale_sign_in"));
    }
    let device: Option<(i64, Option<String>)> = db
        .query_row(
            "SELECT created,login FROM paired_devices WHERE digest=?1 AND owner=?2 AND expires>?3",
            params![digest(supplied), digest(root), at],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    // Why: only a Tailscale sign-in counts, and only for the login now at the browser. A device
    // paired by QR code (which the controller token can mint) has no login and no proof of a
    // Tailscale sign-in, and one login's credential must not open terminals as another.
    let Some(created) = device.and_then(|(created, signed_in_as)| {
        signed_in_as
            .is_some_and(|l| !login.is_empty() && l.eq_ignore_ascii_case(&login))
            .then_some(created)
    }) else {
        return Ok(Err("terminal_needs_tailscale_sign_in"));
    };
    if sign_in_limit(db)?.is_some_and(|limit| at - created > limit) {
        return Ok(Err("terminal_sign_in_too_old"));
    }
    Ok(Ok(login))
}

pub fn message(reason: &str) -> &'static str {
    match reason {
        "terminal_needs_tailscale" => "Terminals open only through Tailscale. Open Xenia at its .ts.net address with a login listed in XENIA_TAILSCALE_LOGINS.",
        "terminal_needs_tailscale_sign_in" => "Sign in with Tailscale to open a terminal; the controller token alone is not enough.",
        "terminal_sign_in_too_old" => "Your sign-in is older than the terminal sign-in limit. Sign in with Tailscale again to open a terminal.",
        "terminal_not_allowed_on_machine" => "This machine does not allow remote terminals. On the machine, turn on Allow remote terminal in the Xenia Worker app, or run `xenia worker terminal on`.",
        "terminal_worker_offline" => "The worker on this machine is not connected for terminals. Check it is running and allows remote terminals.",
        "terminal_limit" => "Two terminals are already open on this machine. End one first.",
        "terminal_not_found" => "This terminal session has ended. Open a new one.",
        "terminal_busy" => "The machine is not taking input as fast as it is sent. Wait a moment and type again; if it stays stuck, end the session.",
        _ => "The terminal could not be opened. Try again.",
    }
}

#[derive(Default)]
struct Session {
    node: String,
    opened_by: String,
    /// Digest of the device credential that opened it: only that browser reads or types in it.
    device: String,
    started: i64,
    activity: i64,
    browser_seen: i64,
    /// Output chunks with the absolute byte offset each one starts at.
    output: VecDeque<(u64, String)>,
    end_offset: u64,
    ended: Option<String>,
    ended_at: i64,
}

#[derive(Default)]
struct NodeQueue {
    events: VecDeque<(u64, Value)>,
    next: u64,
    worker_seen: i64,
}

/// A session that has just ended, for the audit log.
#[derive(Debug, PartialEq)]
pub struct Ended {
    pub id: String,
    pub reason: String,
    pub at: i64,
}

/// The relay's in-memory state. Every method takes the time so tests can drive it.
#[derive(Default)]
pub struct Relay {
    sessions: HashMap<String, Session>,
    nodes: HashMap<String, NodeQueue>,
}

impl Relay {
    fn push(&mut self, node: &str, event: Value) {
        let queue = self.nodes.entry(node.to_owned()).or_default();
        queue.next += 1;
        let seq = queue.next;
        queue.events.push_back((seq, event));
        // Why: a worker that stopped polling must not grow this without bound.
        while queue.events.len() > 4096 {
            queue.events.pop_front();
        }
    }

    pub fn worker_connected(&self, node: &str, at: i64) -> bool {
        self.nodes
            .get(node)
            .is_some_and(|q| at - q.worker_seen <= WORKER_GONE)
    }

    pub fn open_count(&self, node: &str) -> usize {
        self.sessions
            .values()
            .filter(|s| s.node == node && s.ended.is_none())
            .count()
    }

    pub fn open(
        &mut self,
        node: &str,
        opened_by: &str,
        device: &str,
        cols: u64,
        rows: u64,
        at: i64,
    ) -> Result<String, &'static str> {
        if !self.worker_connected(node, at) {
            return Err("terminal_worker_offline");
        }
        if self.open_count(node) >= MAX_PER_NODE {
            return Err("terminal_limit");
        }
        let session = id();
        self.sessions.insert(
            session.clone(),
            Session {
                node: node.to_owned(),
                opened_by: opened_by.to_owned(),
                device: device.to_owned(),
                started: at,
                activity: at,
                browser_seen: at,
                ..Default::default()
            },
        );
        self.push(
            node,
            json!({"type": "open", "id": session, "cols": cols, "rows": rows}),
        );
        Ok(session)
    }

    fn pending_input(&self, node: &str) -> usize {
        self.nodes.get(node).map_or(0, |q| {
            q.events
                .iter()
                .filter_map(|(_, e)| e["data"].as_str())
                .map(str::len)
                .sum()
        })
    }

    pub fn write(
        &mut self,
        session: &str,
        device: &str,
        data: &str,
        size: Option<(u64, u64)>,
        at: i64,
    ) -> Result<(), &'static str> {
        let node = self
            .sessions
            .get(session)
            .filter(|s| s.ended.is_none() && s.device == device)
            .ok_or("terminal_not_found")?
            .node
            .clone();
        let busy = !data.is_empty() && self.pending_input(&node) + data.len() > MAX_PENDING_INPUT;
        let Some(live) = self.sessions.get_mut(session) else {
            return Err("terminal_not_found");
        };
        live.browser_seen = at;
        if busy {
            return Err("terminal_busy");
        }
        if !data.is_empty() {
            live.activity = at;
            self.push(&node, json!({"type": "input", "id": session, "data": data}));
        }
        if let Some((cols, rows)) = size {
            self.push(
                &node,
                json!({"type": "resize", "id": session, "cols": cols, "rows": rows}),
            );
        }
        Ok(())
    }

    /// Output after byte `after`: (text, next offset, ended reason, whether some was dropped).
    pub fn read(
        &mut self,
        session: &str,
        device: &str,
        after: u64,
        at: i64,
    ) -> Option<(String, u64, Option<String>, bool)> {
        let s = self
            .sessions
            .get_mut(session)
            .filter(|s| s.device == device)?;
        s.browser_seen = at;
        let first = s.output.front().map_or(s.end_offset, |(start, _)| *start);
        let text: String = s
            .output
            .iter()
            .filter(|(start, _)| *start >= after)
            .map(|(_, chunk)| chunk.as_str())
            .collect();
        Some((text, s.end_offset, s.ended.clone(), after < first))
    }

    pub fn has_news(&self, session: &str, after: u64) -> bool {
        self.sessions
            .get(session)
            .is_none_or(|s| s.end_offset > after || s.ended.is_some())
    }

    pub fn end(&mut self, session: &str, reason: &str, at: i64) -> Option<Ended> {
        let s = self.sessions.get_mut(session)?;
        if s.ended.is_some() {
            return None;
        }
        s.ended = Some(reason.to_owned());
        s.ended_at = at;
        let node = s.node.clone();
        // The worker's own report of an exit needs no reply; anything else stops its shell.
        if reason != "exited" {
            self.push(&node, json!({"type": "end", "id": session}));
        }
        Some(Ended {
            id: session.to_owned(),
            reason: reason.to_owned(),
            at,
        })
    }

    /// Events for the worker after `after`, dropping the ones it has acknowledged.
    pub fn worker_events(&mut self, node: &str, after: u64, at: i64) -> (Vec<Value>, u64) {
        let queue = self.nodes.entry(node.to_owned()).or_default();
        queue.worker_seen = at;
        // A restarted worker starts again from 0; it must not skip what is queued.
        let after = if after > queue.next { 0 } else { after };
        while queue.events.front().is_some_and(|(seq, _)| *seq <= after) {
            queue.events.pop_front();
        }
        let events = queue
            .events
            .iter()
            .map(|(seq, e)| json!({"seq": seq, "event": e}))
            .collect();
        (events, queue.next)
    }

    pub fn worker_has_news(&self, node: &str, after: u64) -> bool {
        self.nodes
            .get(node)
            .is_some_and(|q| q.next > after || after > q.next)
    }

    /// Appends what the shell printed; returns the session's end if the worker says it exited.
    pub fn output(
        &mut self,
        node: &str,
        session: &str,
        data: &str,
        exited: bool,
        at: i64,
    ) -> Result<Option<Ended>, &'static str> {
        let s = self
            .sessions
            .get_mut(session)
            .filter(|s| s.node == node)
            .ok_or("terminal_not_found")?;
        if !data.is_empty() && s.ended.is_none() {
            s.activity = at;
            s.output.push_back((s.end_offset, data.to_owned()));
            s.end_offset += data.len() as u64;
            let mut held: usize = s.output.iter().map(|(_, c)| c.len()).sum();
            while held > BUFFER_BYTES && s.output.len() > 1 {
                held -= s.output.pop_front().map_or(0, |(_, c)| c.len());
            }
        }
        Ok(if exited {
            self.end(session, "exited", at)
        } else {
            None
        })
    }

    /// Ends idle and abandoned sessions and forgets long-ended ones.
    pub fn sweep(&mut self, at: i64) -> Vec<Ended> {
        let mut due = Vec::new();
        for (id, s) in &self.sessions {
            if s.ended.is_some() {
                continue;
            }
            let reason = if at - s.activity > IDLE_LIMIT {
                "idle"
            } else if at - s.browser_seen > BROWSER_GONE {
                "browser_closed"
            } else if !self
                .nodes
                .get(&s.node)
                .is_some_and(|q| at - q.worker_seen <= WORKER_GONE)
            {
                "worker_offline"
            } else {
                continue;
            };
            due.push((id.clone(), reason));
        }
        let ended = due
            .into_iter()
            .filter_map(|(id, reason)| self.end(&id, reason, at))
            .collect();
        self.sessions
            .retain(|_, s| s.ended.is_none() || at - s.ended_at <= KEEP_ENDED);
        ended
    }

    /// Open sessions on a node, for the controller page.
    pub fn sessions_for(&self, node: &str, at: i64) -> Vec<Value> {
        let mut list: Vec<Value> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.node == node && s.ended.is_none())
            .map(|(id, s)| json!({"id": id, "opened_by": s.opened_by, "started": s.started, "idle": at - s.activity}))
            .collect();
        list.sort_by_key(|s| s["started"].as_i64());
        list
    }

    fn session_node(&self, session: &str) -> Option<String> {
        self.sessions.get(session).map(|s| s.node.clone())
    }
}

struct Hub {
    relay: Mutex<Relay>,
    changed: tokio::sync::watch::Sender<u64>,
}

fn hub() -> &'static Hub {
    static HUB: OnceLock<Hub> = OnceLock::new();
    HUB.get_or_init(|| Hub {
        relay: Mutex::new(Relay::default()),
        changed: tokio::sync::watch::channel(0).0,
    })
}

fn with_relay<T>(f: impl FnOnce(&mut Relay) -> T) -> T {
    let hub = hub();
    let mut relay = hub
        .relay
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let result = f(&mut relay);
    drop(relay);
    hub.changed.send_modify(|v| *v = v.wrapping_add(1));
    result
}

/// Waits until `ready` holds or the poll time runs out.
async fn wait(ready: impl Fn(&Relay) -> bool) {
    let hub = hub();
    let mut changes = hub.changed.subscribe();
    let deadline = tokio::time::Instant::now() + POLL;
    loop {
        {
            let relay = hub
                .relay
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if ready(&relay) {
                return;
            }
        }
        if tokio::time::timeout_at(deadline, changes.changed())
            .await
            .is_err()
        {
            return;
        }
    }
}

async fn blocking<T: Send + 'static>(
    db: &Db,
    f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let db = db.clone();
    tokio::task::spawn_blocking(move || {
        let conn = db.lock().map_err(|e| e.to_string())?;
        f(&conn)
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn record(db: &Db, ended: Vec<Ended>) {
    if ended.is_empty() {
        return;
    }
    let result = blocking(db, move |conn| {
        for e in ended {
            conn.execute(
                "UPDATE terminal_sessions SET ended=?2,end_reason=?3 WHERE id=?1 AND ended IS NULL",
                params![e.id, e.at, e.reason],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .await;
    // Why: the audit log is secondary; a failed write must not break the session itself.
    if let Err(error) = result {
        eprintln!("Terminal audit log: {error}");
    }
}

fn json_reply(status: u16, value: Value) -> HttpResponse {
    let mut reply = response(status, value.to_string(), "application/json");
    reply.headers_mut().insert(
        hyper::header::CACHE_CONTROL,
        hyper::header::HeaderValue::from_static("no-store"),
    );
    reply
}

fn refusal(status: u16, reason: &str) -> HttpResponse {
    json_reply(status, json!({"error": message(reason), "reason": reason}))
}

fn size(v: &Value) -> Option<(u64, u64)> {
    let cols = v["cols"].as_u64().filter(|c| (2..=1000).contains(c))?;
    let rows = v["rows"].as_u64().filter(|r| (2..=1000).contains(r))?;
    Some((cols, rows))
}

/// What the request needs to decide on access.
pub struct Caller<'a> {
    pub supplied: &'a str,
    pub root: &'a str,
    pub tailscale_refusal: Option<&'static str>,
    pub login: Option<&'a str>,
}

/// Handles `/api/terminal/*` (browser) and `/api/worker/terminal/*` (worker), or returns None.
pub async fn handle(db: &Db, path: &str, body: &[u8], caller: Caller<'_>) -> Option<HttpResponse> {
    if !path.starts_with("/api/terminal/") && !path.starts_with("/api/worker/terminal/") {
        return None;
    }
    let v: Value = match serde_json::from_slice(if body.is_empty() { b"{}" } else { body }) {
        Ok(v @ Value::Object(_)) => v,
        _ => return Some(json_reply(400, json!({"error": "Send a JSON object"}))),
    };
    let at = now();
    let swept = with_relay(|r| r.sweep(at));
    record(db, swept).await;
    Some(match path.strip_prefix("/api/worker/") {
        Some(worker_path) => worker(db, worker_path, &v, caller.supplied).await,
        None => browser(db, path, &v, caller).await,
    })
}

async fn worker(db: &Db, path: &str, v: &Value, supplied: &str) -> HttpResponse {
    let supplied_digest = digest(supplied);
    let node = blocking(db, move |conn| {
        conn.query_row(
            "SELECT node_id FROM worker_credentials WHERE digest=?1",
            [supplied_digest],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| e.to_string())
    })
    .await;
    let node = match node {
        Ok(Some(node)) if v["node_id"].as_str() == Some(node.as_str()) => node,
        Ok(Some(_)) => return response(403, "Worker identity mismatch", "text/plain"),
        Ok(None) => return response(401, "Unauthorized", "text/plain"),
        Err(_) => return response(500, "Internal error", "text/plain"),
    };
    match path {
        "terminal/poll" => {
            let after = v["after"].as_u64().unwrap_or(0);
            let n = node.clone();
            with_relay(|r| r.worker_events(&n, after, now()));
            wait(|r| r.worker_has_news(&node, after)).await;
            let (events, next) = with_relay(|r| r.worker_events(&node, after, now()));
            json_reply(200, json!({"events": events, "next": next}))
        }
        "terminal/output" => {
            let (Some(session), data) = (v["id"].as_str(), v["data"].as_str().unwrap_or("")) else {
                return json_reply(400, json!({"error": "id required"}));
            };
            if data.len() > MAX_OUTPUT {
                return json_reply(413, json!({"error": "Output chunk too large"}));
            }
            let exited = v["exited"] == true;
            match with_relay(|r| r.output(&node, session, data, exited, now())) {
                Ok(ended) => {
                    record(db, ended.into_iter().collect()).await;
                    json_reply(200, json!({"ok": true}))
                }
                // The browser already ended it; tell the worker to stop the shell.
                Err(reason) => json_reply(
                    404,
                    json!({"error": message(reason), "reason": reason, "end": true}),
                ),
            }
        }
        _ => response(404, "Not found", "text/plain"),
    }
}

async fn browser(db: &Db, path: &str, v: &Value, caller: Caller<'_>) -> HttpResponse {
    let (supplied, root) = (caller.supplied.to_owned(), caller.root.to_owned());
    let (refused, login) = (caller.tailscale_refusal, caller.login.map(str::to_owned));
    let checked = blocking(db, move |conn| {
        let admin = supplied == root
            || conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM paired_devices WHERE digest=?1 AND expires>?2 AND owner=?3)",
                    params![digest(&supplied), now(), digest(&root)],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(|e| e.to_string())?;
        let access = browser_access(conn, &supplied, &root, refused, login.as_deref(), now())?;
        Ok((admin, access, sign_in_limit(conn)?, sign_in_limit_change(conn)?))
    })
    .await;
    let (admin, access, limit, limit_changed) = match checked {
        Ok(checked) => checked,
        Err(_) => return response(500, "Internal error", "text/plain"),
    };
    if !admin {
        return response(401, "Unauthorized", "text/plain");
    }
    match path {
        "/api/terminal/status" => {
            let Some(node) = v["node_id"].as_str().map(str::to_owned) else {
                return json_reply(400, json!({"error": "node_id required"}));
            };
            let n = node.clone();
            let found = blocking(db, move |conn| {
                let policy: Option<Option<String>> = conn
                    .query_row("SELECT policy FROM nodes WHERE id=?1", [&n], |r| r.get(0))
                    .optional()
                    .map_err(|e| e.to_string())?;
                let mut statement = conn
                    .prepare("SELECT id,opened_by,started,ended,end_reason FROM terminal_sessions WHERE node_id=?1 ORDER BY started DESC LIMIT 20")
                    .map_err(|e| e.to_string())?;
                let log = statement
                    .query_map([&n], |r| {
                        Ok(json!({"id": r.get::<_, String>(0)?, "opened_by": r.get::<_, String>(1)?, "started": r.get::<_, i64>(2)?, "ended": r.get::<_, Option<i64>>(3)?, "end_reason": r.get::<_, Option<String>>(4)?}))
                    })
                    .map_err(|e| e.to_string())?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?;
                Ok(policy.map(|p| (p, log)))
            })
            .await;
            let (policy, log) = match found {
                Ok(Some(found)) => found,
                Ok(None) => return json_reply(404, json!({"error": "No such node"})),
                Err(_) => return response(500, "Internal error", "text/plain"),
            };
            let allowed = policy
                .and_then(|p| serde_json::from_str::<Value>(&p).ok())
                .is_some_and(|p| p["terminal"] == true);
            let at = now();
            let (connected, open) = {
                let relay = hub().relay.lock().unwrap_or_else(|p| p.into_inner());
                (
                    relay.worker_connected(&node, at),
                    relay.sessions_for(&node, at),
                )
            };
            let access = match &access {
                Ok(login) => json!({"ok": true, "login": login}),
                Err(reason) => json!({"ok": false, "reason": reason, "message": message(reason)}),
            };
            json_reply(
                200,
                json!({
                    "allowed_on_machine": allowed,
                    "worker_connected": connected,
                    "access": access,
                    "sign_in_limit": limit,
                    "sign_in_limit_changed": limit_changed,
                    "max_sessions": MAX_PER_NODE,
                    "idle_limit": IDLE_LIMIT,
                    "open": open,
                    "log": log,
                }),
            )
        }
        "/api/terminal/settings" => {
            // Loosening the limit needs the same proof as opening a terminal.
            let login = match access {
                Ok(login) => login,
                Err(reason) => return refusal(403, reason),
            };
            let limit = match &v["max_sign_in_age"] {
                Value::Null => None,
                other => match other.as_i64() {
                    Some(l) => Some(l),
                    None => {
                        return json_reply(
                            400,
                            json!({"error": "max_sign_in_age must be seconds or null"}),
                        )
                    }
                },
            };
            match blocking(db, move |conn| {
                save_sign_in_limit(conn, limit, &login, now())
            })
            .await
            {
                Ok(()) => json_reply(200, json!({"sign_in_limit": limit})),
                Err(error) => json_reply(400, json!({"error": error})),
            }
        }
        _ => {
            let login = match access {
                Ok(login) => login,
                Err(reason) => return refusal(403, reason),
            };
            browser_session(db, path, v, &login, &digest(caller.supplied)).await
        }
    }
}

async fn browser_session(
    db: &Db,
    path: &str,
    v: &Value,
    login: &str,
    device: &str,
) -> HttpResponse {
    match path {
        "/api/terminal/open" => {
            let Some(node) = v["node_id"].as_str().map(str::to_owned) else {
                return json_reply(400, json!({"error": "node_id required"}));
            };
            let n = node.clone();
            let allowed = blocking(db, move |conn| {
                let policy: Option<Option<String>> = conn
                    .query_row("SELECT policy FROM nodes WHERE id=?1", [&n], |r| r.get(0))
                    .optional()
                    .map_err(|e| e.to_string())?;
                Ok(policy
                    .flatten()
                    .and_then(|p| serde_json::from_str::<Value>(&p).ok())
                    .is_some_and(|p| p["terminal"] == true))
            })
            .await;
            match allowed {
                Ok(true) => {}
                Ok(false) => return refusal(403, "terminal_not_allowed_on_machine"),
                Err(_) => return response(500, "Internal error", "text/plain"),
            }
            let (cols, rows) = size(v).unwrap_or((80, 24));
            let opened = with_relay(|r| r.open(&node, login, device, cols, rows, now()));
            let session = match opened {
                Ok(session) => session,
                Err(reason) => return refusal(409, reason),
            };
            let (s, n, who, at) = (session.clone(), node.clone(), login.to_owned(), now());
            let logged = blocking(db, move |conn| {
                conn.execute(
                    "INSERT INTO terminal_sessions(id,node_id,opened_by,started) VALUES(?1,?2,?3,?4)",
                    params![s, n, who, at],
                )
                .map_err(|e| e.to_string())
            })
            .await;
            if let Err(error) = logged {
                eprintln!("Terminal audit log: {error}");
            }
            json_reply(
                200,
                json!({"id": session, "node_id": node, "idle_limit": IDLE_LIMIT}),
            )
        }
        "/api/terminal/write" => {
            let Some(session) = v["id"].as_str() else {
                return json_reply(400, json!({"error": "id required"}));
            };
            let data = v["data"].as_str().unwrap_or("");
            if data.len() > MAX_INPUT {
                return json_reply(413, json!({"error": "Input too large"}));
            }
            match with_relay(|r| r.write(session, device, data, size(v), now())) {
                Ok(()) => json_reply(200, json!({"ok": true})),
                Err("terminal_busy") => refusal(429, "terminal_busy"),
                Err(reason) => refusal(404, reason),
            }
        }
        "/api/terminal/read" => {
            let Some(session) = v["id"].as_str().map(str::to_owned) else {
                return json_reply(400, json!({"error": "id required"}));
            };
            let after = v["after"].as_u64().unwrap_or(0);
            if with_relay(|r| r.read(&session, device, after, now())).is_none() {
                return refusal(404, "terminal_not_found");
            }
            wait(|r| r.has_news(&session, after)).await;
            match with_relay(|r| r.read(&session, device, after, now())) {
                Some((data, next, ended, dropped)) => json_reply(
                    200,
                    json!({"data": data, "next": next, "ended": ended, "dropped": dropped}),
                ),
                None => refusal(404, "terminal_not_found"),
            }
        }
        "/api/terminal/end" => {
            let Some(session) = v["id"].as_str() else {
                return json_reply(400, json!({"error": "id required"}));
            };
            let ended = with_relay(|r| {
                r.session_node(session)?;
                Some(r.end(session, "ended_in_browser", now()))
            });
            match ended {
                Some(ended) => {
                    record(db, ended.into_iter().collect()).await;
                    json_reply(200, json!({"ok": true}))
                }
                None => refusal(404, "terminal_not_found"),
            }
        }
        _ => response(404, "Not found", "text/plain"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connected(relay: &mut Relay, node: &str, at: i64) {
        relay.worker_events(node, 0, at);
    }

    #[test]
    fn a_session_relays_input_and_output_in_order() {
        let mut relay = Relay::default();
        assert_eq!(
            relay.open("pc", "don", "dev", 80, 24, 100),
            Err("terminal_worker_offline")
        );
        connected(&mut relay, "pc", 100);
        let id = relay.open("pc", "don", "dev", 80, 24, 100).unwrap();
        relay
            .write(&id, "dev", "ls\r", Some((100, 30)), 101)
            .unwrap();
        let (events, next) = relay.worker_events("pc", 0, 102);
        let kinds: Vec<_> = events
            .iter()
            .map(|e| e["event"]["type"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["open", "input", "resize"]);
        assert_eq!(events[1]["event"]["data"], "ls\r");
        // Acknowledged events are not sent again.
        assert!(relay.worker_events("pc", next, 103).0.is_empty());
        relay.output("pc", &id, "file.txt\r\n", false, 104).unwrap();
        relay.output("pc", &id, "$ ", false, 104).unwrap();
        let (text, end, ended, dropped) = relay.read(&id, "dev", 0, 105).unwrap();
        assert_eq!(
            (text.as_str(), end, ended, dropped),
            ("file.txt\r\n$ ", 12, None, false)
        );
        assert!(!relay.has_news(&id, end));
        assert_eq!(relay.read(&id, "dev", 10, 105).unwrap().0, "$ ");
        assert_eq!(
            relay.output("other", &id, "x", false, 106),
            Err("terminal_not_found")
        );
    }

    #[test]
    fn at_most_two_per_node_and_ending_tells_the_worker() {
        let mut relay = Relay::default();
        connected(&mut relay, "pc", 0);
        let first = relay.open("pc", "don", "dev", 80, 24, 0).unwrap();
        relay.open("pc", "don", "dev", 80, 24, 0).unwrap();
        assert_eq!(
            relay.open("pc", "don", "dev", 80, 24, 0),
            Err("terminal_limit")
        );
        let ended = relay.end(&first, "ended_in_browser", 5).unwrap();
        assert_eq!(ended.reason, "ended_in_browser");
        assert!(relay.end(&first, "again", 6).is_none());
        let (events, _) = relay.worker_events("pc", 0, 6);
        assert_eq!(
            events.last().unwrap()["event"],
            json!({"type": "end", "id": first})
        );
        assert!(relay.open("pc", "don", "dev", 80, 24, 6).is_ok());
        assert_eq!(
            relay.write(&first, "dev", "x", None, 7),
            Err("terminal_not_found")
        );
        assert_eq!(
            relay.read(&first, "dev", 0, 7).unwrap().2.as_deref(),
            Some("ended_in_browser")
        );
        // The worker reporting an exit ends it without echoing an end event back.
        let mut relay = Relay::default();
        connected(&mut relay, "pc", 0);
        let id = relay.open("pc", "don", "dev", 80, 24, 0).unwrap();
        let (_, next) = relay.worker_events("pc", 0, 1);
        assert_eq!(
            relay
                .output("pc", &id, "bye", true, 2)
                .unwrap()
                .unwrap()
                .reason,
            "exited"
        );
        assert!(relay.worker_events("pc", next, 3).0.is_empty());
    }

    #[test]
    fn sweep_ends_idle_abandoned_and_orphaned_sessions() {
        let mut relay = Relay::default();
        connected(&mut relay, "pc", 0);
        let idle = relay.open("pc", "don", "dev", 80, 24, 0).unwrap();
        let kept = relay.open("pc", "don", "dev", 80, 24, 0).unwrap();
        for at in (60..=IDLE_LIMIT + 60).step_by(60) {
            connected(&mut relay, "pc", at);
            relay.read(&idle, "dev", 0, at);
            relay.write(&kept, "dev", "x", None, at).unwrap();
        }
        let ended = relay.sweep(IDLE_LIMIT + 61);
        assert_eq!(
            ended,
            vec![Ended {
                id: idle.clone(),
                reason: "idle".into(),
                at: IDLE_LIMIT + 61
            }]
        );
        let at = IDLE_LIMIT + 61 + BROWSER_GONE + 1;
        connected(&mut relay, "pc", at);
        assert_eq!(relay.sweep(at)[0].reason, "browser_closed");
        connected(&mut relay, "pc", at);
        let orphan = relay.open("pc", "don", "dev", 80, 24, at).unwrap();
        relay.read(&orphan, "dev", 0, at + WORKER_GONE + 1);
        assert_eq!(
            relay.sweep(at + WORKER_GONE + 1)[0].reason,
            "worker_offline"
        );
        // Long-ended sessions are forgotten.
        relay.sweep(at + WORKER_GONE + KEEP_ENDED + 2);
        assert!(relay.read(&orphan, "dev", 0, at).is_none());
    }

    #[test]
    fn output_keeps_a_bounded_tail_and_reports_what_was_dropped() {
        let mut relay = Relay::default();
        connected(&mut relay, "pc", 0);
        let id = relay.open("pc", "don", "dev", 80, 24, 0).unwrap();
        let chunk = "y".repeat(64 * 1024);
        for _ in 0..6 {
            relay.output("pc", &id, &chunk, false, 1).unwrap();
        }
        let (text, end, _, dropped) = relay.read(&id, "dev", 0, 2).unwrap();
        assert!(dropped && text.len() <= BUFFER_BYTES && end == 6 * 64 * 1024);
    }

    #[test]
    fn a_restarted_worker_gets_the_queue_again() {
        let mut relay = Relay::default();
        connected(&mut relay, "pc", 0);
        relay.open("pc", "don", "dev", 80, 24, 0).unwrap();
        let (events, next) = relay.worker_events("pc", 99, 1);
        assert_eq!((events.len(), next), (1, 1));
    }

    #[test]
    fn access_needs_tailscale_a_device_sign_in_and_a_recent_one() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        crate::pairing::setup(&db).unwrap();
        setup(&db).unwrap();
        let root = "root-token";
        db.execute(
            "INSERT INTO paired_devices(id,digest,created,expires,owner,login) VALUES('d', ?1, ?2, ?3, ?4, 'Don@Example.com'), ('qr', ?5, ?2, ?3, ?4, NULL)",
            params![digest("device"), 1_000, 10_000_000_000i64, digest(root), digest("qr-device")],
        )
        .unwrap();
        let check = |supplied: &str, refusal, at| {
            browser_access(&db, supplied, root, refusal, Some("don@example.com"), at).unwrap()
        };
        assert_eq!(
            check("device", Some("tailscale_login_not_allowed"), 2_000),
            Err("terminal_needs_tailscale")
        );
        assert_eq!(
            check(root, None, 2_000),
            Err("terminal_needs_tailscale_sign_in")
        );
        assert_eq!(
            check("other", None, 2_000),
            Err("terminal_needs_tailscale_sign_in")
        );
        assert_eq!(check("device", None, 2_000), Ok("don@example.com".into()));
        // A QR-paired device is no Tailscale sign-in, and a credential holds to its own login.
        assert_eq!(
            check("qr-device", None, 2_000),
            Err("terminal_needs_tailscale_sign_in")
        );
        assert_eq!(
            browser_access(
                &db,
                "device",
                root,
                None,
                Some("someone@example.com"),
                2_000
            )
            .unwrap(),
            Err("terminal_needs_tailscale_sign_in")
        );
        assert_eq!(
            check("device", None, 1_000 + DEFAULT_SIGN_IN_AGE + 1),
            Err("terminal_sign_in_too_old")
        );
        save_sign_in_limit(&db, None, "don", 5).unwrap();
        assert_eq!(
            check("device", None, 1_000 + DEFAULT_SIGN_IN_AGE + 1),
            Ok("don@example.com".into())
        );
        save_sign_in_limit(&db, Some(MIN_SIGN_IN_AGE), "don", 6).unwrap();
        assert_eq!(
            check("device", None, 1_000 + MIN_SIGN_IN_AGE + 1),
            Err("terminal_sign_in_too_old")
        );
        assert!(save_sign_in_limit(&db, Some(60), "don", 7).is_err());
        assert!(save_sign_in_limit(&db, Some(MAX_SIGN_IN_AGE + 1), "don", 8).is_err());
        // The last accepted change is kept for the audit log.
        assert_eq!(
            sign_in_limit_change(&db).unwrap(),
            json!({"by": "don", "at": 6})
        );
    }

    #[test]
    fn only_the_browser_that_opened_a_session_reads_or_types_in_it() {
        let mut relay = Relay::default();
        connected(&mut relay, "pc", 0);
        let id = relay.open("pc", "don", "dev", 80, 24, 0).unwrap();
        relay.output("pc", &id, "secret", false, 1).unwrap();
        assert!(relay.read(&id, "other", 0, 2).is_none());
        assert_eq!(
            relay.write(&id, "other", "x", None, 2),
            Err("terminal_not_found")
        );
        assert_eq!(relay.read(&id, "dev", 0, 2).unwrap().0, "secret");
    }

    #[test]
    fn input_a_worker_is_not_collecting_is_refused_past_a_bound() {
        let mut relay = Relay::default();
        connected(&mut relay, "pc", 0);
        let id = relay.open("pc", "don", "dev", 80, 24, 0).unwrap();
        let chunk = "x".repeat(MAX_INPUT);
        for _ in 0..MAX_PENDING_INPUT / MAX_INPUT {
            relay.write(&id, "dev", &chunk, None, 1).unwrap();
        }
        assert_eq!(
            relay.write(&id, "dev", &chunk, None, 1),
            Err("terminal_busy")
        );
        // A resize still goes through, and once the worker collects, typing works again.
        assert!(relay.write(&id, "dev", "", Some((90, 30)), 1).is_ok());
        let (_, next) = relay.worker_events("pc", 0, 2);
        relay.worker_events("pc", next, 2);
        assert!(relay.write(&id, "dev", &chunk, None, 3).is_ok());
    }
}
