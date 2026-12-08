//! Dedicated worker agents: standing Xenia workers that work Monti's ready queue on their own.
//!
//! Each agent is bound to one machine and one runner and acts as its own Monti worker (its own
//! token), so Monti decides which tickets it is offered. A controller pass asks Monti for ready
//! work, claims the first ticket this agent can run, and creates the job through the same path
//! as `POST /api/jobs` with `monti_ticket_id`; `monti_link` keeps the claim alive and reports.
//! See `docs/worker-agents-spec.md`.
//!
//! Network calls never run while the controller database is locked.
use crate::monti_link::{self, Monti, Refusal};
use hyper::Method;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

type Result<T> = std::result::Result<T, String>;

/// How often the controller looks for agents that are due to ask Monti for work.
pub const PASS_INTERVAL: Duration = Duration::from_secs(5);
/// A node is online when it sent a heartbeat this recently (the PWA uses the same rule).
const ONLINE_SECONDS: i64 = 15;
/// How long an agent leaves a ticket alone after its run on that ticket did not succeed.
const COOLDOWN_SECONDS: i64 = 86_400;
/// Failed runs in a row after which an agent pauses itself.
const FAILURE_LIMIT: i64 = 3;
const DEFAULT_POLL_SECONDS: i64 = 60;
const POLL_SECONDS: std::ops::RangeInclusive<i64> = 15..=3_600;
const INSTRUCTIONS_LIMIT: usize = 20_000;
const PROMPT_LIMIT: usize = 100_000;
const LIVE: &str = "('queued','running','cancel_requested','unknown')";
/// Agents whose dispatch is between asking Monti and storing the job's link. Deleting one then
/// is refused, so a claim can never be left linked to an agent that no longer exists.
static DISPATCHING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Marks an agent as dispatching until dropped.
struct Dispatching(String);

impl Dispatching {
    fn start(id: &str) -> Result<Self> {
        DISPATCHING
            .lock()
            .map_err(|e| e.to_string())?
            .push(id.to_owned());
        Ok(Self(id.to_owned()))
    }
}

impl Drop for Dispatching {
    fn drop(&mut self) {
        if let Ok(mut busy) = DISPATCHING.lock() {
            if let Some(i) = busy.iter().position(|id| id == &self.0) {
                busy.remove(i);
            }
        }
    }
}

fn dispatching(id: &str) -> bool {
    DISPATCHING
        .lock()
        .map(|busy| busy.iter().any(|busy| busy == id))
        .unwrap_or(true)
}

const CLOSING: &str = "Work in this repository on the current branch and commit your changes. Finish with a short summary of what you did and anything left open. When this run succeeds, Xenia moves the Monti ticket to review.";

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS worker_agents(id TEXT PRIMARY KEY, name TEXT NOT NULL, node_id TEXT NOT NULL, runner TEXT NOT NULL, monti_token TEXT NOT NULL, instructions TEXT NOT NULL DEFAULT '', max_concurrent INTEGER NOT NULL DEFAULT 1, poll_seconds INTEGER NOT NULL DEFAULT 60, paused INTEGER NOT NULL DEFAULT 0, pause_reason TEXT, failures INTEGER NOT NULL DEFAULT 0, next_poll INTEGER NOT NULL DEFAULT 0, last_poll INTEGER, last_note TEXT, created INTEGER NOT NULL, updated INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS worker_agent_cooldowns(agent_id TEXT NOT NULL, ticket_id TEXT NOT NULL, until INTEGER NOT NULL, PRIMARY KEY(agent_id,ticket_id));",
    )
    .map_err(|e| e.to_string())
}

/// Pauses every agent that uses `token`, after Monti refused it (401/403) for a heartbeat or report.
pub fn refuse_token(db: &Connection, token: &str, message: &str, at: i64) -> Result<()> {
    db.execute(
        "UPDATE worker_agents SET paused=1,pause_reason=?2,last_note=?2,updated=?3 WHERE monti_token=?1 AND paused=0",
        params![token, format!("Monti refused this agent's token: {message}"), at],
    )
    .map(|_| ())
    .map_err(sql)
}

fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

/// The agent API. Uses GET and POST only, like the rest of the controller (CORS allows no more).
pub fn handle(
    db: &Connection,
    method: &Method,
    path: &str,
    v: &Value,
    at: i64,
) -> Result<Option<Value>> {
    if path == "/api/worker-agents" {
        return match *method {
            Method::GET => list(db, at).map(Some),
            Method::POST => create(db, v, at).map(Some),
            _ => Err("Use GET or POST".into()),
        };
    }
    let Some(rest) = path.strip_prefix("/api/worker-agents/") else {
        return Ok(None);
    };
    if method != Method::POST {
        return Err("Use POST".into());
    }
    let (id, action) = rest.split_once('/').unwrap_or((rest, ""));
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM worker_agents WHERE id=?1)",
            [id],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if !exists {
        return Err("Worker agent not found".into());
    }
    match action {
        "" => update(db, id, v, at),
        "pause" => {
            db.execute("UPDATE worker_agents SET paused=1,pause_reason='Paused by you',updated=?2 WHERE id=?1", params![id, at]).map_err(sql)?;
            Ok(json!({"id":id}))
        }
        "resume" => {
            db.execute("UPDATE worker_agents SET paused=0,pause_reason=NULL,failures=0,next_poll=0,updated=?2 WHERE id=?1", params![id, at]).map_err(sql)?;
            Ok(json!({"id":id}))
        }
        "delete" => {
            let claimed: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM monti_links WHERE agent_id=?1 AND state='claimed')",
                    [id],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            if claimed {
                return Err("This agent still holds a Monti claim; pause it and wait for its runs to finish and report".into());
            }
            // Why: a merge is reported to Monti with the claiming agent's token, so deleting it
            // while an approved pull request waits to merge would leave the ticket in review.
            let merging: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM monti_links l JOIN agent_prs p ON p.job_id=l.job_id WHERE l.agent_id=?1 AND l.state='reported' AND p.state IN ('approving','approved'))",
                    [id],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            if merging {
                return Err("This agent's approved pull request has not merged yet, and Monti hears about the merge with this agent's token; delete it once the pull request merges or is closed".into());
            }
            if dispatching(id) {
                return Err("This agent is starting a run; pause it and try again in a few seconds".into());
            }
            db.execute("DELETE FROM worker_agent_cooldowns WHERE agent_id=?1", [id])
                .map_err(sql)?;
            db.execute("DELETE FROM worker_agents WHERE id=?1", [id])
                .map_err(sql)?;
            Ok(json!({"id":id}))
        }
        _ => Err("Unknown worker agent action".into()),
    }
    .map(Some)
}

fn list(db: &Connection, at: i64) -> Result<Value> {
    let mut agents = crate::list_params(
        db,
        "SELECT a.id,a.name,a.node_id,n.name,a.runner,a.instructions,a.max_concurrent,a.poll_seconds,a.paused,a.pause_reason,a.failures,a.last_poll,a.last_note,substr(a.monti_token,-4),n.last_seen FROM worker_agents a LEFT JOIN nodes n ON n.id=a.node_id ORDER BY a.name",
        &["id", "name", "node_id", "node_name", "runner", "instructions", "max_concurrent", "poll_seconds", "paused", "pause_reason", "failures", "last_poll", "last_note", "token_hint", "last_seen"],
        [],
    )?;
    for agent in agents.as_array_mut().into_iter().flatten() {
        let id = agent["id"].as_str().unwrap_or("").to_owned();
        let live = crate::list_params(
            db,
            &format!("SELECT l.job_id,l.ticket_id,j.state FROM monti_links l JOIN jobs j ON j.id=l.job_id WHERE l.agent_id=?1 AND j.state IN {LIVE} ORDER BY j.created"),
            &["job_id", "ticket_id", "state"],
            [id.as_str()],
        )?;
        let online = agent["last_seen"]
            .as_i64()
            .is_some_and(|seen| at - seen < ONLINE_SECONDS);
        let working = live.as_array().is_some_and(|l| !l.is_empty());
        agent["status"] = json!(if agent["paused"] == json!(1) {
            "paused"
        } else if working {
            "working"
        } else if !online {
            "offline"
        } else {
            "idle"
        });
        agent["paused"] = json!(agent["paused"] == json!(1));
        agent["live_jobs"] = live;
        agent.as_object_mut().map(|a| a.remove("last_seen"));
    }
    Ok(json!({"agents":agents}))
}

struct Fields {
    name: Option<String>,
    node_id: Option<String>,
    runner: Option<String>,
    monti_token: Option<String>,
    instructions: Option<String>,
    max_concurrent: Option<i64>,
    poll_seconds: Option<i64>,
}

fn text(v: &Value, key: &str) -> Result<Option<String>> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim().to_owned())),
        Some(_) => Err(format!("{key} must be text")),
    }
}

fn number(v: &Value, key: &str) -> Result<Option<i64>> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(n) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("{key} must be a whole number")),
    }
}

fn fields(v: &Value) -> Result<Fields> {
    Ok(Fields {
        name: text(v, "name")?,
        node_id: text(v, "node_id")?,
        runner: text(v, "runner")?,
        monti_token: text(v, "monti_token")?,
        instructions: match v.get("instructions") {
            Some(Value::String(s)) => Some(s.clone()),
            None | Some(Value::Null) => None,
            Some(_) => return Err("instructions must be text".into()),
        },
        max_concurrent: number(v, "max_concurrent")?,
        poll_seconds: number(v, "poll_seconds")?,
    })
}

/// Checks the complete settings an agent would have after a create or update.
fn validate(
    db: &Connection,
    name: &str,
    node: &str,
    runner: &str,
    token: &str,
    instructions: &str,
    max_concurrent: i64,
    poll_seconds: i64,
) -> Result<()> {
    if name.is_empty() || name.chars().count() > 80 {
        return Err("Name the agent (up to 80 characters)".into());
    }
    if !["claude", "codex"].contains(&runner) {
        return Err("runner must be claude or codex".into());
    }
    if token.is_empty() || token.len() > 512 || token.chars().any(char::is_whitespace) {
        return Err("monti_token must be the Monti worker token issued for this agent".into());
    }
    if instructions.len() > INSTRUCTIONS_LIMIT {
        return Err(format!(
            "Instructions are limited to {INSTRUCTIONS_LIMIT} bytes"
        ));
    }
    if !POLL_SECONDS.contains(&poll_seconds) {
        return Err(format!(
            "poll_seconds must be between {} and {}",
            POLL_SECONDS.start(),
            POLL_SECONDS.end()
        ));
    }
    let node: Option<(i64, String)> = db
        .query_row(
            "SELECT capacity,runners FROM nodes WHERE id=?1",
            [node],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(sql)?;
    let (capacity, runners) = node.ok_or("Machine not found")?;
    let runners: Vec<String> = serde_json::from_str(&runners).unwrap_or_default();
    if !runners.iter().any(|r| r == runner) {
        return Err(format!("This machine does not report the {runner} runner"));
    }
    if max_concurrent < 1 || max_concurrent > capacity.max(1) {
        return Err(format!(
            "max_concurrent must be between 1 and the machine's capacity ({})",
            capacity.max(1)
        ));
    }
    Ok(())
}

fn create(db: &Connection, v: &Value, at: i64) -> Result<Value> {
    let f = fields(v)?;
    let name = f.name.unwrap_or_default();
    let node = f.node_id.ok_or("Choose a machine (node_id)")?;
    let runner = f.runner.ok_or("Choose a runner (claude or codex)")?;
    let token = f.monti_token.unwrap_or_default();
    let instructions = f.instructions.unwrap_or_default();
    let max_concurrent = f.max_concurrent.unwrap_or(1);
    let poll_seconds = f.poll_seconds.unwrap_or(DEFAULT_POLL_SECONDS);
    validate(
        db,
        &name,
        &node,
        &runner,
        &token,
        &instructions,
        max_concurrent,
        poll_seconds,
    )?;
    let id = crate::id();
    db.execute(
        "INSERT INTO worker_agents(id,name,node_id,runner,monti_token,instructions,max_concurrent,poll_seconds,created,updated) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?9)",
        params![id, name, node, runner, token, instructions, max_concurrent, poll_seconds, at],
    )
    .map_err(sql)?;
    Ok(json!({"id":id}))
}

fn update(db: &Connection, id: &str, v: &Value, at: i64) -> Result<Value> {
    let f = fields(v)?;
    let current: (String, String, String, String, String, i64, i64) = db
        .query_row(
            "SELECT name,node_id,runner,monti_token,instructions,max_concurrent,poll_seconds FROM worker_agents WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .map_err(sql)?;
    let name = f.name.unwrap_or(current.0);
    let node = f.node_id.unwrap_or(current.1);
    let runner = f.runner.unwrap_or(current.2);
    let token = f.monti_token.unwrap_or(current.3);
    let instructions = f.instructions.unwrap_or(current.4);
    let max_concurrent = f.max_concurrent.unwrap_or(current.5);
    let poll_seconds = f.poll_seconds.unwrap_or(current.6);
    validate(
        db,
        &name,
        &node,
        &runner,
        &token,
        &instructions,
        max_concurrent,
        poll_seconds,
    )?;
    db.execute(
        "UPDATE worker_agents SET name=?2,node_id=?3,runner=?4,monti_token=?5,instructions=?6,max_concurrent=?7,poll_seconds=?8,next_poll=0,updated=?9 WHERE id=?1",
        params![id, name, node, runner, token, instructions, max_concurrent, poll_seconds, at],
    )
    .map_err(sql)?;
    Ok(json!({"id":id}))
}

/// Counts finished runs toward each agent's failure streak and cooldowns. A success resets the
/// streak; a failed or interrupted run extends it and pauses the agent at the limit. Every run
/// that did not succeed (canceled ones too) puts its ticket in that agent's cooldown, because
/// Monti makes a released ticket ready again.
///
/// Jobs record no finish time, so runs that ended since the last pass are applied failures
/// first, then successes: a success in the same window resets the streak. This errs toward
/// not tripping the breaker on concurrent runs that merely finished in one pass.
fn account(db: &Connection, at: i64) -> Result<()> {
    let finished: Vec<(String, String, String, String)> = {
        let mut stmt = db
            .prepare("SELECT l.job_id,l.ticket_id,l.agent_id,j.state FROM monti_links l JOIN jobs j ON j.id=l.job_id WHERE l.agent_id IS NOT NULL AND l.agent_counted=0 AND j.state IN ('succeeded','failed','canceled','interrupted') ORDER BY l.agent_id,j.state='succeeded',j.created,j.rowid")
            .map_err(sql)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(sql)?;
        rows.collect::<std::result::Result<_, _>>().map_err(sql)?
    };
    for (job, ticket, agent, state) in finished {
        let tx = db.unchecked_transaction().map_err(sql)?;
        if state == "succeeded" {
            tx.execute("UPDATE worker_agents SET failures=0 WHERE id=?1", [&agent])
                .map_err(sql)?;
        } else {
            tx.execute(
                "INSERT INTO worker_agent_cooldowns(agent_id,ticket_id,until) VALUES(?1,?2,?3) ON CONFLICT(agent_id,ticket_id) DO UPDATE SET until=excluded.until",
                params![agent, ticket, at + COOLDOWN_SECONDS],
            )
            .map_err(sql)?;
            if state != "canceled" {
                tx.execute(
                    "UPDATE worker_agents SET failures=failures+1 WHERE id=?1",
                    [&agent],
                )
                .map_err(sql)?;
                let reason = format!(
                    "Paused after {FAILURE_LIMIT} runs in a row did not succeed; the last was job {job} ({state})"
                );
                tx.execute(
                    "UPDATE worker_agents SET pause_reason=?2 WHERE id=?1 AND paused=0 AND failures>=?3",
                    params![agent, reason, FAILURE_LIMIT],
                )
                .map_err(sql)?;
            }
        }
        tx.execute(
            "UPDATE monti_links SET agent_counted=1 WHERE job_id=?1",
            [&job],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)?;
    }
    // Pause only once the whole window is counted, so a success in it can still reset the streak.
    db.execute(
        "UPDATE worker_agents SET paused=1 WHERE paused=0 AND failures>=?1",
        [FAILURE_LIMIT],
    )
    .map_err(sql)?;
    db.execute(
        "UPDATE worker_agents SET pause_reason=NULL WHERE paused=0 AND failures<?1",
        [FAILURE_LIMIT],
    )
    .map_err(sql)?;
    Ok(())
}

/// An agent that is due to ask Monti for work, with what is needed to choose a ticket.
struct Due {
    id: String,
    token: String,
    node: String,
    runner: String,
    instructions: String,
    poll_seconds: i64,
    /// Xenia projects with a usable checkout on the agent's machine, by name.
    projects: HashMap<String, String>,
    cooling: HashSet<String>,
}

/// Agents due this pass. Agents that cannot take work now are given a note instead.
fn due(db: &Connection, at: i64) -> Result<Vec<Due>> {
    type Row = (
        String,
        String,
        String,
        String,
        String,
        i64,
        i64,
        Option<i64>,
        Option<String>,
        Option<String>,
        i64,
    );
    let rows: Vec<Row> = {
        let mut stmt = db
            .prepare(&format!("SELECT a.id,a.monti_token,a.node_id,a.runner,a.instructions,a.max_concurrent,a.poll_seconds,n.last_seen,n.runners,n.eligible,(SELECT COUNT(*) FROM monti_links l JOIN jobs j ON j.id=l.job_id WHERE l.agent_id=a.id AND j.state IN {LIVE}) FROM worker_agents a LEFT JOIN nodes n ON n.id=a.node_id WHERE a.paused=0 AND a.next_poll<=?1 ORDER BY a.next_poll,a.id"))
            .map_err(sql)?;
        let rows = stmt
            .query_map([at], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                ))
            })
            .map_err(sql)?;
        rows.collect::<std::result::Result<_, _>>().map_err(sql)?
    };
    let all_projects: Vec<(String, String)> = {
        let mut stmt = db.prepare("SELECT id,name FROM projects").map_err(sql)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(sql)?;
        rows.collect::<std::result::Result<_, _>>().map_err(sql)?
    };
    let mut ready = Vec::new();
    for (id, token, node, runner, instructions, max, poll, seen, runners, eligible, live) in rows {
        let runners: Vec<String> = runners
            .and_then(|r| serde_json::from_str(&r).ok())
            .unwrap_or_default();
        let note = if !seen.is_some_and(|seen| at - seen < ONLINE_SECONDS) {
            Some("Waiting for its machine to come online".to_owned())
        } else if !runners.iter().any(|r| r == &runner) {
            Some(format!("Its machine does not report the {runner} runner"))
        } else if live >= max {
            // Full: check again next pass without asking Monti.
            continue;
        } else {
            None
        };
        if let Some(note) = note {
            db.execute(
                "UPDATE worker_agents SET last_note=?2,next_poll=?3 WHERE id=?1",
                params![id, note, at + poll],
            )
            .map_err(sql)?;
            continue;
        }
        let eligible: Vec<String> = eligible
            .and_then(|e| serde_json::from_str(&e).ok())
            .unwrap_or_default();
        let projects = all_projects
            .iter()
            .filter(|(pid, _)| {
                eligible.contains(pid) && crate::provisioning::runner_ready(db, &node, pid, &runner)
            })
            .map(|(pid, name)| (name.clone(), pid.clone()))
            .collect();
        let cooling = {
            let mut stmt = db
                .prepare(
                    "SELECT ticket_id FROM worker_agent_cooldowns WHERE agent_id=?1 AND until>?2",
                )
                .map_err(sql)?;
            let rows = stmt.query_map(params![id, at], |r| r.get(0)).map_err(sql)?;
            rows.collect::<std::result::Result<_, _>>().map_err(sql)?
        };
        ready.push(Due {
            id,
            token,
            node,
            runner,
            instructions,
            poll_seconds: poll,
            projects,
            cooling,
        });
    }
    Ok(ready)
}

fn prompt(instructions: &str, ticket: &Value) -> String {
    let id = ticket["id"].as_str().unwrap_or("");
    let title = ticket["title"].as_str().unwrap_or("");
    let spec = ticket["spec"].as_str().unwrap_or("").trim();
    let mut head = String::new();
    if !instructions.trim().is_empty() {
        head.push_str(instructions.trim());
        head.push_str("\n\n");
    }
    head.push_str(&format!("Monti ticket {id}: {title}\n\n"));
    let tail = format!("\n\n{CLOSING}");
    let room = PROMPT_LIMIT.saturating_sub(head.len() + tail.len() + 32);
    let mut spec_part: String = spec.to_owned();
    if spec_part.len() > room {
        let mut cut = room;
        while !spec_part.is_char_boundary(cut) {
            cut -= 1;
        }
        spec_part.truncate(cut);
        spec_part.push_str("\n[Plan truncated]");
    }
    format!("{head}{spec_part}{tail}")
}

/// What one agent's look at Monti came to.
enum Outcome {
    Started(String),
    Nothing(String),
    Pause(String),
}

/// Asks Monti for this agent's ready work and starts a job for the first ticket it can run.
fn work(db: &crate::Db, monti: &dyn Monti, agent: &Due, at: i64) -> Result<Outcome> {
    let items = match monti.call("GET", "/api/v1/ready-work", json!({})) {
        Ok(items) => items,
        Err(Refusal { status, message }) if status == 401 || status == 403 => {
            return Ok(Outcome::Pause(format!(
                "Monti refused this agent's token: {message}"
            )))
        }
        Err(refusal) => {
            return Ok(Outcome::Nothing(format!(
                "Could not ask Monti for work: {}",
                refusal.message
            )))
        }
    };
    let items = items.as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        return Ok(Outcome::Nothing("No ready work".into()));
    }
    let (mut no_project, mut cooling) = (0, 0);
    for item in &items {
        let ticket = &item["ticket"];
        let Some(ticket_id) = ticket["id"].as_str() else {
            continue;
        };
        if agent.cooling.contains(ticket_id) {
            cooling += 1;
            continue;
        }
        let Some(project) = item["project_name"]
            .as_str()
            .and_then(|name| agent.projects.get(name))
        else {
            no_project += 1;
            continue;
        };
        let mut v = json!({
            "project_id": project,
            "prompt": prompt(&agent.instructions, ticket),
            "runner": agent.runner,
            "node_id": agent.node,
            "monti_ticket_id": ticket_id,
        });
        let pending = match monti_link::claim(Some(monti), &Method::POST, "/api/jobs", &mut v) {
            Ok(pending) => pending,
            // A token that can read ready work but not write (or was revoked meanwhile).
            Err(Refusal { status, message }) if status == 401 || status == 403 => {
                return Ok(Outcome::Pause(format!(
                    "Monti refused this agent's token: {message}"
                )))
            }
            // Another worker may have claimed it first; try again next poll.
            Err(refusal) => return Ok(Outcome::Nothing(refusal.message)),
        };
        let created = crate::api_locked(db, &Method::POST, "/api/jobs", v);
        monti_link::settle(db, Some(monti), Some(&agent.id), pending, &created, at)?;
        return Ok(match created {
            Ok(job) => Outcome::Started(format!(
                "Started job {} for \"{}\"",
                job["id"].as_str().unwrap_or(""),
                ticket["title"].as_str().unwrap_or(ticket_id)
            )),
            Err(error) => Outcome::Nothing(format!("Could not create the job: {error}")),
        });
    }
    let mut skipped = Vec::new();
    if no_project > 0 {
        skipped.push(format!(
            "{no_project} with no Xenia project of the same name checked out on this machine"
        ));
    }
    if cooling > 0 {
        skipped.push(format!("{cooling} that failed here in the last day"));
    }
    Ok(Outcome::Nothing(format!(
        "Skipped {} ready tickets: {}",
        items.len(),
        skipped.join("; ")
    )))
}

/// One dispatcher pass. `connect` gives the Monti to call with an agent's token.
pub fn pass<'m>(
    db: &crate::Db,
    connect: &dyn Fn(&str) -> Box<dyn Monti + 'm>,
    at: i64,
) -> Result<()> {
    let agents = {
        let db = db.lock().map_err(|e| e.to_string())?;
        account(&db, at)?;
        due(&db, at)?
    };
    for agent in agents {
        let monti = connect(&agent.token);
        let outcome = {
            // Why: the controller lock is not held while Monti answers, so fence deletion instead.
            let _fence = Dispatching::start(&agent.id)?;
            let current: bool = db
                .lock()
                .map_err(|e| e.to_string())?
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM worker_agents WHERE id=?1 AND paused=0)",
                    [&agent.id],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            if !current {
                // Deleted or paused since `due`: leave it alone.
                continue;
            }
            work(db, monti.as_ref(), &agent, at)?
        };
        let db = db.lock().map_err(|e| e.to_string())?;
        match outcome {
            // Ask again next pass so the agent fills up to its limit.
            Outcome::Started(note) => db.execute(
                "UPDATE worker_agents SET last_poll=?2,last_note=?3,next_poll=?2 WHERE id=?1",
                params![agent.id, at, note],
            ),
            Outcome::Nothing(note) => db.execute(
                "UPDATE worker_agents SET last_poll=?2,last_note=?3,next_poll=?4 WHERE id=?1",
                params![agent.id, at, note, at + agent.poll_seconds],
            ),
            Outcome::Pause(reason) => db.execute(
                "UPDATE worker_agents SET last_poll=?2,last_note=?3,paused=1,pause_reason=?3 WHERE id=?1",
                params![agent.id, at, reason],
            ),
        }
        .map_err(sql)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    const TICKET: &str = "0193a5e2-7c4b-7000-8000-000000000001";
    const OTHER: &str = "0193a5e2-7c4b-7000-8000-000000000002";

    /// Monti that answers ready-work with `ready` and records every call with its token.
    #[derive(Default)]
    struct FakeMonti {
        ready: RefCell<Value>,
        refuse: RefCell<Vec<(String, Refusal)>>,
        calls: RefCell<Vec<(String, String)>>,
    }

    struct As<'a>(&'a FakeMonti, String);

    impl Monti for As<'_> {
        fn call(
            &self,
            method: &str,
            path: &str,
            _body: Value,
        ) -> std::result::Result<Value, Refusal> {
            self.0
                .calls
                .borrow_mut()
                .push((self.1.clone(), format!("{method} {path}")));
            let mut refuse = self.0.refuse.borrow_mut();
            if let Some(i) = refuse
                .iter()
                .position(|(part, _)| path.contains(part.as_str()))
            {
                return Err(refuse.remove(i).1);
            }
            if path == "/api/v1/ready-work" {
                return Ok(self.0.ready.borrow().clone());
            }
            Ok(json!({}))
        }
    }

    impl FakeMonti {
        fn offer(&self, items: Value) {
            *self.ready.borrow_mut() = items;
        }
        fn refuse(&self, part: &str, status: u16) {
            self.refuse.borrow_mut().push((
                part.into(),
                Refusal {
                    status,
                    message: format!("refused {status}"),
                },
            ));
        }
        /// A pass with the agent's machine online.
        fn pass(&self, db: &crate::Db, at: i64) {
            db.lock()
                .unwrap()
                .execute("UPDATE nodes SET last_seen=?1", [at])
                .unwrap();
            pass(db, &|token| Box::new(As(self, token.to_owned())), at).unwrap();
        }
    }

    fn item(ticket: &str, project: &str) -> Value {
        json!({"ticket":{"id":ticket,"title":"Fix the thing","spec":"## Plan\nDo it."},"project_name":project,"groups":[]})
    }

    fn db() -> crate::Db {
        let db = crate::setup(":memory:").unwrap();
        db.execute_batch("INSERT INTO projects VALUES('p','xenia','git@example:xenia'); INSERT INTO projects VALUES('q','elsewhere','git@example:q');").unwrap();
        db.execute(
            "INSERT INTO nodes(id,name,capacity,last_seen,runners,eligible) VALUES('mini','Mac mini',2,?1,'[\"claude\"]','[\"p\"]')",
            [1_000],
        )
        .unwrap();
        Arc::new(Mutex::new(db))
    }

    fn call(db: &crate::Db, path: &str, v: Value, at: i64) -> Result<Value> {
        let db = db.lock().unwrap();
        let method = if v.is_null() {
            Method::GET
        } else {
            Method::POST
        };
        handle(&db, &method, path, &v, at).map(|r| r.unwrap())
    }

    fn agent(db: &crate::Db) -> String {
        call(
            db,
            "/api/worker-agents",
            json!({"name":"Mini Claude","node_id":"mini","runner":"claude","monti_token":"tok-mini","instructions":"Keep changes small."}),
            1_000,
        )
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .into()
    }

    fn row(db: &crate::Db, id: &str) -> Value {
        call(db, "/api/worker-agents", Value::Null, 1_000).unwrap()["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .unwrap()
            .clone()
    }

    fn jobs(db: &crate::Db) -> Vec<(String, String, String, String)> {
        let db = db.lock().unwrap();
        let mut stmt = db
            .prepare("SELECT j.id,j.prompt,j.node_id,l.agent_id FROM jobs j JOIN monti_links l ON l.job_id=j.id ORDER BY j.created,j.rowid")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        rows.collect::<std::result::Result<_, _>>().unwrap()
    }

    fn finish(db: &crate::Db, job: &str, state: &str) {
        db.lock()
            .unwrap()
            .execute("UPDATE jobs SET state=?2 WHERE id=?1", params![job, state])
            .unwrap();
    }

    #[test]
    fn should_validate_settings_and_hide_the_token() {
        let db = db();
        let bad = |v: Value| call(&db, "/api/worker-agents", v, 1_000).unwrap_err();
        assert!(
            bad(json!({"name":"x","node_id":"mini","runner":"codex","monti_token":"t"}))
                .contains("does not report the codex runner")
        );
        assert!(
            bad(json!({"name":"x","node_id":"nope","runner":"claude","monti_token":"t"}))
                .contains("Machine not found")
        );
        assert!(bad(json!({"name":"x","node_id":"mini","runner":"claude"})).contains("monti_token"));
        assert!(bad(json!({"name":"x","node_id":"mini","runner":"claude","monti_token":"t","max_concurrent":3})).contains("capacity (2)"));
        assert!(bad(json!({"name":"x","node_id":"mini","runner":"claude","monti_token":"t","poll_seconds":5})).contains("poll_seconds"));
        assert!(
            bad(json!({"name":"","node_id":"mini","runner":"claude","monti_token":"t"}))
                .contains("Name the agent")
        );

        let id = agent(&db);
        let listed = row(&db, &id);
        assert_eq!(listed["token_hint"], "mini");
        assert!(listed.get("monti_token").is_none());
        assert_eq!(listed["status"], "idle");
        assert_eq!(listed["poll_seconds"], 60);

        call(
            &db,
            &format!("/api/worker-agents/{id}"),
            json!({"max_concurrent":2,"monti_token":"new-token"}),
            1_001,
        )
        .unwrap();
        let listed = row(&db, &id);
        assert_eq!(listed["max_concurrent"], 2);
        assert_eq!(listed["token_hint"], "oken");
        assert!(call(&db, "/api/worker-agents/missing", json!({}), 1_001)
            .unwrap_err()
            .contains("not found"));
    }

    #[test]
    fn should_claim_the_first_runnable_ticket_with_the_agents_own_token() {
        let db = db();
        let id = agent(&db);
        let monti = FakeMonti::default();
        monti.offer(json!([item(OTHER, "not in xenia"), item(TICKET, "xenia")]));
        monti.pass(&db, 1_000);

        let started = jobs(&db);
        assert_eq!(started.len(), 1);
        let (job, prompt, node, agent_id) = &started[0];
        assert_eq!(node, "mini");
        assert_eq!(agent_id, &id);
        assert!(prompt.starts_with("Keep changes small.\n\nMonti ticket "));
        assert!(prompt.contains("## Plan\nDo it."));
        assert!(prompt.ends_with(CLOSING));
        let calls = monti.calls.borrow().clone();
        assert!(calls.iter().all(|(token, _)| token == "tok-mini"));
        assert_eq!(
            calls.iter().map(|(_, c)| c.as_str()).collect::<Vec<_>>(),
            vec![
                "GET /api/v1/ready-work".to_owned(),
                format!("POST /api/v1/tickets/{TICKET}/claim"),
                format!("PUT /api/v1/tickets/{TICKET}/run"),
            ]
        );
        let listed = row(&db, &id);
        assert_eq!(listed["status"], "working");
        assert_eq!(listed["live_jobs"][0]["job_id"], json!(job));

        // Its one slot is taken, so the next pass does not ask Monti.
        monti.pass(&db, 1_001);
        assert_eq!(monti.calls.borrow().len(), 3);
    }

    #[test]
    fn should_report_why_nothing_was_started() {
        let db = db();
        let id = agent(&db);
        let monti = FakeMonti::default();
        monti.offer(json!([]));
        monti.pass(&db, 1_000);
        assert_eq!(row(&db, &id)["last_note"], "No ready work");

        // Not due again until its poll interval has passed.
        monti.offer(json!([item(TICKET, "elsewhere")]));
        monti.pass(&db, 1_030);
        assert_eq!(monti.calls.borrow().len(), 1);
        monti.pass(&db, 1_060);
        assert!(row(&db, &id)["last_note"]
            .as_str()
            .unwrap()
            .contains("1 with no Xenia project of the same name checked out"));
        assert!(jobs(&db).is_empty());

        monti.offer(json!([item(TICKET, "xenia")]));
        monti.refuse("/claim", 409);
        monti.pass(&db, 1_120);
        assert!(row(&db, &id)["last_note"]
            .as_str()
            .unwrap()
            .contains("Monti refused the claim"));
        assert!(jobs(&db).is_empty());
    }

    #[test]
    fn should_wait_for_an_offline_machine_without_asking_monti() {
        let db = db();
        let id = agent(&db);
        let monti = FakeMonti::default();
        pass(
            &db,
            &|token| Box::new(As(&monti, token.to_owned())),
            1_000 + ONLINE_SECONDS,
        )
        .unwrap();
        assert!(monti.calls.borrow().is_empty());
        let listed = row(&db, &id);
        assert_eq!(
            listed["last_note"],
            "Waiting for its machine to come online"
        );
    }

    #[test]
    fn should_pause_when_monti_refuses_the_token() {
        let db = db();
        let id = agent(&db);
        let monti = FakeMonti::default();
        monti.refuse("/ready-work", 401);
        monti.pass(&db, 1_000);
        let listed = row(&db, &id);
        assert_eq!(listed["status"], "paused");
        assert!(listed["pause_reason"]
            .as_str()
            .unwrap()
            .contains("refused this agent's token"));

        monti.pass(&db, 2_000);
        assert_eq!(monti.calls.borrow().len(), 1);
        call(
            &db,
            &format!("/api/worker-agents/{id}/resume"),
            json!({}),
            2_000,
        )
        .unwrap();
        assert_eq!(row(&db, &id)["paused"], false);
    }

    #[test]
    fn should_cool_down_a_failed_ticket_and_pause_after_repeated_failures() {
        let db = db();
        let id = agent(&db);
        let monti = FakeMonti::default();
        let tickets = [
            "0193a5e2-7c4b-7000-8000-00000000000a",
            "0193a5e2-7c4b-7000-8000-00000000000b",
            "0193a5e2-7c4b-7000-8000-00000000000c",
        ];
        let mut at = 1_000;
        for (i, ticket) in tickets.iter().enumerate() {
            // Keep the machine online.
            db.lock()
                .unwrap()
                .execute("UPDATE nodes SET last_seen=?1", [at])
                .unwrap();
            // The failed tickets are offered again (Monti made them ready); the agent skips them.
            let mut offered: Vec<Value> = tickets[..i].iter().map(|t| item(t, "xenia")).collect();
            offered.push(item(ticket, "xenia"));
            monti.offer(Value::Array(offered));
            monti.pass(&db, at);
            let started = jobs(&db);
            assert_eq!(started.len(), i + 1, "a job for {ticket}");
            finish(&db, &started[i].0, "failed");
            at += 100;
        }
        db.lock()
            .unwrap()
            .execute("UPDATE nodes SET last_seen=?1", [at])
            .unwrap();
        monti.pass(&db, at);
        let listed = row(&db, &id);
        assert_eq!(listed["status"], "paused");
        assert_eq!(listed["failures"], 3);
        assert!(listed["pause_reason"]
            .as_str()
            .unwrap()
            .contains("3 runs in a row"));
    }

    #[test]
    fn should_reset_the_streak_on_success_and_not_count_cancellations() {
        let db = db();
        let id = agent(&db);
        let monti = FakeMonti::default();
        monti.offer(json!([item(TICKET, "xenia")]));
        monti.pass(&db, 1_000);
        finish(&db, &jobs(&db)[0].0, "failed");
        monti.offer(json!([item(OTHER, "xenia")]));
        db.lock()
            .unwrap()
            .execute("UPDATE nodes SET last_seen=1100", [])
            .unwrap();
        monti.pass(&db, 1_100);
        assert_eq!(row(&db, &id)["failures"], 1);
        finish(&db, &jobs(&db)[1].0, "canceled");
        monti.offer(json!([]));
        monti.pass(&db, 1_200);
        assert_eq!(row(&db, &id)["failures"], 1);
        let cooling: i64 = db
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM worker_agent_cooldowns WHERE agent_id=?1",
                [&id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cooling, 2);
        // Nothing else to count; a success later resets the streak.
        let first = jobs(&db)[0].0.clone();
        db.lock()
            .unwrap()
            .execute(
                "UPDATE monti_links SET agent_counted=0 WHERE job_id=?1",
                [&first],
            )
            .unwrap();
        finish(&db, &first, "succeeded");
        monti.pass(&db, 1_300);
        assert_eq!(row(&db, &id)["failures"], 0);
    }

    #[test]
    fn should_pause_when_monti_refuses_the_claim_for_the_token() {
        let db = db();
        let id = agent(&db);
        let monti = FakeMonti::default();
        monti.offer(json!([item(TICKET, "xenia")]));
        monti.refuse("/claim", 403);
        monti.pass(&db, 1_000);
        let listed = row(&db, &id);
        assert_eq!(listed["status"], "paused");
        assert!(listed["pause_reason"]
            .as_str()
            .unwrap()
            .contains("refused this agent's token"));
        assert!(jobs(&db).is_empty());
    }

    #[test]
    fn should_refuse_to_delete_an_agent_while_it_is_dispatching() {
        let db = db();
        let id = agent(&db);
        let fence = Dispatching::start(&id).unwrap();
        let delete = format!("/api/worker-agents/{id}/delete");
        assert!(call(&db, &delete, json!({}), 1_001)
            .unwrap_err()
            .contains("starting a run"));
        drop(fence);
        call(&db, &delete, json!({}), 1_002).unwrap();
    }

    #[test]
    fn should_refuse_to_delete_an_agent_that_holds_a_claim() {
        let db = db();
        let id = agent(&db);
        let monti = FakeMonti::default();
        monti.offer(json!([item(TICKET, "xenia")]));
        monti.pass(&db, 1_000);
        let delete = format!("/api/worker-agents/{id}/delete");
        assert!(call(&db, &delete, json!({}), 1_001)
            .unwrap_err()
            .contains("still holds a Monti claim"));
        db.lock()
            .unwrap()
            .execute("UPDATE monti_links SET state='reported'", [])
            .unwrap();
        db.lock()
            .unwrap()
            .execute("INSERT INTO agent_prs(job_id,branch,state,updated) SELECT job_id,'xenia/x','approved',0 FROM monti_links", [])
            .unwrap();
        assert!(call(&db, &delete, json!({}), 1_002)
            .unwrap_err()
            .contains("has not merged yet"));
        db.lock()
            .unwrap()
            .execute("UPDATE agent_prs SET state='merged'", [])
            .unwrap();
        call(&db, &delete, json!({}), 1_002).unwrap();
        assert!(
            call(&db, "/api/worker-agents", Value::Null, 1_002).unwrap()["agents"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn should_heartbeat_and_report_each_run_as_the_worker_that_claimed_it() {
        let db = db();
        agent(&db);
        let monti = FakeMonti::default();
        monti.offer(json!([item(TICKET, "xenia")]));
        monti.pass(&db, 1_000);
        monti.calls.borrow_mut().clear();
        let connect = |token: Option<&str>| -> Option<Box<dyn Monti + '_>> {
            Some(Box::new(As(&monti, token.unwrap_or("global").to_owned())))
        };
        monti_link::tick(&db, &connect, 1_010).unwrap();
        assert_eq!(
            monti.calls.borrow().clone(),
            vec![("tok-mini".to_owned(), "POST /api/v1/heartbeat".to_owned())]
        );
        finish(&db, &jobs(&db)[0].0, "failed");
        monti_link::tick(&db, &connect, 1_020).unwrap();
        assert_eq!(
            monti.calls.borrow().last().unwrap(),
            &(
                "tok-mini".to_owned(),
                format!("POST /api/v1/tickets/{TICKET}/release")
            )
        );
    }

    #[test]
    fn should_pause_when_monti_refuses_the_token_for_a_heartbeat() {
        let db = db();
        let id = agent(&db);
        let monti = FakeMonti::default();
        monti.offer(json!([item(TICKET, "xenia")]));
        monti.pass(&db, 1_000);
        monti.refuse("/heartbeat", 401);
        let connect = |token: Option<&str>| -> Option<Box<dyn Monti + '_>> {
            Some(Box::new(As(&monti, token.unwrap_or("global").to_owned())))
        };
        monti_link::tick(&db, &connect, 1_010).unwrap();
        let listed = row(&db, &id);
        assert_eq!(listed["status"], "paused");
        assert!(listed["pause_reason"]
            .as_str()
            .unwrap()
            .contains("refused this agent's token"));
    }

    #[test]
    fn should_let_a_success_finishing_alongside_a_failure_reset_the_streak() {
        let db = db();
        let id = agent(&db);
        call(
            &db,
            &format!("/api/worker-agents/{id}"),
            json!({"max_concurrent":2}),
            1_000,
        )
        .unwrap();
        let monti = FakeMonti::default();
        monti.offer(json!([item(TICKET, "xenia"), item(OTHER, "xenia")]));
        monti.pass(&db, 1_000);
        monti.pass(&db, 1_001);
        let started = jobs(&db);
        assert_eq!(started.len(), 2);
        db.lock()
            .unwrap()
            .execute("UPDATE worker_agents SET failures=2 WHERE id=?1", [&id])
            .unwrap();
        // The earlier job succeeds and the later one fails in the same window.
        finish(&db, &started[0].0, "succeeded");
        finish(&db, &started[1].0, "failed");
        monti.offer(json!([]));
        monti.pass(&db, 1_100);
        let listed = row(&db, &id);
        assert_eq!(listed["failures"], 0);
        assert_eq!(listed["paused"], false);
    }

    #[test]
    fn should_truncate_a_long_plan_to_fit_the_prompt_limit() {
        let ticket = json!({"id":TICKET,"title":"Big","spec":"é".repeat(PROMPT_LIMIT)});
        let text = prompt("", &ticket);
        assert!(text.len() <= PROMPT_LIMIT);
        assert!(text.contains("[Plan truncated]"));
        assert!(text.starts_with("Monti ticket "));
    }
}
