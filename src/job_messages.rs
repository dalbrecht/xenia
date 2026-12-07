//! Messages a person sends to a running job.
//!
//! `steer` reaches the agent while it works (after its current tool call), `queue` becomes the
//! next turn once the current one ends, and `interrupt` stops the current turn and then sends.
//! The controller keeps each message until the job's worker picks it up on its control poll
//! and acknowledges what happened to it, so a lost connection never loses or repeats a message.
use hyper::Method;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashSet;

type Result<T> = std::result::Result<T, String>;

/// The longest message accepted, in bytes.
pub const MAX_BODY_BYTES: usize = 16_000;
/// How many undelivered messages one job may hold.
pub const MAX_WAITING: i64 = 20;
/// Every delivery mode, in the order a client should offer them.
pub const MODES: [&str; 3] = ["steer", "queue", "interrupt"];

const FIELDS: [&str; 8] = [
    "id",
    "job_id",
    "mode",
    "body",
    "state",
    "created",
    "delivered",
    "error",
];
const SELECT: &str = "SELECT id,job_id,mode,body,state,created,delivered,error FROM job_messages";

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS job_messages(id TEXT PRIMARY KEY, job_id TEXT NOT NULL, mode TEXT NOT NULL, body TEXT NOT NULL, state TEXT NOT NULL, created INTEGER NOT NULL, updated INTEGER NOT NULL, delivered INTEGER, error TEXT); CREATE INDEX IF NOT EXISTS job_messages_job ON job_messages(job_id,created);")
        .map_err(|e| e.to_string())
}

/// Runners whose interactive adapter can take messages mid-run: Claude Code reads a
/// stream-json user message after its current tool call, Codex app-server takes `turn/steer`.
pub const INTERACTIVE_RUNNERS: [&str; 2] = ["claude", "codex"];

/// The runners this worker runs through an interactive adapter, for its heartbeat. The
/// adapters are still opt-in (`XENIA_CLAUDE_CONTROL=1`, `XENIA_CODEX_APP_SERVER=1`); the
/// plain CLIs read no input once started, so they cannot take messages.
pub fn interactive_runners() -> Vec<&'static str> {
    [
        ("claude", "XENIA_CLAUDE_CONTROL"),
        ("codex", "XENIA_CODEX_APP_SERVER"),
    ]
    .into_iter()
    .filter(|(_, flag)| std::env::var(flag).as_deref() == Ok("1"))
    .map(|(runner, _)| runner)
    .collect()
}

/// The `interactive` list from a heartbeat, stored as JSON; older workers send none.
pub fn reported_interactive(heartbeat: &Value) -> Result<String> {
    let reported = match heartbeat.get("interactive") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .filter(|runner| INTERACTIVE_RUNNERS.contains(runner))
                    .ok_or_else(|| "interactive must list claude or codex".to_string())
            })
            .collect::<Result<Vec<_>>>()?,
        Some(_) => return Err("interactive must be a list of runners".into()),
    };
    serde_json::to_string(&reported).map_err(|e| e.to_string())
}

/// The delivery modes a job can take. A job on a machine is limited to what that machine's
/// adapter for its runner supports; a job still waiting for a machine is offered every mode
/// its runner could support, and a message it cannot take is marked undelivered at the end.
pub fn modes_for(runner: &str, node_interactive: Option<&str>) -> &'static [&'static str] {
    if !INTERACTIVE_RUNNERS.contains(&runner) {
        return &[];
    }
    match node_interactive {
        None => &MODES,
        Some(list) => {
            let list: Vec<String> = serde_json::from_str(list).unwrap_or_default();
            if list.iter().any(|r| r == runner) {
                &MODES
            } else {
                &[]
            }
        }
    }
}

fn job_runner(db: &Connection, job: &str) -> Result<(String, String, Option<String>)> {
    db.query_row(
        "SELECT j.state,j.runner,n.interactive FROM jobs j LEFT JOIN nodes n ON n.id=j.node_id WHERE j.id=?1",
        [job],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "Unknown job".into())
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{key} is required"))
}

fn checked_body(v: &Value) -> Result<String> {
    let body = text(v, "body")?.trim();
    if body.is_empty() {
        return Err("Write a message before sending it".into());
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(format!(
            "Message is longer than {MAX_BODY_BYTES} bytes; shorten it and send again"
        ));
    }
    Ok(body.to_owned())
}

fn message(db: &Connection, id: &str) -> Result<Value> {
    let rows = crate::list_params(db, &format!("{SELECT} WHERE id=?1"), &FIELDS, [id])?;
    rows.as_array()
        .and_then(|rows| rows.first().cloned())
        .ok_or_else(|| "Unknown message".into())
}

/// Person-facing endpoints. Worker endpoints are separate so the caller's auth decides which run.
pub fn handle(
    db: &Connection,
    method: &Method,
    path: &str,
    v: &Value,
    at: i64,
) -> Result<Option<Value>> {
    if method != Method::POST {
        return Ok(None);
    }
    match path {
        "/api/messages/send" => {
            let job = text(v, "id")?;
            let body = checked_body(v)?;
            let (state, runner, interactive) = job_runner(db, job)?;
            if state != "queued" && state != "running" {
                return Err("This run has ended; send a follow-up instead".into());
            }
            let supported = modes_for(&runner, interactive.as_deref());
            let mode = match v.get("mode").and_then(Value::as_str) {
                Some(mode) => mode,
                None => supported.first().copied().ok_or(
                    "This run cannot take messages while it works (its machine runs the plain CLI); send a follow-up when it ends",
                )?,
            };
            if !MODES.contains(&mode) {
                return Err("mode must be steer, queue or interrupt".into());
            }
            if !supported.contains(&mode) {
                return Err(format!(
                    "This run ({runner}) cannot take {mode} messages; turn on its interactive adapter on the machine, or send a follow-up when it ends"
                ));
            }
            let waiting: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM job_messages WHERE job_id=?1 AND state IN ('pending','sending')",
                    [job],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            if waiting >= MAX_WAITING {
                return Err(format!(
                    "{MAX_WAITING} messages are already waiting for this run; wait for them to arrive or cancel one"
                ));
            }
            let id = crate::id();
            db.execute(
                "INSERT INTO job_messages(id,job_id,mode,body,state,created,updated) VALUES(?1,?2,?3,?4,'pending',?5,?5)",
                params![id, job, mode, body, at],
            )
            .map_err(|e| e.to_string())?;
            Ok(Some(message(db, &id)?))
        }
        "/api/messages/list" => {
            let job = text(v, "id")?;
            let (_, runner, interactive) = job_runner(db, job)?;
            Ok(Some(json!({
                "modes": modes_for(&runner, interactive.as_deref()),
                "messages": crate::list_params(db, &format!("{SELECT} WHERE job_id=?1 ORDER BY created,rowid"), &FIELDS, [job])?,
            })))
        }
        "/api/messages/edit" => {
            let id = text(v, "message_id")?;
            let body = checked_body(v)?;
            let changed = db
                .execute(
                    "UPDATE job_messages SET body=?1,updated=?2 WHERE id=?3 AND state='pending'",
                    params![body, at, id],
                )
                .map_err(|e| e.to_string())?;
            if changed == 0 {
                return Err(
                    "This message is already on its way and can no longer be edited".into(),
                );
            }
            Ok(Some(message(db, id)?))
        }
        "/api/messages/cancel" => {
            let id = text(v, "message_id")?;
            let changed = db
                .execute(
                    "UPDATE job_messages SET state='canceled',updated=?1 WHERE id=?2 AND state='pending'",
                    params![at, id],
                )
                .map_err(|e| e.to_string())?;
            if changed == 0 {
                return Err(
                    "This message is already on its way and can no longer be canceled".into(),
                );
            }
            Ok(Some(message(db, id)?))
        }
        _ => Ok(None),
    }
}

/// Messages for a worker's control poll. Pending messages become `sending`, which freezes
/// their text; ones already `sending` are offered again in case the worker restarted, and the
/// worker skips any it has seen.
pub fn take_for_worker(db: &Connection, job: &str, at: i64) -> Result<Value> {
    db.execute(
        "UPDATE job_messages SET state='sending',updated=?1 WHERE job_id=?2 AND state='pending' AND EXISTS(SELECT 1 FROM jobs WHERE id=?2 AND state='running')",
        params![at, job],
    )
    .map_err(|e| e.to_string())?;
    crate::list_params(
        db,
        "SELECT id,mode,body FROM job_messages WHERE job_id=?1 AND state='sending' ORDER BY created,rowid",
        &["id", "mode", "body"],
        [job],
    )
}

/// A worker reports what happened to a message: `delivered`, or `failed` with the reason.
/// Replays are accepted so a durable outbox can retry without error.
pub fn acknowledge(db: &Connection, v: &Value, at: i64) -> Result<Value> {
    let node = text(v, "node_id")?;
    let job = text(v, "job_id")?;
    let id = text(v, "message_id")?;
    let outcome = text(v, "outcome")?;
    if outcome != "delivered" && outcome != "failed" {
        return Err("outcome must be delivered or failed".into());
    }
    let owner: Option<String> = db
        .query_row(
            "SELECT j.node_id FROM job_messages m JOIN jobs j ON j.id=m.job_id WHERE m.id=?1 AND m.job_id=?2",
            [id, job],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .flatten();
    if owner.as_deref() != Some(node) {
        return Err("No message for this job belongs to this worker".into());
    }
    let error = v.get("error").and_then(Value::as_str);
    db.execute(
        "UPDATE job_messages SET state=?1,error=?2,delivered=CASE WHEN ?1='delivered' THEN ?3 ELSE delivered END,updated=?3 WHERE id=?4 AND state IN ('pending','sending','undelivered')",
        params![outcome, error, at, id],
    )
    .map_err(|e| e.to_string())?;
    Ok(json!({"ok":true}))
}

/// When a run ends, what never reached it is marked undelivered so the person can see it.
pub fn settle(db: &Connection, job: &str, state: &str, at: i64) -> Result<()> {
    if state == "running" {
        return Ok(());
    }
    db.execute(
        "UPDATE job_messages SET state='undelivered',error='The run ended before this message reached it',updated=?1 WHERE job_id=?2 AND state IN ('pending','sending')",
        params![at, job],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// One message as a worker receives it.
#[derive(Debug, Clone, PartialEq)]
pub struct Incoming {
    pub id: String,
    pub mode: String,
    pub text: String,
}

/// The worker's memory of which messages it has already taken, so a re-offered message is
/// never delivered twice.
#[derive(Default)]
pub struct Inbox {
    seen: HashSet<String>,
}

impl Inbox {
    /// New messages from a control-poll response, oldest first.
    pub fn take(&mut self, control: &Value) -> Vec<Incoming> {
        let Some(messages) = control.get("messages").and_then(Value::as_array) else {
            return vec![];
        };
        messages
            .iter()
            .filter_map(|m| {
                let incoming = Incoming {
                    id: m.get("id")?.as_str()?.to_owned(),
                    mode: m
                        .get("mode")?
                        .as_str()
                        .filter(|mode| MODES.contains(mode))?
                        .to_owned(),
                    text: m.get("body")?.as_str()?.to_owned(),
                };
                self.seen.insert(incoming.id.clone()).then_some(incoming)
            })
            .collect()
    }
}

/// The transcript line a worker writes when it delivers a message, so every client shows it.
pub fn transcript_event(message: &Incoming) -> Value {
    json!({"type":"xenia.message","mode":message.mode,"text":message.text})
}

/// The durable acknowledgement a worker queues after delivering or failing a message.
pub fn ack_body(node: &str, job: &str, message: &str, error: Option<&str>) -> Value {
    json!({"node_id":node,"job_id":job,"message_id":message,"outcome":if error.is_some(){"failed"}else{"delivered"},"error":error})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE jobs(id TEXT PRIMARY KEY, runner TEXT NOT NULL, state TEXT NOT NULL, node_id TEXT); INSERT INTO jobs VALUES('j1','claude','running','n1'),('j2','codex','queued',NULL),('j3','other','running','n1'),('j4','claude','succeeded','n1'),('j5','codex','running','n2'); CREATE TABLE nodes(id TEXT PRIMARY KEY, interactive TEXT NOT NULL DEFAULT '[]'); INSERT INTO nodes VALUES('n1','[\"claude\"]'),('n2','[]');").unwrap();
        setup(&db).unwrap();
        db
    }

    fn post(db: &Connection, path: &str, v: Value) -> Result<Value> {
        handle(db, &Method::POST, path, &v, 100).map(Option::unwrap)
    }

    #[test]
    fn sends_steer_by_default_and_lists_modes() {
        let db = db();
        let sent = post(
            &db,
            "/api/messages/send",
            json!({"id":"j1","body":"  focus on tests  "}),
        )
        .unwrap();
        assert_eq!(sent["mode"], "steer");
        assert_eq!(sent["body"], "focus on tests");
        assert_eq!(sent["state"], "pending");
        let queued = post(
            &db,
            "/api/messages/send",
            json!({"id":"j2","body":"then docs","mode":"queue"}),
        )
        .unwrap();
        assert_eq!(queued["mode"], "queue");
        let listed = post(&db, "/api/messages/list", json!({"id":"j1"})).unwrap();
        assert_eq!(listed["modes"], json!(["steer", "queue", "interrupt"]));
        assert_eq!(listed["messages"].as_array().unwrap().len(), 1);
        assert_eq!(
            post(&db, "/api/messages/list", json!({"id":"j3"})).unwrap()["modes"],
            json!([])
        );
    }

    #[test]
    fn refuses_what_cannot_be_delivered() {
        let db = db();
        let send = |v| post(&db, "/api/messages/send", v).unwrap_err();
        assert!(send(json!({"id":"j1","body":"   "})).contains("Write a message"));
        assert!(
            send(json!({"id":"j1","body":"x".repeat(MAX_BODY_BYTES + 1)})).contains("shorten it")
        );
        assert!(send(json!({"id":"j1","body":"x","mode":"shout"}))
            .contains("steer, queue or interrupt"));
        assert!(send(json!({"id":"j3","body":"x"})).contains("cannot take messages"));
        assert!(send(json!({"id":"j3","body":"x","mode":"queue"}))
            .contains("(other) cannot take queue"));
        assert!(send(json!({"id":"j4","body":"x"})).contains("send a follow-up instead"));
        assert!(send(json!({"id":"nope","body":"x"})).contains("Unknown job"));
        assert!(post(&db, "/api/messages/list", json!({"id":"nope"}))
            .unwrap_err()
            .contains("Unknown job"));
        for _ in 0..MAX_WAITING {
            post(&db, "/api/messages/send", json!({"id":"j1","body":"x"})).unwrap();
        }
        assert!(send(json!({"id":"j1","body":"x"})).contains("already waiting"));
    }

    #[test]
    fn edits_and_cancels_only_until_the_worker_takes_a_message() {
        let db = db();
        let first = post(&db, "/api/messages/send", json!({"id":"j1","body":"one"})).unwrap();
        let id = first["id"].as_str().unwrap();
        let edited = post(
            &db,
            "/api/messages/edit",
            json!({"message_id":id,"body":"one, edited"}),
        )
        .unwrap();
        assert_eq!(edited["body"], "one, edited");
        let second = post(&db, "/api/messages/send", json!({"id":"j1","body":"two"})).unwrap();
        let canceled = post(
            &db,
            "/api/messages/cancel",
            json!({"message_id":second["id"]}),
        )
        .unwrap();
        assert_eq!(canceled["state"], "canceled");

        let offered = take_for_worker(&db, "j1", 101).unwrap();
        assert_eq!(
            offered,
            json!([{"id":id,"mode":"steer","body":"one, edited"}])
        );
        assert_eq!(take_for_worker(&db, "j1", 102).unwrap(), offered);
        assert!(post(
            &db,
            "/api/messages/edit",
            json!({"message_id":id,"body":"late"})
        )
        .unwrap_err()
        .contains("on its way"));
        assert!(post(&db, "/api/messages/cancel", json!({"message_id":id}))
            .unwrap_err()
            .contains("on its way"));
        assert!(post(
            &db,
            "/api/messages/edit",
            json!({"message_id":"nope","body":"x"})
        )
        .unwrap_err()
        .contains("on its way"));
    }

    #[test]
    fn a_queued_job_keeps_its_messages_until_it_runs() {
        let db = db();
        post(&db, "/api/messages/send", json!({"id":"j2","body":"wait"})).unwrap();
        assert_eq!(take_for_worker(&db, "j2", 101).unwrap(), json!([]));
    }

    #[test]
    fn records_delivery_from_the_owning_worker_only_and_accepts_replays() {
        let db = db();
        let sent = post(&db, "/api/messages/send", json!({"id":"j1","body":"one"})).unwrap();
        let id = sent["id"].as_str().unwrap();
        take_for_worker(&db, "j1", 101).unwrap();
        assert!(acknowledge(&db, &ack_body("n2", "j1", id, None), 102)
            .unwrap_err()
            .contains("belongs to this worker"));
        assert!(acknowledge(
            &db,
            &json!({"node_id":"n1","job_id":"j1","message_id":id,"outcome":"maybe"}),
            102
        )
        .unwrap_err()
        .contains("outcome"));
        acknowledge(&db, &ack_body("n1", "j1", id, None), 103).unwrap();
        acknowledge(&db, &ack_body("n1", "j1", id, None), 104).unwrap();
        let delivered = message(&db, id).unwrap();
        assert_eq!(
            (delivered["state"].as_str(), delivered["delivered"].as_i64()),
            (Some("delivered"), Some(103))
        );
        assert_eq!(take_for_worker(&db, "j1", 105).unwrap(), json!([]));

        let failing = post(&db, "/api/messages/send", json!({"id":"j1","body":"two"})).unwrap();
        let failing = failing["id"].as_str().unwrap();
        take_for_worker(&db, "j1", 106).unwrap();
        acknowledge(
            &db,
            &ack_body("n1", "j1", failing, Some("no active turn")),
            107,
        )
        .unwrap();
        assert_eq!(message(&db, failing).unwrap()["error"], "no active turn");
    }

    #[test]
    fn marks_waiting_messages_undelivered_when_the_run_ends() {
        let db = db();
        let sent = post(&db, "/api/messages/send", json!({"id":"j1","body":"one"})).unwrap();
        settle(&db, "j1", "running", 101).unwrap();
        assert_eq!(
            message(&db, sent["id"].as_str().unwrap()).unwrap()["state"],
            "pending"
        );
        settle(&db, "j1", "succeeded", 102).unwrap();
        let ended = message(&db, sent["id"].as_str().unwrap()).unwrap();
        assert_eq!(ended["state"], "undelivered");
        assert!(ended["error"].as_str().unwrap().contains("run ended"));
    }

    #[test]
    fn the_worker_inbox_skips_messages_it_has_seen_and_malformed_ones() {
        let mut inbox = Inbox::default();
        let control = json!({"state":"running","messages":[{"id":"m1","mode":"steer","body":"a"},{"id":"m2","mode":"shout","body":"b"},{"id":"m3"}]});
        let first = inbox.take(&control);
        assert_eq!(
            first,
            vec![Incoming {
                id: "m1".into(),
                mode: "steer".into(),
                text: "a".into()
            }]
        );
        assert!(inbox.take(&control).is_empty());
        assert!(inbox.take(&json!({"state":"running"})).is_empty());
        assert_eq!(
            transcript_event(&first[0]),
            json!({"type":"xenia.message","mode":"steer","text":"a"})
        );
        assert_eq!(ack_body("n", "j", "m", Some("e"))["outcome"], "failed");
    }

    #[test]
    fn reads_the_interactive_runners_a_heartbeat_reports() {
        assert_eq!(reported_interactive(&json!({})).unwrap(), "[]");
        assert_eq!(
            reported_interactive(&json!({"interactive":["codex","claude"]})).unwrap(),
            r#"["codex","claude"]"#
        );
        assert!(reported_interactive(&json!({"interactive":["gemini"]})).is_err());
        assert!(reported_interactive(&json!({"interactive":"claude"})).is_err());
        assert_eq!(modes_for("claude", Some("garbage")), &[] as &[&str]);
    }

    #[test]
    fn ignores_other_methods_and_paths() {
        let db = db();
        assert!(
            handle(&db, &Method::GET, "/api/messages/list", &json!({}), 1)
                .unwrap()
                .is_none()
        );
        assert!(handle(&db, &Method::POST, "/api/other", &json!({}), 1)
            .unwrap()
            .is_none());
    }
}
