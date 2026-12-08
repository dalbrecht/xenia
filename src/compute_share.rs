//! Fair share of agent compute between projects.
//!
//! Each project may hold a percentage of compute. When a worker asks for work, the project that
//! is furthest below its share goes next, measured in slot time over the last 24 hours with older
//! time counting less (a linear decay to zero at 24 hours). Projects without a share only get a
//! slot when no project with a share has work waiting, so idle share is lent rather than wasted.
//! A cap limits how many of a project's jobs run at once. Inside a project, the oldest job goes
//! first. With no shares set, claiming stays first in, first out. Use can instead be measured
//! by model spend: tokens the runner reported, weighted the same way. See `docs/compute-share.md`.
use hyper::Method;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;

type Result<T> = std::result::Result<T, String>;

/// How far back slot time counts.
pub const WINDOW_SECONDS: i64 = 86_400;
/// The most jobs a cap can allow at once.
const MAX_CAP: i64 = 64;
/// Job states that hold a slot, as the claim path counts them.
const BUSY: &str = "'running','cancel_requested','unknown'";

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS project_shares(project_id TEXT PRIMARY KEY, share INTEGER NOT NULL, cap INTEGER);
         CREATE TABLE IF NOT EXISTS compute_settings(id INTEGER PRIMARY KEY CHECK(id=1), measure TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS job_slots(job_id TEXT PRIMARY KEY, project_id TEXT NOT NULL, started INTEGER NOT NULL, ended INTEGER);
         CREATE TRIGGER IF NOT EXISTS job_slot_start AFTER UPDATE OF state ON jobs
           WHEN NEW.state='running' AND OLD.state='queued'
           BEGIN INSERT OR IGNORE INTO job_slots(job_id,project_id,started) VALUES(NEW.id,NEW.project_id,CAST(strftime('%s','now') AS INTEGER)); END;
         CREATE TRIGGER IF NOT EXISTS job_slot_end AFTER UPDATE OF state ON jobs
           WHEN NEW.state NOT IN ({BUSY})
           BEGIN UPDATE job_slots SET ended=CAST(strftime('%s','now') AS INTEGER) WHERE job_id=NEW.id AND ended IS NULL; END;"
    ))
    .map_err(sql)
}

fn sql(error: rusqlite::Error) -> String {
    error.to_string()
}

/// Slot seconds from `start` to `end`, each weighted by how recent it is: 1 now, 0 at 24 hours ago.
pub fn decayed_seconds(start: i64, end: i64, now: i64) -> f64 {
    let from = start.max(now - WINDOW_SECONDS);
    let to = end.min(now);
    if to <= from {
        return 0.0;
    }
    let (oldest, newest) = ((now - from) as f64, (now - to) as f64);
    let window = WINDOW_SECONDS as f64;
    (oldest - newest) - (oldest * oldest - newest * newest) / (2.0 * window)
}

/// A token count at `at`, weighted like slot time: 1 now, 0 at 24 hours ago.
pub fn decayed_tokens(tokens: i64, at: i64, now: i64) -> f64 {
    let age = (now - at).max(0);
    if age >= WINDOW_SECONDS {
        return 0.0;
    }
    tokens as f64 * (1.0 - age as f64 / WINDOW_SECONDS as f64)
}

/// How use is measured: `slot_time` (the default) or `model_spend`.
pub fn measure(db: &Connection) -> Result<String> {
    let stored: Option<String> = db
        .query_row("SELECT measure FROM compute_settings WHERE id=1", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(sql)?;
    Ok(stored.unwrap_or_else(|| "slot_time".into()))
}

/// Where one project stands against its share.
#[derive(Debug, Clone, PartialEq)]
pub struct Standing {
    pub share: i64,
    pub cap: Option<i64>,
    /// Its part of all recent slot time, 0 to 100.
    pub used: f64,
    pub running: i64,
}

impl Standing {
    fn is_at_cap(&self) -> bool {
        self.cap.is_some_and(|cap| self.running >= cap)
    }
}

/// Every project's share, cap, recent use and running jobs.
pub fn standings(db: &Connection, now: i64) -> Result<HashMap<String, Standing>> {
    db.execute(
        "DELETE FROM job_slots WHERE ended IS NOT NULL AND ended<?1",
        [now - WINDOW_SECONDS],
    )
    .map_err(sql)?;
    db.execute(
        "DELETE FROM usage_events WHERE at<?1",
        [now - WINDOW_SECONDS],
    )
    .map_err(sql)?;
    let mut usage: HashMap<String, f64> = HashMap::new();
    if measure(db)? == "model_spend" {
        let mut statement = db
            .prepare("SELECT project_id,at,tokens FROM usage_events")
            .map_err(sql)?;
        let events = statement
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(sql)?;
        for event in events {
            let (project, at, tokens) = event.map_err(sql)?;
            *usage.entry(project).or_default() += decayed_tokens(tokens, at, now);
        }
    } else {
        let mut statement = db
            .prepare("SELECT project_id,started,ended FROM job_slots")
            .map_err(sql)?;
        let slots = statement
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            })
            .map_err(sql)?;
        for slot in slots {
            let (project, started, ended) = slot.map_err(sql)?;
            *usage.entry(project).or_default() +=
                decayed_seconds(started, ended.unwrap_or(now), now);
        }
    }
    let total: f64 = usage.values().sum();
    let mut statement = db
        .prepare(&format!(
            "SELECT p.id, COALESCE(s.share,0), s.cap, (SELECT count(*) FROM jobs j WHERE j.project_id=p.id AND j.state IN ({BUSY}))
             FROM projects p LEFT JOIN project_shares s ON s.project_id=p.id"
        ))
        .map_err(sql)?;
    let rows = statement
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })
        .map_err(sql)?;
    let mut standings = HashMap::new();
    for row in rows {
        let (project, share, cap, running) = row.map_err(sql)?;
        let used = if total > 0.0 {
            usage.get(&project).copied().unwrap_or(0.0) * 100.0 / total
        } else {
            0.0
        };
        standings.insert(
            project,
            Standing {
                share,
                cap,
                used,
                running,
            },
        );
    }
    Ok(standings)
}

/// Which candidate goes next and why, from candidates' projects listed oldest job first.
///
/// `None` when every candidate's project is at its cap.
pub fn choose(
    standings: &HashMap<String, Standing>,
    projects: &[&str],
    names: &HashMap<String, String>,
) -> Option<(usize, String)> {
    let standing = |project: &str| standings.get(project);
    let open: Vec<usize> = (0..projects.len())
        .filter(|&index| !standing(projects[index]).is_some_and(Standing::is_at_cap))
        .collect();
    let name = |project: &str| {
        names
            .get(project)
            .cloned()
            .unwrap_or_else(|| project.to_owned())
    };
    let has_share = |project: &str| standing(project).is_some_and(|s| s.share > 0);
    let first = *open.first()?;
    if !standings.values().any(|s| s.share > 0) {
        return Some((
            first,
            format!(
                "{} has the oldest waiting job; no project has a share",
                name(projects[first])
            ),
        ));
    }
    let shared = open
        .iter()
        .copied()
        .filter(|&index| has_share(projects[index]));
    // Why: max_by keeps the last of equal keys, so compare on the negated index to keep the oldest job.
    let best = shared.max_by(|&left, &right| {
        let deficit = |index: usize| {
            let s = &standings[projects[index]];
            s.share as f64 - s.used
        };
        deficit(left)
            .total_cmp(&deficit(right))
            .then(right.cmp(&left))
    });
    match best {
        Some(index) => {
            let s = &standings[projects[index]];
            Some((
                index,
                format!(
                    "{} is furthest below its share: {:.0}% of recent use against a {}% share",
                    name(projects[index]),
                    s.used,
                    s.share
                ),
            ))
        }
        None => Some((
            first,
            format!(
                "No project with a share has work waiting, so {} borrows the slot",
                name(projects[first])
            ),
        )),
    }
}

fn project_names(db: &Connection) -> Result<HashMap<String, String>> {
    let mut statement = db.prepare("SELECT id,name FROM projects").map_err(sql)?;
    let rows = statement
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(sql)?;
    rows.collect::<std::result::Result<_, _>>().map_err(sql)
}

/// For the claim path: the index of the job to hand out among `projects`, oldest job first.
pub fn pick(db: &Connection, now: i64, projects: &[&str]) -> Result<Option<usize>> {
    let standings = standings(db, now)?;
    Ok(choose(&standings, projects, &HashMap::new()).map(|(index, _)| index))
}

/// `POST /api/compute/shares` and `POST /api/compute/share`.
pub fn handle(
    db: &Connection,
    method: &Method,
    path: &str,
    v: &Value,
    now: i64,
) -> Result<Option<Value>> {
    if !path.starts_with("/api/compute/") {
        return Ok(None);
    }
    if method != Method::POST {
        return Err("Use POST".into());
    }
    match path {
        "/api/compute/shares" => shares(db, now).map(Some),
        "/api/compute/measure" => {
            let measure = v["measure"].as_str().unwrap_or("");
            if measure != "slot_time" && measure != "model_spend" {
                return Err("measure must be slot_time or model_spend".into());
            }
            db.execute(
                "INSERT INTO compute_settings(id,measure) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET measure=excluded.measure",
                [measure],
            )
            .map_err(sql)?;
            shares(db, now).map(Some)
        }
        "/api/compute/share" => {
            set_share(db, v)?;
            shares(db, now).map(Some)
        }
        _ => Err("Unknown compute endpoint".into()),
    }
}

fn set_share(db: &Connection, v: &Value) -> Result<()> {
    let project = v["project"].as_str().unwrap_or("");
    let known: Option<String> = db
        .query_row("SELECT id FROM projects WHERE id=?1", [project], |r| {
            r.get(0)
        })
        .optional()
        .map_err(sql)?;
    let Some(project) = known else {
        return Err("Unknown project".into());
    };
    let share = v["share"]
        .as_i64()
        .filter(|share| (0..=100).contains(share))
        .ok_or("share must be a whole percentage from 0 to 100")?;
    let cap = match &v["cap"] {
        Value::Null => None,
        cap => Some(
            cap.as_i64()
                .filter(|cap| (1..=MAX_CAP).contains(cap))
                .ok_or(format!(
                    "cap must be empty or a whole number from 1 to {MAX_CAP}"
                ))?,
        ),
    };
    let others: i64 = db
        .query_row(
            "SELECT COALESCE(SUM(share),0) FROM project_shares WHERE project_id<>?1",
            [&project],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if others + share > 100 {
        return Err(format!(
            "Shares would add up to {}%; other projects already hold {others}%, so lower one of them first",
            others + share
        ));
    }
    if share == 0 && cap.is_none() {
        db.execute("DELETE FROM project_shares WHERE project_id=?1", [&project])
            .map_err(sql)?;
    } else {
        db.execute(
            "INSERT INTO project_shares(project_id,share,cap) VALUES(?1,?2,?3) ON CONFLICT(project_id) DO UPDATE SET share=excluded.share,cap=excluded.cap",
            params![project, share, cap],
        )
        .map_err(sql)?;
    }
    Ok(())
}

fn shares(db: &Connection, now: i64) -> Result<Value> {
    let standings = standings(db, now)?;
    let names = project_names(db)?;
    let mut statement = db
        .prepare("SELECT project_id FROM jobs WHERE state='queued' ORDER BY created,rowid")
        .map_err(sql)?;
    let queued: Vec<String> = statement
        .query_map([], |r| r.get(0))
        .map_err(sql)?
        .collect::<std::result::Result<_, _>>()
        .map_err(sql)?;
    let waiting: Vec<&str> = queued.iter().map(String::as_str).collect();
    let next = choose(&standings, &waiting, &names).map(|(index, reason)| {
        json!({"project": waiting[index], "name": names.get(waiting[index]), "reason": reason})
    });
    let mut projects: Vec<Value> = standings
        .iter()
        .map(|(project, s)| {
            json!({
                "id": project,
                "name": names.get(project),
                "share": s.share,
                "cap": s.cap,
                "used": (s.used * 10.0).round() / 10.0,
                "running": s.running,
                "queued": waiting.iter().filter(|p| **p == project).count(),
            })
        })
        .collect();
    projects.sort_by_key(|p| p["name"].as_str().unwrap_or("").to_lowercase());
    let total: i64 = standings.values().map(|s| s.share).sum();
    let capped = waiting.is_empty() || next.is_some();
    Ok(json!({
        "measure": measure(db)?,
        "window_hours": WINDOW_SECONDS / 3600,
        "total_share": total,
        "projects": projects,
        "next": next,
        "all_capped": !capped,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE projects(id TEXT PRIMARY KEY, name TEXT NOT NULL, repository TEXT NOT NULL);
             CREATE TABLE jobs(id TEXT PRIMARY KEY, project_id TEXT NOT NULL, state TEXT NOT NULL, created INTEGER NOT NULL);
             INSERT INTO projects VALUES('m','Monti','r'),('x','Xenia','r'),('d','Dopo','r');",
        )
        .unwrap();
        crate::job_usage::setup(&db).unwrap();
        setup(&db).unwrap();
        db
    }

    fn post(db: &Connection, path: &str, v: Value, now: i64) -> Result<Value> {
        handle(db, &Method::POST, path, &v, now).map(Option::unwrap)
    }

    fn slot(db: &Connection, project: &str, started: i64, ended: Option<i64>) {
        db.execute(
            "INSERT INTO job_slots(job_id,project_id,started,ended) VALUES(lower(hex(randomblob(8))),?1,?2,?3)",
            params![project, started, ended],
        )
        .unwrap();
    }

    fn queue(db: &Connection, id: &str, project: &str, created: i64) {
        db.execute(
            "INSERT INTO jobs VALUES(?1,?2,'queued',?3)",
            params![id, project, created],
        )
        .unwrap();
    }

    #[test]
    fn should_weight_recent_slot_time_more_and_ignore_time_outside_the_window() {
        let now = 10 * WINDOW_SECONDS;
        assert!((decayed_seconds(now - 3600, now, now) - 3525.0).abs() < 1e-6);
        assert!(decayed_seconds(now - WINDOW_SECONDS, now - WINDOW_SECONDS + 3600, now) < 76.0);
        assert_eq!(decayed_seconds(0, now - WINDOW_SECONDS, now), 0.0);
        assert_eq!(decayed_seconds(now, now + 50, now), 0.0);
        let whole = decayed_seconds(0, now, now);
        assert!((whole - WINDOW_SECONDS as f64 / 2.0).abs() < 1e-6);
    }

    #[test]
    fn should_record_slot_time_when_a_job_starts_and_ends() {
        let db = database();
        queue(&db, "j", "m", 1);
        db.execute("UPDATE jobs SET state='running' WHERE id='j'", [])
            .unwrap();
        db.execute("UPDATE jobs SET state='unknown' WHERE id='j'", [])
            .unwrap();
        let open: Option<i64> = db
            .query_row("SELECT ended FROM job_slots WHERE job_id='j'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(open, None);
        db.execute("UPDATE jobs SET state='succeeded' WHERE id='j'", [])
            .unwrap();
        let (project, ended): (String, Option<i64>) = db
            .query_row(
                "SELECT project_id,ended FROM job_slots WHERE job_id='j'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(project, "m");
        assert!(ended.is_some());
    }

    #[test]
    fn should_stay_first_in_first_out_with_no_shares_but_respect_caps() {
        let db = database();
        let names = project_names(&db).unwrap();
        let now = 1_000_000;
        let standings = standings(&db, now).unwrap();
        assert_eq!(
            choose(&standings, &["x", "m"], &names),
            Some((
                0,
                "Xenia has the oldest waiting job; no project has a share".into()
            ))
        );
        post(
            &db,
            "/api/compute/share",
            json!({"project":"x","share":0,"cap":1}),
            now,
        )
        .unwrap();
        queue(&db, "running", "x", 1);
        db.execute("UPDATE jobs SET state='running' WHERE id='running'", [])
            .unwrap();
        assert_eq!(pick(&db, now, &["x", "m"]).unwrap(), Some(1));
        assert_eq!(pick(&db, now, &["x"]).unwrap(), None);
        assert_eq!(pick(&db, now, &[]).unwrap(), None);
    }

    #[test]
    fn should_give_the_slot_to_the_project_furthest_below_its_share() {
        let db = database();
        let now = 1_000_000;
        post(
            &db,
            "/api/compute/share",
            json!({"project":"m","share":60}),
            now,
        )
        .unwrap();
        post(
            &db,
            "/api/compute/share",
            json!({"project":"x","share":40}),
            now,
        )
        .unwrap();
        slot(&db, "m", now - 3600, None);
        slot(&db, "x", now - 7200, Some(now - 6000));
        let standings = standings(&db, now).unwrap();
        let names = project_names(&db).unwrap();
        let (index, reason) = choose(&standings, &["m", "x", "d"], &names).unwrap();
        assert_eq!(index, 1);
        assert!(
            reason.starts_with("Xenia is furthest below its share: "),
            "{reason}"
        );
        assert!(reason.ends_with("against a 40% share"), "{reason}");
        // Equal deficits keep the oldest job.
        let fresh = database();
        post(
            &fresh,
            "/api/compute/share",
            json!({"project":"m","share":50}),
            now,
        )
        .unwrap();
        post(
            &fresh,
            "/api/compute/share",
            json!({"project":"x","share":50}),
            now,
        )
        .unwrap();
        assert_eq!(pick(&fresh, now, &["x", "m", "x"]).unwrap(), Some(0));
    }

    #[test]
    fn should_lend_the_slot_to_a_project_without_a_share_when_shared_ones_are_idle_or_capped() {
        let db = database();
        let now = 1_000_000;
        post(
            &db,
            "/api/compute/share",
            json!({"project":"m","share":80,"cap":1}),
            now,
        )
        .unwrap();
        let standings = standings(&db, now).unwrap();
        let names = project_names(&db).unwrap();
        assert_eq!(
            choose(&standings, &["d", "x"], &names),
            Some((
                0,
                "No project with a share has work waiting, so Dopo borrows the slot".into()
            ))
        );
        queue(&db, "busy", "m", 1);
        db.execute("UPDATE jobs SET state='running' WHERE id='busy'", [])
            .unwrap();
        assert_eq!(pick(&db, now, &["m", "d"]).unwrap(), Some(1));
        // An unknown project (no row) is treated as having no share.
        assert_eq!(choose(&standings, &["gone"], &names).map(|c| c.0), Some(0));
    }

    #[test]
    fn should_list_shares_use_and_who_goes_next() {
        let db = database();
        let now = 1_000_000;
        post(
            &db,
            "/api/compute/share",
            json!({"project":"m","share":70,"cap":2}),
            now,
        )
        .unwrap();
        post(
            &db,
            "/api/compute/share",
            json!({"project":"x","share":30}),
            now,
        )
        .unwrap();
        slot(&db, "m", now - 600, Some(now));
        slot(
            &db,
            "x",
            now - 2 * WINDOW_SECONDS,
            Some(now - 2 * WINDOW_SECONDS + 5),
        );
        queue(&db, "a", "m", 1);
        queue(&db, "b", "x", 2);
        let answer = post(&db, "/api/compute/shares", json!({}), now).unwrap();
        assert_eq!(answer["measure"], "slot_time");
        assert_eq!(answer["window_hours"], 24);
        assert_eq!(answer["total_share"], 100);
        assert_eq!(answer["all_capped"], false);
        assert_eq!(answer["next"]["project"], "x");
        assert_eq!(answer["next"]["name"], "Xenia");
        let names: Vec<&str> = answer["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Dopo", "Monti", "Xenia"]);
        assert_eq!(
            answer["projects"][1],
            json!({"id":"m","name":"Monti","share":70,"cap":2,"used":100.0,"running":0,"queued":1})
        );
        // The old slot fell out of the window and was pruned.
        let kept: i64 = db
            .query_row("SELECT count(*) FROM job_slots", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, 1);
        // Clearing a share with no cap removes the row.
        let cleared = post(
            &db,
            "/api/compute/share",
            json!({"project":"x","share":0,"cap":null}),
            now,
        )
        .unwrap();
        assert_eq!(cleared["total_share"], 70);
        let rows: i64 = db
            .query_row("SELECT count(*) FROM project_shares", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn should_say_when_every_waiting_project_is_at_its_cap() {
        let db = database();
        let now = 1_000_000;
        post(
            &db,
            "/api/compute/share",
            json!({"project":"m","share":50,"cap":1}),
            now,
        )
        .unwrap();
        queue(&db, "busy", "m", 1);
        db.execute("UPDATE jobs SET state='running' WHERE id='busy'", [])
            .unwrap();
        queue(&db, "waiting", "m", 2);
        let answer = post(&db, "/api/compute/shares", json!({}), now).unwrap();
        assert_eq!(answer["next"], Value::Null);
        assert_eq!(answer["all_capped"], true);
        let idle = database();
        let answer = post(&idle, "/api/compute/shares", json!({}), now).unwrap();
        assert_eq!(answer["next"], Value::Null);
        assert_eq!(answer["all_capped"], false);
    }

    #[test]
    fn should_measure_use_by_model_spend_when_chosen() {
        let db = database();
        let now = 1_000_000;
        assert_eq!(decayed_tokens(1000, now, now), 1000.0);
        assert_eq!(decayed_tokens(1000, now - WINDOW_SECONDS / 2, now), 500.0);
        assert_eq!(decayed_tokens(1000, now - WINDOW_SECONDS, now), 0.0);
        assert_eq!(decayed_tokens(1000, now + 10, now), 1000.0);
        post(
            &db,
            "/api/compute/share",
            json!({"project":"m","share":50}),
            now,
        )
        .unwrap();
        post(
            &db,
            "/api/compute/share",
            json!({"project":"x","share":50}),
            now,
        )
        .unwrap();
        // Slot time says Monti used everything; tokens say Xenia did.
        slot(&db, "m", now - 3600, Some(now));
        db.execute_batch(&format!(
            "INSERT INTO usage_events VALUES('a','x',{now},3000),('b','m',{now},1000),('old','m',{},99999)",
            now - 2 * WINDOW_SECONDS
        ))
        .unwrap();
        assert_eq!(pick(&db, now, &["m", "x"]).unwrap(), Some(1));
        let answer = post(
            &db,
            "/api/compute/measure",
            json!({"measure":"model_spend"}),
            now,
        )
        .unwrap();
        assert_eq!(answer["measure"], "model_spend");
        assert_eq!(answer["projects"][1]["used"], 25.0);
        assert_eq!(answer["projects"][2]["used"], 75.0);
        assert_eq!(pick(&db, now, &["x", "m"]).unwrap(), Some(1));
        let kept: i64 = db
            .query_row("SELECT count(*) FROM usage_events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, 2);
        assert_eq!(
            post(
                &db,
                "/api/compute/measure",
                json!({"measure":"dollars"}),
                now
            )
            .unwrap_err(),
            "measure must be slot_time or model_spend"
        );
        post(
            &db,
            "/api/compute/measure",
            json!({"measure":"slot_time"}),
            now,
        )
        .unwrap();
        assert_eq!(pick(&db, now, &["m", "x"]).unwrap(), Some(1));
    }

    #[test]
    fn should_refuse_bad_shares_caps_projects_and_methods() {
        let db = database();
        let now = 1;
        post(
            &db,
            "/api/compute/share",
            json!({"project":"m","share":70}),
            now,
        )
        .unwrap();
        assert_eq!(
            post(&db, "/api/compute/share", json!({"project":"x","share":40}), now).unwrap_err(),
            "Shares would add up to 110%; other projects already hold 70%, so lower one of them first"
        );
        post(
            &db,
            "/api/compute/share",
            json!({"project":"m","share":90}),
            now,
        )
        .unwrap();
        assert_eq!(
            post(
                &db,
                "/api/compute/share",
                json!({"project":"nope","share":1}),
                now
            )
            .unwrap_err(),
            "Unknown project"
        );
        assert!(post(
            &db,
            "/api/compute/share",
            json!({"project":"x","share":101}),
            now
        )
        .unwrap_err()
        .starts_with("share must be"));
        assert!(post(
            &db,
            "/api/compute/share",
            json!({"project":"x","share":"5"}),
            now
        )
        .unwrap_err()
        .starts_with("share must be"));
        assert!(post(
            &db,
            "/api/compute/share",
            json!({"project":"x","share":5,"cap":0}),
            now
        )
        .unwrap_err()
        .starts_with("cap must be"));
        assert_eq!(
            post(&db, "/api/compute/nope", json!({}), now).unwrap_err(),
            "Unknown compute endpoint"
        );
        assert_eq!(
            handle(&db, &Method::GET, "/api/compute/shares", &json!({}), now).unwrap_err(),
            "Use POST"
        );
        assert_eq!(
            handle(&db, &Method::POST, "/api/jobs", &json!({}), now).unwrap(),
            None
        );
    }
}
