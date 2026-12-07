//! Runs that execute Monti tickets. Xenia acts as a Monti worker: creating a job for a ticket
//! claims the ticket and records the job as its run, heartbeats keep the claim while the job
//! is live, and a finished job moves the ticket to review (or releases it when the job failed).
//!
//! Network calls never run while the controller database is locked.
use hyper::Method;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::time::Duration;

type Result<T> = std::result::Result<T, String>;

/// How often live runs refresh their Monti claims and finished runs report back.
pub const TICK_INTERVAL: Duration = Duration::from_secs(15);
/// Monti's error for a refused call, kept apart so a refusal is final and an outage retries.
#[derive(Debug, PartialEq)]
pub struct Refusal {
    /// HTTP status, 0 when Monti could not be reached.
    pub status: u16,
    /// What Monti said.
    pub message: String,
}

impl Refusal {
    fn is_final(&self) -> bool {
        (400..500).contains(&self.status)
    }
}

/// Calls Monti's REST API.
pub trait Monti {
    /// Sends `body` to `path` and returns Monti's JSON.
    fn call(&self, method: &str, path: &str, body: Value) -> std::result::Result<Value, Refusal>;
}

impl<T: Monti + ?Sized> Monti for &T {
    fn call(&self, method: &str, path: &str, body: Value) -> std::result::Result<Value, Refusal> {
        (**self).call(method, path, body)
    }
}

/// Monti over HTTP, configured by `XENIA_MONTI_URL` and `XENIA_MONTI_TOKEN` (a Monti worker token).
/// The token is optional: worker agents bring their own (see `worker_agents`).
#[derive(Clone)]
pub struct HttpMonti {
    url: String,
    token: String,
    agent: ureq::Agent,
}

impl HttpMonti {
    /// Reads the configuration; `None` when `XENIA_MONTI_URL` is not set.
    pub fn from_env() -> Result<Option<Self>> {
        let Ok(url) = std::env::var("XENIA_MONTI_URL") else {
            return Ok(None);
        };
        crate::transport::validate(&url).map_err(|e| format!("XENIA_MONTI_URL: {e}"))?;
        let token = match std::env::var("XENIA_MONTI_TOKEN") {
            Ok(token) if token.trim().is_empty() => {
                return Err(
                    "XENIA_MONTI_TOKEN is empty; issue a token for Monti's Xenia worker".into(),
                )
            }
            Ok(token) => token,
            Err(_) => String::new(),
        };
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .max_redirects(0)
            .proxy(None)
            .http_status_as_error(false)
            .build()
            .into();
        Ok(Some(Self {
            url: url.trim_end_matches('/').to_owned(),
            token,
            agent,
        }))
    }

    /// Whether `XENIA_MONTI_TOKEN` was set, which manually started runs need.
    pub fn has_token(&self) -> bool {
        !self.token.is_empty()
    }

    /// The same Monti, called with another worker's token.
    pub fn with_token(&self, token: &str) -> Self {
        Self {
            token: token.to_owned(),
            ..self.clone()
        }
    }
}

impl Monti for HttpMonti {
    fn call(&self, method: &str, path: &str, body: Value) -> std::result::Result<Value, Refusal> {
        let url = format!("{}{path}", self.url);
        let auth = format!("Bearer {}", self.token);
        let sent = match method {
            "GET" => self.agent.get(&url).header("Authorization", &auth).call(),
            "PUT" => self
                .agent
                .put(&url)
                .header("Authorization", &auth)
                .header("Content-Type", "application/json")
                .send(body.to_string()),
            _ => self
                .agent
                .post(&url)
                .header("Authorization", &auth)
                .header("Content-Type", "application/json")
                .send(body.to_string()),
        };
        let mut reply = sent.map_err(|e| Refusal {
            status: 0,
            message: format!("Could not reach Monti: {e}"),
        })?;
        let status = reply.status().as_u16();
        let text = reply
            .body_mut()
            .with_config()
            .limit(1_000_000)
            .read_to_string()
            .unwrap_or_default();
        let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            return Ok(parsed);
        }
        let message = parsed["message"]
            .as_str()
            .or(parsed["code"].as_str())
            .map(|m| m.chars().take(300).collect())
            .unwrap_or_else(|| format!("HTTP {status}"));
        Err(Refusal { status, message })
    }
}

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS monti_links(job_id TEXT PRIMARY KEY, ticket_id TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'claimed', error TEXT, updated INTEGER NOT NULL);")
        .map_err(|e| e.to_string())?;
    // `agent_id`: the worker agent whose Monti token claimed the ticket; NULL for manual runs.
    // `agent_counted`: whether the agent's failure count has seen this run's outcome.
    for sql in [
        "ALTER TABLE monti_links ADD COLUMN agent_id TEXT",
        "ALTER TABLE monti_links ADD COLUMN agent_counted INTEGER NOT NULL DEFAULT 0",
    ] {
        if let Err(e) = db.execute(sql, []) {
            if !e.to_string().contains("duplicate column name") {
                return Err(e.to_string());
            }
        }
    }
    Ok(())
}

/// Monti ticket ids are UUIDs; anything else is refused before it reaches a URL.
fn ticket_id(v: &Value) -> Result<Option<String>> {
    match v.get("monti_ticket_id") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id))
            if !id.is_empty()
                && id.len() <= 64
                && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') =>
        {
            Ok(Some(id.clone()))
        }
        Some(_) => Err("monti_ticket_id must be a Monti ticket id".into()),
    }
}

/// A claim taken for a job that is not stored yet.
#[derive(Debug, PartialEq)]
pub struct Pending {
    pub ticket_id: String,
    pub job_id: String,
}

/// Before `POST /api/jobs` locks the database: claims the ticket in Monti and records the new
/// job as its run. Sets the private `_job_id` the job must be stored under; strips any sent one.
pub fn prepare(
    monti: Option<&dyn Monti>,
    method: &Method,
    path: &str,
    v: &mut Value,
) -> Result<Option<Pending>> {
    claim(monti, method, path, v).map_err(|refusal| refusal.message)
}

/// `prepare`, keeping Monti's status so a caller can tell a refused token from other refusals.
/// Errors raised before Monti is called carry status 0.
pub fn claim(
    monti: Option<&dyn Monti>,
    method: &Method,
    path: &str,
    v: &mut Value,
) -> std::result::Result<Option<Pending>, Refusal> {
    let local = |message: String| Refusal { status: 0, message };
    if let Some(body) = v.as_object_mut() {
        body.remove("_job_id");
    }
    if method != Method::POST || path != "/api/jobs" {
        return Ok(None);
    }
    let Some(ticket) = ticket_id(v).map_err(local)? else {
        return Ok(None);
    };
    let monti = monti.ok_or_else(|| local("This Xenia is not connected to Monti; set XENIA_MONTI_URL and XENIA_MONTI_TOKEN on the controller".into()))?;
    let job = crate::id();
    monti
        .call(
            "POST",
            &format!("/api/v1/tickets/{ticket}/claim"),
            json!({}),
        )
        .map_err(|r| Refusal {
            status: r.status,
            message: format!("Monti refused the claim: {}", r.message),
        })?;
    if let Err(refusal) = monti.call(
        "PUT",
        &format!("/api/v1/tickets/{ticket}/run"),
        json!({"system":"xenia","run_id":job}),
    ) {
        let _ = monti.call(
            "POST",
            &format!("/api/v1/tickets/{ticket}/release"),
            json!({"reason":"Xenia could not record its run"}),
        );
        return Err(Refusal {
            status: refusal.status,
            message: format!("Monti refused the run link: {}", refusal.message),
        });
    }
    v["_job_id"] = json!(job);
    Ok(Some(Pending {
        ticket_id: ticket,
        job_id: job,
    }))
}

/// After the locked part: stores the link when the job was created, otherwise gives the claim back.
pub fn settle(
    db: &crate::Db,
    monti: Option<&dyn Monti>,
    agent: Option<&str>,
    pending: Option<Pending>,
    created: &Result<Value>,
    at: i64,
) -> Result<()> {
    let Some(pending) = pending else {
        return Ok(());
    };
    match created {
        Ok(_) => db
            .lock()
            .map_err(|e| e.to_string())?
            .execute(
                "INSERT INTO monti_links(job_id,ticket_id,updated,agent_id) VALUES(?1,?2,?3,?4)",
                params![pending.job_id, pending.ticket_id, at, agent],
            )
            .map(|_| ())
            .map_err(|e| e.to_string()),
        Err(error) => {
            if let Some(monti) = monti {
                let reason = format!("Xenia could not create the job: {error}");
                let _ = monti.call(
                    "POST",
                    &format!("/api/v1/tickets/{}/release", pending.ticket_id),
                    json!({"reason":reason}),
                );
            }
            Ok(())
        }
    }
}

/// A worker agent whose token Monti refuses stops taking new work; the controller's own
/// token has no agent to pause.
fn refused(db: &crate::Db, token: Option<&str>, refusal: &Refusal, at: i64) -> Result<()> {
    match token {
        Some(token) if refusal.status == 401 || refusal.status == 403 => {
            crate::worker_agents::refuse_token(
                &*db.lock().map_err(|e| e.to_string())?,
                token,
                &refusal.message,
                at,
            )
        }
        _ => Ok(()),
    }
}

struct Due {
    job_id: String,
    ticket_id: String,
    state: String,
    node: Option<String>,
    branch: Option<String>,
    worktree: Option<String>,
    error: Option<String>,
    /// The claiming worker agent's Monti token; `None` means the controller's own token.
    token: Option<String>,
}

const LIVE: [&str; 4] = ["queued", "running", "cancel_requested", "unknown"];

/// Returns the Monti to call with a worker agent's token, or with the controller's own token
/// when given `None`. `None` back means that Monti cannot be called.
pub type Connect<'a> = dyn Fn(Option<&str>) -> Option<Box<dyn Monti + 'a>> + 'a;

/// Refreshes claims of live runs and reports finished ones. Safe to call repeatedly: a report
/// that Monti could not receive is retried next time, and a refused one is recorded. Each run
/// talks to Monti as the worker that claimed it, so a worker agent's claim stays its own.
pub fn tick(db: &crate::Db, connect: &Connect<'_>, at: i64) -> Result<()> {
    let due: Vec<Due> = {
        let db = db.lock().map_err(|e| e.to_string())?;
        let mut stmt = db
            .prepare("SELECT l.job_id,l.ticket_id,j.state,j.node_id,j.branch,j.worktree,j.error,a.monti_token FROM monti_links l JOIN jobs j ON j.id=l.job_id LEFT JOIN worker_agents a ON a.id=l.agent_id WHERE l.state='claimed' ORDER BY l.updated")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Due {
                    job_id: r.get(0)?,
                    ticket_id: r.get(1)?,
                    state: r.get(2)?,
                    node: r.get(3)?,
                    branch: r.get(4)?,
                    worktree: r.get(5)?,
                    error: r.get(6)?,
                    token: r.get(7)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(|e| e.to_string())?
    };
    let mut beating: Vec<Option<&str>> = Vec::new();
    for run in due.iter().filter(|d| LIVE.contains(&d.state.as_str())) {
        if !beating.contains(&run.token.as_deref()) {
            beating.push(run.token.as_deref());
        }
    }
    for token in beating {
        let Some(monti) = connect(token) else {
            continue;
        };
        if let Err(refusal) = monti.call("POST", "/api/v1/heartbeat", json!({})) {
            eprintln!("Monti heartbeat: {}", refusal.message);
            refused(db, token, &refusal, at)?;
        }
    }
    for run in due.iter().filter(|d| !LIVE.contains(&d.state.as_str())) {
        let Some(monti) = connect(run.token.as_deref()) else {
            eprintln!(
                "Monti report for job {}: no Monti token for this run",
                run.job_id
            );
            continue;
        };
        let outcome = report(monti.as_ref(), run);
        let (state, error) = match outcome {
            Ok(state) => (state, None),
            Err(refusal) if refusal.is_final() => {
                refused(db, run.token.as_deref(), &refusal, at)?;
                ("failed", Some(refusal.message))
            }
            Err(refusal) => {
                eprintln!("Monti report for job {}: {}", run.job_id, refusal.message);
                continue;
            }
        };
        db.lock()
            .map_err(|e| e.to_string())?
            .execute(
                "UPDATE monti_links SET state=?2,error=?3,updated=?4 WHERE job_id=?1",
                params![run.job_id, state, error, at],
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn report(monti: &dyn Monti, run: &Due) -> std::result::Result<&'static str, Refusal> {
    let ticket = &run.ticket_id;
    if run.state == "succeeded" {
        if let Some(branch) = &run.branch {
            monti.call(
                "PUT",
                &format!("/api/v1/tickets/{ticket}/run"),
                json!({"system":"xenia","run_id":run.job_id,"branch":branch}),
            )?;
        }
        let note = format!(
            "Xenia job {} finished on {}. Branch: {}. Worktree: {}.",
            run.job_id,
            run.node.as_deref().unwrap_or("an unknown machine"),
            run.branch.as_deref().unwrap_or("none"),
            run.worktree.as_deref().unwrap_or("none"),
        );
        monti.call(
            "POST",
            &format!("/api/v1/tickets/{ticket}/status"),
            json!({"to":"in_review","note":note}),
        )?;
        Ok("reported")
    } else {
        let reason = format!(
            "Xenia job {} {}: {}",
            run.job_id,
            run.state,
            run.error.as_deref().unwrap_or("no details")
        );
        monti.call(
            "POST",
            &format!("/api/v1/tickets/{ticket}/release"),
            json!({"reason":reason}),
        )?;
        Ok("released")
    }
}

/// `GET /api/monti-links`: each linked job's ticket and report state, newest first.
pub fn handle(db: &Connection, method: &Method, path: &str) -> Result<Option<Value>> {
    if method != Method::GET || path != "/api/monti-links" {
        return Ok(None);
    }
    let links = crate::list(db, "SELECT job_id,ticket_id,state,error,updated,agent_id FROM monti_links ORDER BY updated DESC LIMIT 200", &["job_id", "ticket_id", "state", "error", "updated", "agent_id"])?;
    Ok(Some(json!({"links":links})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct FakeMonti {
        calls: RefCell<Vec<(String, String, Value)>>,
        refuse: RefCell<Vec<(String, Refusal)>>,
    }

    impl FakeMonti {
        fn refuse(&self, path_part: &str, status: u16) {
            self.refuse.borrow_mut().push((
                path_part.into(),
                Refusal {
                    status,
                    message: format!("refused {status}"),
                },
            ));
        }
        fn paths(&self) -> Vec<String> {
            self.calls
                .borrow()
                .iter()
                .map(|(m, p, _)| format!("{m} {p}"))
                .collect()
        }
    }

    impl Monti for FakeMonti {
        fn call(
            &self,
            method: &str,
            path: &str,
            body: Value,
        ) -> std::result::Result<Value, Refusal> {
            self.calls
                .borrow_mut()
                .push((method.into(), path.into(), body));
            let mut refuse = self.refuse.borrow_mut();
            if let Some(i) = refuse
                .iter()
                .position(|(part, _)| path.contains(part.as_str()))
            {
                return Err(refuse.remove(i).1);
            }
            Ok(json!({}))
        }
    }

    const TICKET: &str = "0193a5e2-7c4b-7000-8000-000000000001";

    fn db() -> crate::Db {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE jobs(id TEXT PRIMARY KEY, state TEXT NOT NULL, node_id TEXT, branch TEXT, worktree TEXT, error TEXT);").unwrap();
        setup(&db).unwrap();
        crate::worker_agents::setup(&db).unwrap();
        Arc::new(Mutex::new(db))
    }

    fn job(db: &crate::Db, id: &str, state: &str) {
        db.lock()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO jobs VALUES(?1,?2,'mini','xenia/b','/w',?3)",
                params![
                    id,
                    state,
                    if state == "failed" {
                        Some("tests failed")
                    } else {
                        None
                    }
                ],
            )
            .unwrap();
        db.lock()
            .unwrap()
            .execute(
                "INSERT OR IGNORE INTO monti_links(job_id,ticket_id,updated) VALUES(?1,?2,0)",
                params![id, TICKET],
            )
            .unwrap();
    }

    fn link_state(db: &crate::Db, id: &str) -> (String, Option<String>) {
        db.lock()
            .unwrap()
            .query_row(
                "SELECT state,error FROM monti_links WHERE job_id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    }

    #[test]
    fn should_claim_and_link_before_the_job_is_stored() {
        let monti = FakeMonti::default();
        let mut v = json!({"project_id":"p","monti_ticket_id":TICKET,"_job_id":"forged"});
        let pending = prepare(Some(&monti), &Method::POST, "/api/jobs", &mut v)
            .unwrap()
            .unwrap();
        assert_eq!(v["_job_id"], json!(pending.job_id));
        assert_eq!(
            monti.paths(),
            vec![
                format!("POST /api/v1/tickets/{TICKET}/claim"),
                format!("PUT /api/v1/tickets/{TICKET}/run")
            ]
        );
        assert_eq!(
            monti.calls.borrow()[1].2,
            json!({"system":"xenia","run_id":pending.job_id})
        );

        let mut other = json!({"_job_id":"forged"});
        assert!(
            prepare(Some(&monti), &Method::POST, "/api/followup", &mut other)
                .unwrap()
                .is_none()
        );
        assert!(other.get("_job_id").is_none());
        let mut plain = json!({"project_id":"p"});
        assert!(prepare(None, &Method::POST, "/api/jobs", &mut plain)
            .unwrap()
            .is_none());
    }

    #[test]
    fn should_explain_refusals_and_give_back_a_half_made_claim() {
        let monti = FakeMonti::default();
        let mut bad = json!({"monti_ticket_id":"../etc"});
        assert!(prepare(Some(&monti), &Method::POST, "/api/jobs", &mut bad)
            .unwrap_err()
            .contains("Monti ticket id"));
        let mut v = json!({"monti_ticket_id":TICKET});
        assert!(prepare(None, &Method::POST, "/api/jobs", &mut v)
            .unwrap_err()
            .contains("XENIA_MONTI_URL"));
        monti.refuse("/claim", 409);
        assert!(prepare(Some(&monti), &Method::POST, "/api/jobs", &mut v)
            .unwrap_err()
            .contains("Monti refused the claim: refused 409"));
        monti.refuse("/run", 422);
        assert!(prepare(Some(&monti), &Method::POST, "/api/jobs", &mut v)
            .unwrap_err()
            .contains("run link"));
        assert_eq!(
            monti.paths().last().unwrap(),
            &format!("POST /api/v1/tickets/{TICKET}/release")
        );
    }

    #[test]
    fn should_store_the_link_or_release_the_claim() {
        let db = db();
        let monti = FakeMonti::default();
        let pending = || {
            Some(Pending {
                ticket_id: TICKET.into(),
                job_id: "j1".into(),
            })
        };
        settle(
            &db,
            Some(&monti),
            None,
            pending(),
            &Ok(json!({"id":"j1"})),
            5,
        )
        .unwrap();
        assert_eq!(link_state(&db, "j1"), ("claimed".into(), None));
        settle(
            &db,
            Some(&monti),
            None,
            pending(),
            &Err("Project not found".into()),
            5,
        )
        .unwrap();
        assert_eq!(
            monti.calls.borrow()[0].2["reason"],
            "Xenia could not create the job: Project not found"
        );
        settle(&db, None, None, None, &Ok(json!({})), 5).unwrap();
        settle(&db, None, None, pending(), &Err("x".into()), 5).unwrap();
    }

    #[test]
    fn should_heartbeat_live_runs_and_report_finished_ones() {
        let db = db();
        let monti = FakeMonti::default();
        job(&db, "live", "running");
        job(&db, "done", "succeeded");
        job(&db, "broken", "failed");
        tick(&db, &|_| Some(Box::new(&monti) as Box<dyn Monti>), 10).unwrap();
        let paths = monti.paths();
        assert_eq!(paths[0], "POST /api/v1/heartbeat");
        assert!(paths.contains(&format!("PUT /api/v1/tickets/{TICKET}/run")));
        let calls = monti.calls.borrow().clone();
        let status = calls
            .iter()
            .find(|(_, p, _)| p.ends_with("/status"))
            .unwrap();
        assert_eq!(status.2["to"], "in_review");
        assert_eq!(
            status.2["note"],
            "Xenia job done finished on mini. Branch: xenia/b. Worktree: /w."
        );
        let release = calls
            .iter()
            .find(|(_, p, _)| p.ends_with("/release"))
            .unwrap();
        assert_eq!(release.2["reason"], "Xenia job broken failed: tests failed");
        assert_eq!(link_state(&db, "done").0, "reported");
        assert_eq!(link_state(&db, "broken").0, "released");
        assert_eq!(link_state(&db, "live").0, "claimed");

        monti.calls.borrow_mut().clear();
        db.lock()
            .unwrap()
            .execute("UPDATE jobs SET state='canceled' WHERE id='live'", [])
            .unwrap();
        monti.refuse("/release", 0);
        monti.refuse("/heartbeat", 0);
        tick(&db, &|_| Some(Box::new(&monti) as Box<dyn Monti>), 20).unwrap();
        assert_eq!(link_state(&db, "live").0, "claimed", "an outage retries");
        monti.refuse("/release", 409);
        tick(&db, &|_| Some(Box::new(&monti) as Box<dyn Monti>), 30).unwrap();
        assert_eq!(
            link_state(&db, "live"),
            ("failed".into(), Some("refused 409".into()))
        );
        monti.calls.borrow_mut().clear();
        tick(&db, &|_| Some(Box::new(&monti) as Box<dyn Monti>), 40).unwrap();
        assert!(monti.calls.borrow().is_empty(), "nothing left to do");
    }

    #[test]
    fn should_list_links() {
        let db = db();
        job(&db, "j", "running");
        let conn = db.lock().unwrap();
        let listed = handle(&conn, &Method::GET, "/api/monti-links")
            .unwrap()
            .unwrap();
        assert_eq!(listed["links"][0]["ticket_id"], TICKET);
        assert!(handle(&conn, &Method::POST, "/api/monti-links")
            .unwrap()
            .is_none());
    }

    #[test]
    fn should_only_treat_client_errors_as_final() {
        assert!(Refusal {
            status: 409,
            message: String::new()
        }
        .is_final());
        assert!(!Refusal {
            status: 503,
            message: String::new()
        }
        .is_final());
        assert!(!Refusal {
            status: 0,
            message: String::new()
        }
        .is_final());
    }
}
