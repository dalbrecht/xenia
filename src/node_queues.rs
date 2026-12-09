//! Per-node queues: one Off / On / Auto setting for each project on each machine.
//!
//! Off: the node takes no new work for the project that was not sent to it by name.
//! On: it takes work sent to the project (today's behaviour).
//! Auto: as On, and the node's Monti workers also pick up ready tickets for it.
//!
//! A node with no saved setting for a project follows the project-wide "Automatic pickup"
//! opt-in (Auto when opted in, else On), so nothing changes for a controller that never
//! touches this. The machine's local policy stays the ceiling: a project the machine blocks,
//! or has not checked out, is reported as such and cannot be set from here.
use hyper::Method;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    On,
    Auto,
}

impl Mode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "off" => Some(Self::Off),
            "on" => Some(Self::On),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Auto => "auto",
        }
    }
}

fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS node_queues(node_id TEXT NOT NULL, project_id TEXT NOT NULL, mode TEXT NOT NULL CHECK(mode IN ('off','on','auto')), updated INTEGER NOT NULL, updated_by TEXT NOT NULL, PRIMARY KEY(node_id,project_id));",
    )
    .map_err(sql)
}

/// The project-wide default: Auto when the project is opted in to automatic pickup.
fn default_mode(db: &Connection, project: &str) -> Result<Mode> {
    let opted_in: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM worker_agent_projects WHERE project_id=?1)",
            [project],
            |r| r.get(0),
        )
        .map_err(sql)?;
    Ok(if opted_in { Mode::Auto } else { Mode::On })
}

/// The queue setting in force for `project` on `node`.
pub fn mode(db: &Connection, node: &str, project: &str) -> Result<Mode> {
    let saved: Option<String> = db
        .query_row(
            "SELECT mode FROM node_queues WHERE node_id=?1 AND project_id=?2",
            [node, project],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?;
    match saved.as_deref().and_then(Mode::parse) {
        Some(mode) => Ok(mode),
        None => default_mode(db, project),
    }
}

/// Clears per-node On/Auto settings after the project-wide opt-in changes, so that switch
/// still means "every machine". A node someone turned Off stays Off.
pub fn reset_project(db: &Connection, project: &str) -> Result<()> {
    db.execute(
        "DELETE FROM node_queues WHERE project_id=?1 AND mode IN ('on','auto')",
        [project],
    )
    .map(|_| ())
    .map_err(sql)
}

struct Node {
    id: String,
    name: String,
    allowed: Option<Vec<String>>,
    eligible: Vec<String>,
}

fn nodes(db: &Connection) -> Result<Vec<Node>> {
    let mut stmt = db
        .prepare("SELECT id,name,policy,eligible FROM nodes ORDER BY name,id")
        .map_err(sql)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(sql)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name, policy, eligible) = row.map_err(sql)?;
        let policy: Value = policy
            .and_then(|p| serde_json::from_str(&p).ok())
            .unwrap_or(Value::Null);
        // An empty list in the machine's policy means every project is allowed.
        let allowed = policy["projects"].as_array().and_then(|list| {
            let names: Vec<String> = list
                .iter()
                .filter_map(|p| p.as_str().map(str::to_owned))
                .collect();
            (!names.is_empty()).then_some(names)
        });
        let eligible = eligible
            .and_then(|e| serde_json::from_str(&e).ok())
            .unwrap_or_default();
        out.push(Node {
            id,
            name,
            allowed,
            eligible,
        });
    }
    Ok(out)
}

/// Why a cell cannot be set from the controller, or None when it can.
fn blocked(node: &Node, project_id: &str, project_name: &str) -> Option<&'static str> {
    if node
        .allowed
        .as_ref()
        .is_some_and(|allowed| !allowed.iter().any(|p| p == project_name))
    {
        Some("blocked")
    } else if !node.eligible.iter().any(|p| p == project_id) {
        Some("not_checked_out")
    } else {
        None
    }
}

fn grid(db: &Connection, at: i64) -> Result<Value> {
    let projects: Vec<(String, String)> = {
        let mut stmt = db
            .prepare("SELECT id,name FROM projects ORDER BY name,id")
            .map_err(sql)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(sql)?;
        rows.collect::<std::result::Result<_, _>>().map_err(sql)?
    };
    let nodes = nodes(db)?;
    let mut cells = Vec::new();
    for node in &nodes {
        for (pid, pname) in &projects {
            let saved: Option<(i64, String)> = db
                .query_row(
                    "SELECT updated,updated_by FROM node_queues WHERE node_id=?1 AND project_id=?2",
                    [&node.id, pid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(sql)?;
            let auto_today: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM monti_links l JOIN jobs j ON j.id=l.job_id WHERE l.agent_id IS NOT NULL AND j.node_id=?1 AND j.project_id=?2 AND j.created>?3",
                    params![node.id, pid, at - 86_400],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            cells.push(json!({
                "node_id": node.id,
                "project_id": pid,
                "mode": mode(db, &node.id, pid)?.as_str(),
                "state": blocked(node, pid, pname).unwrap_or("ready"),
                "automatic_runs_today": auto_today,
                "updated": saved.as_ref().map(|s| s.0),
                "updated_by": saved.as_ref().map(|s| s.1.clone()),
            }));
        }
    }
    Ok(json!({
        "projects": projects.iter().map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>(),
        "nodes": nodes.iter().map(|n| json!({"id": n.id, "name": n.name})).collect::<Vec<_>>(),
        "cells": cells,
        "now": at,
    }))
}

fn optional_text<'a>(v: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() && s.len() <= 128 => Ok(Some(s)),
        _ => Err(format!("{key} must be an ID or null")),
    }
}

/// Sets one cell, one project on every machine (`node_id` null), one machine for every
/// project (`project_id` null), or everything (both null). Cells the machine blocks or has
/// not checked out are skipped and listed, never forced.
fn set(db: &Connection, v: &Value, at: i64) -> Result<Value> {
    save(db, v, at, "controller")
}

fn save(db: &Connection, v: &Value, at: i64, by: &str) -> Result<Value> {
    let mode = v
        .get("mode")
        .and_then(Value::as_str)
        .and_then(Mode::parse)
        .ok_or("Choose a queue setting: off, on or auto")?;
    let node_id = optional_text(v, "node_id")?;
    let project_id = optional_text(v, "project_id")?;
    let projects: Vec<(String, String)> = {
        let mut stmt = db
            .prepare("SELECT id,name FROM projects WHERE ?1 IS NULL OR id=?1 ORDER BY name")
            .map_err(sql)?;
        let rows = stmt
            .query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(sql)?;
        rows.collect::<std::result::Result<_, _>>().map_err(sql)?
    };
    if project_id.is_some() && projects.is_empty() {
        return Err("Unknown project; refresh and try again".into());
    }
    let nodes: Vec<Node> = nodes(db)?
        .into_iter()
        .filter(|n| node_id.is_none_or(|id| n.id == id))
        .collect();
    if node_id.is_some() && nodes.is_empty() {
        return Err("Unknown node; refresh Nodes and try again".into());
    }
    let tx = db.unchecked_transaction().map_err(sql)?;
    let mut changed = 0;
    let mut skipped = Vec::new();
    for node in &nodes {
        for (pid, pname) in &projects {
            if let Some(reason) = blocked(node, pid, pname) {
                skipped.push(json!({"node_id": node.id, "project_id": pid, "reason": reason}));
                continue;
            }
            tx.execute(
                "INSERT INTO node_queues(node_id,project_id,mode,updated,updated_by) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(node_id,project_id) DO UPDATE SET mode=excluded.mode,updated=excluded.updated,updated_by=excluded.updated_by",
                params![node.id, pid, mode.as_str(), at, by],
            )
            .map_err(sql)?;
            changed += 1;
        }
    }
    if changed > 0 && mode == Mode::Auto {
        // Why: an agent waiting out its poll interval should see a newly automatic queue now.
        tx.execute("UPDATE worker_agents SET next_poll=0", [])
            .map_err(sql)?;
    }
    tx.commit().map_err(sql)?;
    if changed == 0 && node_id.is_some() && project_id.is_some() {
        let reason = skipped[0]["reason"].as_str().unwrap_or("");
        return Err(if reason == "blocked" {
            "This machine blocks the project; allow it on the machine first".into()
        } else {
            "This machine has no checkout of the project; assign and prepare it first".into()
        });
    }
    Ok(json!({"ok": true, "changed": changed, "skipped": skipped}))
}

/// When the cell was last saved, or None if it never was.
fn saved_at(db: &Connection, node_id: &str, project_id: &str) -> Result<Option<i64>> {
    db.query_row(
        "SELECT updated FROM node_queues WHERE node_id=?1 AND project_id=?2",
        [node_id, project_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(sql)
}

/// This machine's queues for its heartbeat reply, so its panel and `xenia worker status`
/// show the same settings as the controller.
pub fn for_node(db: &Connection, node_id: &str) -> Result<Value> {
    let Some(node) = nodes(db)?.into_iter().find(|n| n.id == node_id) else {
        return Ok(json!([]));
    };
    let mut stmt = db
        .prepare("SELECT id,name FROM projects ORDER BY name,id")
        .map_err(sql)?;
    let projects: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(sql)?
        .collect::<std::result::Result<_, _>>()
        .map_err(sql)?;
    let mut out = Vec::new();
    for (pid, name) in &projects {
        out.push(json!({
            "project_id": pid,
            "name": name,
            "mode": mode(db, node_id, pid)?.as_str(),
            "state": blocked(&node, pid, name).unwrap_or("ready"),
            "updated": saved_at(db, node_id, pid)?,
        }));
    }
    Ok(json!(out))
}

/// Applies the queue changes a machine sent with its heartbeat (made in its panel or with
/// `xenia worker queue`). The machine's own ceiling still holds: a project it blocks or has
/// not checked out is refused. Returns one message per refused change.
pub fn apply_from_machine(db: &Connection, node_id: &str, changes: &Value, at: i64) -> Vec<String> {
    let Some(changes) = changes.as_array() else {
        return Vec::new();
    };
    let mut refused = Vec::new();
    for change in changes.iter().take(256) {
        // Why: a missing project would mean "every project" to `save`; a machine names one.
        if !change["project_id"].as_str().is_some_and(|p| !p.is_empty()) {
            refused.push("A queue change from the machine named no project".into());
            continue;
        }
        // Why: a change carries the cell's `updated` the machine saw when it was made. If the
        // cell changed since (a newer edit on the controller, or this same change already
        // applied before a lost reply), the retransmitted change is stale and is dropped.
        let project_id = change["project_id"].as_str().unwrap_or("");
        match saved_at(db, node_id, project_id) {
            Ok(current) if json!(current) != change["based_on"] => continue,
            Err(error) => {
                refused.push(error);
                continue;
            }
            Ok(_) => {}
        }
        let request = json!({
            "node_id": node_id,
            "project_id": change["project_id"],
            "mode": change["mode"],
        });
        if let Err(error) = save(db, &request, at, "machine") {
            refused.push(error);
        }
    }
    refused
}

/// `POST /api/nodes/queues` reads the grid; `POST /api/nodes/queue` changes it.
pub fn handle(
    db: &Connection,
    method: &Method,
    path: &str,
    v: &Value,
    at: i64,
) -> Result<Option<Value>> {
    let read = match path {
        "/api/nodes/queues" => true,
        "/api/nodes/queue" => false,
        _ => return Ok(None),
    };
    if method != Method::POST {
        return Err("Use POST".into());
    }
    if read {
        grid(db, at).map(Some)
    } else {
        set(db, v, at).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE projects(id TEXT PRIMARY KEY,name TEXT,repository TEXT);
             CREATE TABLE nodes(id TEXT PRIMARY KEY,name TEXT,policy TEXT,eligible TEXT NOT NULL DEFAULT '[]');
             CREATE TABLE worker_agent_projects(project_id TEXT PRIMARY KEY);
             CREATE TABLE worker_agents(next_poll INTEGER);
             CREATE TABLE jobs(id TEXT,node_id TEXT,project_id TEXT,created INTEGER);
             CREATE TABLE monti_links(job_id TEXT, agent_id TEXT);
             INSERT INTO projects VALUES('p','xenia','r'),('q','monti','r'),('b','secret','r');
             INSERT INTO nodes VALUES('n1','mini','{\"projects\":[\"xenia\",\"monti\"]}','[\"p\",\"q\"]');
             INSERT INTO nodes VALUES('n2','book','{\"projects\":[]}','[\"p\"]');
             INSERT INTO worker_agents VALUES(500);",
        )
        .unwrap();
        setup(&db).unwrap();
        db
    }

    fn call(db: &Connection, path: &str, v: Value) -> Result<Value> {
        handle(db, &Method::POST, path, &v, 1_000).map(Option::unwrap)
    }

    fn cell<'a>(grid: &'a Value, node: &str, project: &str) -> &'a Value {
        grid["cells"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["node_id"] == node && c["project_id"] == project)
            .unwrap()
    }

    #[test]
    fn unset_queues_follow_the_project_wide_opt_in() {
        let db = database();
        assert_eq!(mode(&db, "n1", "p").unwrap(), Mode::On);
        db.execute("INSERT INTO worker_agent_projects VALUES('p')", [])
            .unwrap();
        assert_eq!(mode(&db, "n1", "p").unwrap(), Mode::Auto);
        assert_eq!(mode(&db, "n1", "q").unwrap(), Mode::On);
    }

    #[test]
    fn one_cell_is_set_and_shows_who_changed_it() {
        let db = database();
        let reply = call(
            &db,
            "/api/nodes/queue",
            json!({"node_id":"n1","project_id":"p","mode":"off"}),
        )
        .unwrap();
        assert_eq!(reply["changed"], 1);
        assert_eq!(mode(&db, "n1", "p").unwrap(), Mode::Off);
        assert_eq!(mode(&db, "n2", "p").unwrap(), Mode::On);
        let grid = call(&db, "/api/nodes/queues", json!({})).unwrap();
        let c = cell(&grid, "n1", "p");
        assert_eq!(c["mode"], "off");
        assert_eq!(c["updated"], 1_000);
        assert_eq!(c["updated_by"], "controller");
        assert_eq!(cell(&grid, "n2", "p")["updated"], Value::Null);
    }

    #[test]
    fn only_runs_a_worker_picked_up_count_as_automatic() {
        let db = database();
        db.execute_batch(
            "INSERT INTO jobs VALUES('auto','n1','p',900),('manual','n1','p',900),('old','n1','p',-100000);
             INSERT INTO monti_links VALUES('auto','agent'),('manual',NULL),('old','agent');",
        )
        .unwrap();
        let grid = call(&db, "/api/nodes/queues", json!({})).unwrap();
        assert_eq!(cell(&grid, "n1", "p")["automatic_runs_today"], 1);
    }

    #[test]
    fn the_grid_reports_blocked_and_missing_checkouts() {
        let db = database();
        let grid = call(&db, "/api/nodes/queues", json!({})).unwrap();
        assert_eq!(cell(&grid, "n1", "p")["state"], "ready");
        assert_eq!(cell(&grid, "n1", "b")["state"], "blocked");
        assert_eq!(cell(&grid, "n2", "q")["state"], "not_checked_out");
        assert_eq!(grid["nodes"].as_array().unwrap().len(), 2);
        assert_eq!(grid["projects"][0]["name"], "monti");
    }

    #[test]
    fn a_project_on_every_machine_skips_machines_that_cannot_take_it() {
        let db = database();
        let reply = call(
            &db,
            "/api/nodes/queue",
            json!({"node_id":null,"project_id":"q","mode":"auto"}),
        )
        .unwrap();
        assert_eq!(reply["changed"], 1);
        assert_eq!(
            reply["skipped"],
            json!([{"node_id":"n2","project_id":"q","reason":"not_checked_out"}])
        );
        assert_eq!(mode(&db, "n1", "q").unwrap(), Mode::Auto);
        // Agents are told to look again now.
        let poll: i64 = db
            .query_row("SELECT next_poll FROM worker_agents", [], |r| r.get(0))
            .unwrap();
        assert_eq!(poll, 0);
    }

    #[test]
    fn everything_at_once_sets_every_open_cell() {
        let db = database();
        let reply = call(&db, "/api/nodes/queue", json!({"mode":"auto"})).unwrap();
        // n1: p, q (b blocked); n2: p (q, b not checked out).
        assert_eq!(reply["changed"], 3);
        assert_eq!(reply["skipped"].as_array().unwrap().len(), 3);
        assert_eq!(mode(&db, "n2", "p").unwrap(), Mode::Auto);
    }

    #[test]
    fn a_single_blocked_cell_explains_the_next_step() {
        let db = database();
        let error = call(
            &db,
            "/api/nodes/queue",
            json!({"node_id":"n1","project_id":"b","mode":"on"}),
        )
        .unwrap_err();
        assert!(error.contains("allow it on the machine"), "{error}");
        let error = call(
            &db,
            "/api/nodes/queue",
            json!({"node_id":"n2","project_id":"q","mode":"on"}),
        )
        .unwrap_err();
        assert!(error.contains("assign and prepare"), "{error}");
    }

    #[test]
    fn bad_requests_are_refused() {
        let db = database();
        for (body, needle) in [
            (json!({"mode":"maybe"}), "off, on or auto"),
            (json!({}), "off, on or auto"),
            (json!({"mode":"on","node_id":"zz"}), "Unknown node"),
            (json!({"mode":"on","project_id":"zz"}), "Unknown project"),
            (json!({"mode":"on","node_id":7}), "node_id"),
        ] {
            let error = call(&db, "/api/nodes/queue", body).unwrap_err();
            assert!(error.contains(needle), "{error}");
        }
        assert!(handle(&db, &Method::GET, "/api/nodes/queues", &json!({}), 1).is_err());
        assert!(handle(&db, &Method::POST, "/api/other", &json!({}), 1)
            .unwrap()
            .is_none());
    }

    #[test]
    fn changing_the_project_wide_opt_in_resets_on_and_auto_but_keeps_off() {
        let db = database();
        call(
            &db,
            "/api/nodes/queue",
            json!({"node_id":"n1","project_id":"p","mode":"off"}),
        )
        .unwrap();
        call(
            &db,
            "/api/nodes/queue",
            json!({"node_id":"n2","project_id":"p","mode":"auto"}),
        )
        .unwrap();
        reset_project(&db, "p").unwrap();
        assert_eq!(mode(&db, "n1", "p").unwrap(), Mode::Off);
        assert_eq!(mode(&db, "n2", "p").unwrap(), Mode::On);
    }

    #[test]
    fn a_machine_sets_its_own_queues_within_its_ceiling() {
        let db = database();
        let refused = apply_from_machine(
            &db,
            "n1",
            &json!([
                {"project_id":"p","mode":"auto","based_on":null},
                {"project_id":"b","mode":"on","based_on":null},
                {"project_id":null,"mode":"off","based_on":null},
                {"project_id":"q","mode":"maybe","based_on":null}
            ]),
            1_000,
        );
        assert_eq!(refused.len(), 3, "{refused:?}");
        assert!(refused[0].contains("allow it on the machine"));
        assert_eq!(mode(&db, "n1", "p").unwrap(), Mode::Auto);
        assert_eq!(
            mode(&db, "n1", "q").unwrap(),
            Mode::On,
            "no project never means all"
        );
        assert_eq!(mode(&db, "n2", "p").unwrap(), Mode::On, "only its own node");
        let grid = call(&db, "/api/nodes/queues", json!({})).unwrap();
        assert_eq!(cell(&grid, "n1", "p")["updated_by"], "machine");
        let mine = for_node(&db, "n1").unwrap();
        assert_eq!(
            mine[0],
            json!({"project_id":"q","name":"monti","mode":"on","state":"ready","updated":null})
        );
        assert_eq!(mine[1]["state"], "blocked");
        assert_eq!(mine[2]["mode"], "auto");
        assert_eq!(mine[2]["updated"], 1_000);
        assert_eq!(for_node(&db, "nobody").unwrap(), json!([]));
        assert!(apply_from_machine(&db, "n1", &Value::Null, 1).is_empty());
    }

    #[test]
    fn a_retransmitted_machine_change_never_overwrites_a_newer_edit() {
        let db = database();
        let change = json!([{"project_id":"p","mode":"auto","based_on":null}]);
        assert!(apply_from_machine(&db, "n1", &change, 1_000).is_empty());
        // The reply was lost; the operator turns it Off; then the same change arrives again.
        call(
            &db,
            "/api/nodes/queue",
            json!({"node_id":"n1","project_id":"p","mode":"off"}),
        )
        .unwrap();
        assert!(apply_from_machine(&db, "n1", &change, 1_010).is_empty());
        assert_eq!(mode(&db, "n1", "p").unwrap(), Mode::Off);
        // A change made after seeing the operator's edit applies.
        let seen = for_node(&db, "n1").unwrap()[2]["updated"].clone();
        let newer = json!([{"project_id":"p","mode":"on","based_on":seen}]);
        apply_from_machine(&db, "n1", &newer, 1_020);
        assert_eq!(mode(&db, "n1", "p").unwrap(), Mode::On);
    }
}
