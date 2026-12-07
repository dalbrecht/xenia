//! Phone notifications through Monti: when an agent waits for an approval, a run fails, a worker
//! loses track of a run, or a machine goes offline, Xenia asks Monti (`POST /api/v1/notifications`)
//! to tell the person's subscribed devices. Each event is sent once, remembered by a key.
//!
//! Network calls never run while the controller database is locked. A Monti outage leaves the
//! events unsent, so they go out on a later pass.
use crate::monti_link::Monti;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

type Result<T> = std::result::Result<T, String>;

/// A machine counts as offline this long after its last heartbeat. Longer than the 15-second
/// lease, so a worker restart or a short network blip does not wake anyone.
pub const OFFLINE_AFTER_SECONDS: i64 = 120;
/// Failures older than this are history, not news.
const RECENT_SECONDS: i64 = 24 * 3600;
/// Sent keys are kept this long, well past `RECENT_SECONDS`.
const KEEP_SECONDS: i64 = 7 * 24 * 3600;
const SEEDED: &str = "_seeded";

/// One notification for Monti to send.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// Stable id of the event, so it is sent once.
    pub key: String,
    pub title: String,
    pub body: String,
    /// Where tapping it goes in Monti's phone app.
    pub url: String,
    /// Notifications with one tag replace each other on the device.
    pub tag: String,
}

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS notices(key TEXT PRIMARY KEY, sent INTEGER NOT NULL);",
    )
    .map_err(|e| e.to_string())
}

fn clip(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() <= max {
        return line.to_owned();
    }
    let mut clipped: String = line.chars().take(max - 1).collect();
    clipped.push('…');
    clipped
}

fn run_notice(key: String, title: &str, job: &str, project: &str, prompt: &str) -> Notice {
    Notice {
        key,
        title: title.to_owned(),
        body: format!("{project}: {}", clip(prompt, 120)),
        url: format!("/m/runs/{job}"),
        tag: format!("run-{job}"),
    }
}

/// Every event that would be news now, sent or not.
pub fn current(db: &Connection, now: i64) -> Result<Vec<Notice>> {
    let mut notices = Vec::new();
    let mut approvals = db
        .prepare(
            "SELECT a.id,j.id,p.name,j.prompt,a.kind FROM approval_requests a JOIN jobs j ON j.id=a.job_id JOIN projects p ON p.id=j.project_id
             WHERE a.decision IS NULL AND a.withdrawn=0 AND j.state='running' ORDER BY a.created",
        )
        .map_err(|e| e.to_string())?;
    let rows = approvals
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (id, job, project, prompt, kind) = row.map_err(|e| e.to_string())?;
        let title = if kind.contains("question") {
            "An agent has a question"
        } else {
            "Approval needed"
        };
        notices.push(run_notice(
            format!("approval-{id}"),
            title,
            &job,
            &project,
            &prompt,
        ));
    }

    let mut runs = db
        .prepare(
            "SELECT j.id,j.state,p.name,j.prompt FROM jobs j JOIN projects p ON p.id=j.project_id
             WHERE j.state IN ('failed','unknown') AND j.created>=?1 ORDER BY j.created",
        )
        .map_err(|e| e.to_string())?;
    let rows = runs
        .query_map([now - RECENT_SECONDS], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (job, state, project, prompt) = row.map_err(|e| e.to_string())?;
        let title = if state == "failed" {
            "Run failed"
        } else {
            "Run needs a look: its worker lost track of it"
        };
        notices.push(run_notice(
            format!("{state}-{job}"),
            title,
            &job,
            &project,
            &prompt,
        ));
    }

    let mut nodes = db
        .prepare(
            "SELECT id,name,last_seen FROM nodes WHERE last_seen>0 AND instance_id IS NOT NULL AND last_seen<=?1 ORDER BY name",
        )
        .map_err(|e| e.to_string())?;
    let rows = nodes
        .query_map([now - OFFLINE_AFTER_SECONDS], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (id, name, last_seen) = row.map_err(|e| e.to_string())?;
        notices.push(Notice {
            // Why: the last heartbeat names the outage, so the machine coming back and going
            // offline again is a new event.
            key: format!("offline-{id}-{last_seen}"),
            title: format!("{} is offline", clip(&name, 60)),
            body: "Its runs wait until it reconnects. Check that the Xenia worker is running."
                .into(),
            url: "/m/machines".into(),
            tag: format!("machine-{id}"),
        });
    }
    Ok(notices)
}

/// The events not yet sent. The first pass ever records what already exists without sending it,
/// so turning this on does not replay a day of old failures.
pub fn due(db: &Connection, now: i64) -> Result<Vec<Notice>> {
    let notices = current(db, now)?;
    let seeded: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM notices WHERE key=?1)",
            [SEEDED],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if !seeded {
        for notice in &notices {
            mark(db, &notice.key, now)?;
        }
        mark(db, SEEDED, now)?;
        return Ok(Vec::new());
    }
    let mut unsent = Vec::new();
    for notice in notices {
        let sent: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM notices WHERE key=?1)",
                [&notice.key],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !sent {
            unsent.push(notice);
        }
    }
    Ok(unsent)
}

fn mark(db: &Connection, key: &str, now: i64) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO notices(key,sent) VALUES(?1,?2)",
        params![key, now],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// One pass: finds what is due, sends it through Monti, and remembers what went out. A refused
/// notification (4xx) is remembered too, so a bad one is not retried forever.
pub fn tick(db: &crate::Db, monti: &dyn Monti, now: i64) -> Result<usize> {
    let due = {
        let db = db.lock().map_err(|e| e.to_string())?;
        db.execute(
            "DELETE FROM notices WHERE sent<?1 AND key<>?2",
            params![now - KEEP_SECONDS, SEEDED],
        )
        .map_err(|e| e.to_string())?;
        due(&db, now)?
    };
    let mut sent = Vec::new();
    let mut failure = None;
    for notice in &due {
        let body: Value = json!({
            "title": notice.title,
            "body": notice.body,
            "url": notice.url,
            "tag": notice.tag,
        });
        match monti.call("POST", "/api/v1/notifications", body) {
            Ok(_) => sent.push(notice.key.clone()),
            Err(refusal) if (400..500).contains(&refusal.status) => {
                failure = Some(format!("Monti refused a notification: {}", refusal.message));
                sent.push(notice.key.clone());
            }
            Err(refusal) => {
                failure = Some(refusal.message);
                break;
            }
        }
    }
    {
        let db = db.lock().map_err(|e| e.to_string())?;
        for key in &sent {
            mark(&db, key, now)?;
        }
    }
    match failure {
        Some(message) => Err(message),
        None => Ok(sent.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monti_link::Refusal;
    use std::sync::{Arc, Mutex};

    struct Recorder {
        sent: Mutex<Vec<Value>>,
        status: u16,
    }

    impl Monti for Recorder {
        fn call(&self, _: &str, path: &str, body: Value) -> std::result::Result<Value, Refusal> {
            assert_eq!(path, "/api/v1/notifications");
            if self.status != 200 {
                return Err(Refusal {
                    status: self.status,
                    message: format!("HTTP {}", self.status),
                });
            }
            self.sent.lock().unwrap().push(body);
            Ok(Value::Null)
        }
    }

    fn recorder(status: u16) -> Recorder {
        Recorder {
            sent: Mutex::new(Vec::new()),
            status,
        }
    }

    fn database() -> crate::Db {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE projects(id TEXT PRIMARY KEY, name TEXT NOT NULL);
             CREATE TABLE jobs(id TEXT PRIMARY KEY, project_id TEXT NOT NULL, prompt TEXT NOT NULL, state TEXT NOT NULL, created INTEGER NOT NULL);
             CREATE TABLE approval_requests(id TEXT PRIMARY KEY, job_id TEXT NOT NULL, kind TEXT NOT NULL, decision TEXT, withdrawn INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL);
             CREATE TABLE nodes(id TEXT PRIMARY KEY, name TEXT NOT NULL, last_seen INTEGER NOT NULL, instance_id TEXT);
             INSERT INTO projects VALUES('p','monti');",
        )
        .unwrap();
        setup(&db).unwrap();
        Arc::new(Mutex::new(db))
    }

    fn exec(db: &crate::Db, sql: &str) {
        db.lock().unwrap().execute_batch(sql).unwrap();
    }

    fn titles(monti: &Recorder) -> Vec<String> {
        monti
            .sent
            .lock()
            .unwrap()
            .iter()
            .map(|b| b["title"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn existing_events_are_not_replayed_on_the_first_pass() {
        let db = database();
        exec(
            &db,
            "INSERT INTO jobs VALUES('old','p','Fix it','failed',1000);",
        );
        let monti = recorder(200);
        assert_eq!(tick(&db, &monti, 2000).unwrap(), 0);
        assert_eq!(tick(&db, &monti, 2015).unwrap(), 0);
        assert!(monti.sent.lock().unwrap().is_empty());
    }

    #[test]
    fn approvals_questions_failures_lost_runs_and_offline_machines_notify_once() {
        let db = database();
        let monti = recorder(200);
        tick(&db, &monti, 10_000).unwrap();
        exec(
            &db,
            "INSERT INTO jobs VALUES('j1','p','Add a manifest\nand more','running',10000);
             INSERT INTO approval_requests VALUES('a1','j1','command',NULL,0,10001);
             INSERT INTO approval_requests VALUES('a2','j1','user_question',NULL,0,10002);
             INSERT INTO approval_requests VALUES('a3','j1','command','approve',0,10003);
             INSERT INTO approval_requests VALUES('a4','j1','command',NULL,1,10004);
             INSERT INTO jobs VALUES('j2','p','Fix login','failed',10000);
             INSERT INTO jobs VALUES('j3','p','Lost','unknown',10000);
             INSERT INTO jobs VALUES('j4','p','Done','succeeded',10000);
             INSERT INTO nodes VALUES('n1','mini',9000,'i1');
             INSERT INTO nodes VALUES('n2','air',10010,'i2');
             INSERT INTO nodes VALUES('n3','gone',0,NULL);",
        );
        assert_eq!(tick(&db, &monti, 10_015).unwrap(), 5);
        assert_eq!(
            titles(&monti),
            [
                "Approval needed",
                "An agent has a question",
                "Run failed",
                "Run needs a look: its worker lost track of it",
                "mini is offline",
            ]
        );
        let first = monti.sent.lock().unwrap()[0].clone();
        assert_eq!(first["body"], "monti: Add a manifest");
        assert_eq!(first["url"], "/m/runs/j1");
        assert_eq!(first["tag"], "run-j1");
        assert_eq!(tick(&db, &monti, 10_030).unwrap(), 0, "each event once");

        // The machine comes back, then drops again: a new outage is news.
        exec(&db, "UPDATE nodes SET last_seen=10040 WHERE id='n1';");
        assert_eq!(tick(&db, &monti, 10_050).unwrap(), 0);
        assert_eq!(
            tick(&db, &monti, 10_200).unwrap(),
            2,
            "air and mini are both offline now"
        );
    }

    #[test]
    fn an_outage_retries_and_a_refusal_does_not() {
        let db = database();
        tick(&db, &recorder(200), 10_000).unwrap();
        exec(
            &db,
            "INSERT INTO jobs VALUES('j2','p','Fix login','failed',10000);",
        );
        assert!(tick(&db, &recorder(0), 10_015).is_err());
        let monti = recorder(200);
        assert_eq!(tick(&db, &monti, 10_030).unwrap(), 1);

        exec(
            &db,
            "INSERT INTO jobs VALUES('j5','p','Again','failed',10000);",
        );
        let error = tick(&db, &recorder(422), 10_045).unwrap_err();
        assert!(error.contains("refused"), "{error}");
        assert_eq!(tick(&db, &monti, 10_060).unwrap(), 0);
    }

    #[test]
    fn old_keys_are_pruned_and_long_text_is_clipped() {
        let db = database();
        tick(&db, &recorder(200), 0).unwrap();
        exec(&db, "INSERT INTO notices VALUES('failed-x',1);");
        tick(&db, &recorder(200), KEEP_SECONDS + 10).unwrap();
        let left: i64 = db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM notices", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 1, "only the seed marker stays");
        let long = "x".repeat(200);
        assert_eq!(clip(&long, 10).chars().count(), 10);
        assert!(clip(&long, 10).ends_with('…'));
        assert_eq!(clip("", 10), "");
    }
}
