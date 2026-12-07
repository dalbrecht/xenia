//! One request for every live run's state and new output.
//!
//! Mission control shows every live run at once. Asking for each run's output separately costs a
//! request per run per refresh; this feed answers for all of them with one cursor instead. Output
//! chunks share one global sequence, so `after` (the `cursor` of the previous answer) returns only
//! what is new since then, for every live job at once.
use hyper::Method;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

type Result<T> = std::result::Result<T, String>;

/// States in which a job still shows on mission control.
const LIVE: &str = "('queued','running','cancel_requested','unknown')";
/// Chunks in a fresh tail before it may stop at a line boundary.
const TAIL_CHUNKS: usize = 8;
/// More new output than this for one job sends its tail again instead (`reset: true`).
pub const MAX_NEW_BYTES: usize = 200_000;
/// The most jobs one answer covers, newest first.
pub const MAX_JOBS: i64 = 24;
/// The longest prompt summary sent.
const SUMMARY_CHARS: usize = 200;

fn sql(error: rusqlite::Error) -> String {
    error.to_string()
}

/// The job's last chunks, extended back to a line start so a JSON line is never cut in half.
fn tail(db: &Connection, job: &str) -> Result<String> {
    let mut statement = db
        .prepare("SELECT body FROM job_output_chunks WHERE job_id=?1 ORDER BY seq DESC LIMIT 64")
        .map_err(sql)?;
    let mut rows = statement.query([job]).map_err(sql)?;
    let mut chunks: Vec<String> = Vec::new();
    while let Some(row) = rows.next().map_err(sql)? {
        let body: String = row.get(0).map_err(sql)?;
        if chunks.len() >= TAIL_CHUNKS && body.ends_with('\n') {
            break;
        }
        chunks.push(body);
    }
    chunks.reverse();
    Ok(chunks.concat())
}

/// The job's output after `after`, or None when it is too much to send as new output.
fn since(db: &Connection, job: &str, after: i64) -> Result<Option<String>> {
    let mut statement = db
        .prepare("SELECT body FROM job_output_chunks WHERE job_id=?1 AND seq>?2 ORDER BY seq")
        .map_err(sql)?;
    let mut rows = statement.query(params![job, after]).map_err(sql)?;
    let mut text = String::new();
    while let Some(row) = rows.next().map_err(sql)? {
        let body: String = row.get(0).map_err(sql)?;
        text.push_str(&body);
        if text.len() > MAX_NEW_BYTES {
            return Ok(None);
        }
    }
    Ok(Some(text))
}

fn summary(prompt: &str) -> String {
    prompt
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(SUMMARY_CHARS)
        .collect()
}

/// `POST /api/live {after?}`: every live job (newest first, at most [`MAX_JOBS`]) with its output
/// since `after`, or its tail (`reset: true`) on the first call or after too much output. `cursor`
/// is the value to send as `after` next time.
pub fn handle(db: &Connection, method: &Method, path: &str, v: &Value) -> Result<Option<Value>> {
    if method != Method::POST || path != "/api/live" {
        return Ok(None);
    }
    let after = match v.get("after") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_i64()
                .filter(|after| *after >= 0)
                .ok_or("after must be a cursor from a previous answer")?,
        ),
    };
    let cursor: i64 = db
        .query_row(
            "SELECT COALESCE(MAX(seq),0) FROM job_output_chunks",
            [],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let mut statement = db
        .prepare(&format!(
            "SELECT j.id,p.name,j.prompt,j.runner,j.node_id,j.state,j.created,j.branch,EXISTS(SELECT 1 FROM approval_requests a WHERE a.job_id=j.id AND a.decision IS NULL AND a.withdrawn=0) FROM jobs j JOIN projects p ON p.id=j.project_id WHERE j.state IN {LIVE} ORDER BY j.created DESC,j.rowid DESC LIMIT ?1"
        ))
        .map_err(sql)?;
    let rows = statement
        .query_map([MAX_JOBS], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, bool>(8)?,
            ))
        })
        .map_err(sql)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sql)?;
    let mut jobs = Vec::with_capacity(rows.len());
    for (id, project, prompt, runner, node, state, created, branch, approval) in rows {
        let new = match after {
            Some(after) => since(db, &id, after)?,
            None => None,
        };
        let (text, reset) = match new {
            Some(text) => (text, false),
            None => (tail(db, &id)?, true),
        };
        jobs.push(json!({
            "id": id,
            "project": project,
            "prompt": summary(&prompt),
            "runner": runner,
            "node_id": node,
            "state": state,
            "created": created,
            "branch": branch,
            "approval_pending": approval && state == "running",
            "text": text,
            "reset": reset,
        }));
    }
    Ok(Some(json!({"cursor": cursor, "jobs": jobs})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE projects(id TEXT PRIMARY KEY, name TEXT NOT NULL);
             CREATE TABLE jobs(id TEXT PRIMARY KEY, project_id TEXT NOT NULL, prompt TEXT NOT NULL, runner TEXT NOT NULL, node_id TEXT, state TEXT NOT NULL, created INTEGER NOT NULL, branch TEXT);
             CREATE TABLE job_output_chunks(seq INTEGER PRIMARY KEY AUTOINCREMENT, job_id TEXT NOT NULL, body TEXT NOT NULL);
             CREATE TABLE approval_requests(id TEXT PRIMARY KEY, job_id TEXT NOT NULL, decision TEXT, withdrawn INTEGER NOT NULL DEFAULT 0);
             INSERT INTO projects VALUES('p','monti');
             INSERT INTO jobs VALUES('run','p','Build the dock\nwith details','claude','n1','running',5,'xenia/run');
             INSERT INTO jobs VALUES('wait','p','Queued one','codex',NULL,'queued',6,NULL);
             INSERT INTO jobs VALUES('done','p','Finished','claude','n1','succeeded',7,'xenia/done');",
        )
        .unwrap();
        db
    }

    fn chunk(db: &Connection, job: &str, body: &str) {
        db.execute(
            "INSERT INTO job_output_chunks(job_id,body) VALUES(?1,?2)",
            params![job, body],
        )
        .unwrap();
    }

    fn live(db: &Connection, v: Value) -> Value {
        handle(db, &Method::POST, "/api/live", &v).unwrap().unwrap()
    }

    #[test]
    fn first_answer_lists_live_jobs_newest_first_with_their_tails() {
        let db = db();
        chunk(&db, "run", "one\n");
        chunk(&db, "done", "never shown\n");
        db.execute(
            "INSERT INTO approval_requests(id,job_id) VALUES('a','run')",
            [],
        )
        .unwrap();
        let answer = live(&db, json!({}));
        assert_eq!(answer["cursor"], 2);
        let jobs = answer["jobs"].as_array().unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0]["id"], "wait");
        assert_eq!(jobs[0]["text"], "");
        assert_eq!(jobs[0]["approval_pending"], false);
        assert_eq!(jobs[1]["prompt"], "Build the dock");
        assert_eq!(jobs[1]["text"], "one\n");
        assert_eq!(jobs[1]["reset"], true);
        assert_eq!(jobs[1]["approval_pending"], true);
        assert_eq!(jobs[1]["project"], "monti");
    }

    #[test]
    fn later_answers_send_only_new_output() {
        let db = db();
        chunk(&db, "run", "one\n");
        let first = live(&db, json!({}));
        chunk(&db, "run", "two\n");
        chunk(&db, "done", "ignored\n");
        let next = live(&db, json!({"after": first["cursor"]}));
        assert_eq!(next["cursor"], 3);
        assert_eq!(next["jobs"][1]["text"], "two\n");
        assert_eq!(next["jobs"][1]["reset"], false);
        let quiet = live(&db, json!({"after": next["cursor"]}));
        assert_eq!(quiet["jobs"][1]["text"], "");
    }

    #[test]
    fn a_flood_of_output_resends_the_tail_at_a_line_boundary() {
        let db = db();
        let first = live(&db, json!({}));
        chunk(&db, "run", "start of a line ");
        for _ in 0..12 {
            chunk(&db, "run", &"x".repeat(20_000));
        }
        chunk(&db, "run", "end\n");
        let next = live(&db, json!({"after": first["cursor"]}));
        let job = &next["jobs"][1];
        assert_eq!(job["reset"], true);
        let text = job["text"].as_str().unwrap();
        assert!(text.ends_with("end\n"));
        assert!(text.len() < 300_000);
    }

    #[test]
    fn caps_long_prompts_and_rejects_bad_cursors_and_other_routes() {
        let db = db();
        db.execute(
            "UPDATE jobs SET prompt=?1 WHERE id='run'",
            ["y".repeat(500)],
        )
        .unwrap();
        assert_eq!(
            live(&db, json!({}))["jobs"][1]["prompt"]
                .as_str()
                .unwrap()
                .len(),
            SUMMARY_CHARS
        );
        assert!(handle(&db, &Method::POST, "/api/live", &json!({"after": -1})).is_err());
        assert!(handle(&db, &Method::POST, "/api/live", &json!({"after": "x"})).is_err());
        assert!(live(&db, json!({"after": null}))["jobs"][1]["reset"] == true);
        assert!(handle(&db, &Method::GET, "/api/live", &json!({}))
            .unwrap()
            .is_none());
        assert!(handle(&db, &Method::POST, "/api/other", &json!({}))
            .unwrap()
            .is_none());
    }
}
