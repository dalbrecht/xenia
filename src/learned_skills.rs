//! Skills that agents learn from their runs, kept by the controller behind a human review gate.
//!
//! A run may leave a proposal in its worktree (`.xenia/skill-proposals/<name>/SKILL.md`): a new
//! procedure, or an edit of a learned skill it was given. The worker collects proposals when the
//! run succeeds and reports them through the durable outbox. A proposal never takes effect on its
//! own: a person approves it, which publishes a new version, or rejects it. Every later run on the
//! project receives the active skills in its claim, and the worker writes them where Claude Code
//! (`.claude/skills/`) and Codex (`.agents/skills/`) discover skills, excluded from git so they are
//! never committed or pushed. See `docs/learned-skills-spec.md`.
use hyper::Method;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::process::Command;

type Result<T> = std::result::Result<T, String>;
/// A stored proposal: job, project, name, description, body, base version and state.
type Proposal = (
    String,
    String,
    String,
    String,
    String,
    Option<i64>,
    String,
    Option<String>,
);

/// The largest skill body kept, in bytes.
pub const MAX_BODY_BYTES: usize = 16_384;
/// The longest description, in characters. Claude Code and Codex both index skills by it.
pub const MAX_DESCRIPTION_CHARS: usize = 400;
/// The most proposals one run may report.
pub const MAX_PROPOSALS_PER_RUN: usize = 3;
/// The most active skills one project receives (its own plus those for all projects).
pub const MAX_ACTIVE_PER_PROJECT: usize = 32;
/// The most pending proposals kept at once, so a looping agent cannot flood the review list.
pub const MAX_PENDING: i64 = 50;
/// Directory names on disk carry this prefix so they never collide with a repository's own skills.
pub const DISK_PREFIX: &str = "xenia-";
/// Where a run leaves proposals, relative to its worktree.
pub const PROPOSALS_DIR: &str = ".xenia/skill-proposals";
const MANIFEST: &str = ".xenia/skills.json";
const EXCLUDES: [&str; 3] = [
    "/.claude/skills/xenia-*/",
    "/.agents/skills/xenia-*/",
    "/.xenia/",
];

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS skills(id TEXT PRIMARY KEY, project_id TEXT, name TEXT NOT NULL, description TEXT NOT NULL, body TEXT NOT NULL, version INTEGER NOT NULL, state TEXT NOT NULL, created INTEGER NOT NULL, updated INTEGER NOT NULL);
         CREATE UNIQUE INDEX IF NOT EXISTS skills_scope_name ON skills(COALESCE(project_id,''),name);
         CREATE TABLE IF NOT EXISTS skill_versions(skill_id TEXT NOT NULL, version INTEGER NOT NULL, description TEXT NOT NULL, body TEXT NOT NULL, proposal_id TEXT, job_id TEXT, note TEXT, created INTEGER NOT NULL, PRIMARY KEY(skill_id,version));
         CREATE TABLE IF NOT EXISTS skill_proposals(id TEXT PRIMARY KEY, job_id TEXT NOT NULL, node_id TEXT NOT NULL, project_id TEXT NOT NULL, name TEXT NOT NULL, description TEXT NOT NULL, body TEXT NOT NULL, base_version INTEGER, base_skill_id TEXT, reason TEXT NOT NULL, state TEXT NOT NULL, created INTEGER NOT NULL, decided INTEGER, note TEXT, UNIQUE(job_id,name));
         CREATE INDEX IF NOT EXISTS skill_proposals_state ON skill_proposals(state,created);
         CREATE TABLE IF NOT EXISTS skill_uses(job_id TEXT NOT NULL, skill_id TEXT NOT NULL, version INTEGER NOT NULL, PRIMARY KEY(job_id,skill_id));",
    )
    .map_err(|e| e.to_string())
}

fn sql<T>(value: rusqlite::Result<T>) -> Result<T> {
    value.map_err(|e| e.to_string())
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{key} is required"))
}

/// A skill name: lowercase letters, digits and hyphens, starting with a letter or digit, at most 48
/// characters so the prefixed directory name stays within the 64 that skill loaders accept.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && !name.starts_with(DISK_PREFIX)
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Why a text looks like it carries a credential, or None. Skills are shared with every later run,
/// so a leaked token would spread; this refuses the common shapes rather than trying to redact.
pub fn secret_reason(body: &str) -> Option<&'static str> {
    const PREFIXES: [(&str, usize, &str); 9] = [
        ("-----BEGIN ", 0, "a private key"),
        ("ghp_", 20, "a GitHub token"),
        ("gho_", 20, "a GitHub token"),
        ("ghs_", 20, "a GitHub token"),
        ("github_pat_", 20, "a GitHub token"),
        ("sk-ant-", 20, "an Anthropic API key"),
        ("sk-", 32, "an API key"),
        ("xox", 20, "a Slack token"),
        ("AKIA", 16, "an AWS access key"),
    ];
    let token_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    for (prefix, min_tail, what) in PREFIXES {
        let mut from = 0;
        while let Some(found) = body[from..].find(prefix) {
            let start = from + found;
            let tail = &body[start + prefix.len()..];
            let run = tail.chars().take_while(|c| token_char(*c)).count();
            let starts_word = body[..start].chars().last().is_none_or(|c| !token_char(c));
            if starts_word && run >= min_tail {
                return Some(what);
            }
            from = start + prefix.len();
        }
    }
    let lower = body.to_ascii_lowercase();
    for marker in [
        "authorization: bearer ",
        "password=",
        "password: ",
        "api_key=",
    ] {
        if let Some(at) = lower.find(marker) {
            let value: String = body[at + marker.len()..]
                .chars()
                .take_while(|c| !c.is_whitespace())
                .collect();
            let placeholder = value.starts_with('$')
                || value.starts_with('<')
                || value.starts_with('{')
                || value.starts_with('"') && value.len() <= 2;
            if value.len() >= 12 && !placeholder {
                return Some("a credential");
            }
        }
    }
    None
}

/// Checks one proposal's fields; the error names what to fix.
pub fn validate(name: &str, description: &str, body: &str) -> Result<()> {
    if !valid_name(name) || name == PROPOSE_SKILL {
        return Err("A skill name uses lowercase letters, digits and hyphens (at most 48), and does not start with xenia-".into());
    }
    let description = description.trim();
    if description.is_empty() || description.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(format!(
            "A skill needs a one-line description of at most {MAX_DESCRIPTION_CHARS} characters saying when to use it"
        ));
    }
    if description.contains('\n') {
        return Err("A skill description is one line".into());
    }
    if body.trim().is_empty() {
        return Err("A skill needs instructions after its front matter".into());
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(format!(
            "A skill is at most {MAX_BODY_BYTES} bytes; keep the procedure and move detail elsewhere"
        ));
    }
    if let Some(what) = secret_reason(description).or_else(|| secret_reason(body)) {
        return Err(format!(
            "The skill appears to contain {what}; skills must not hold secrets"
        ));
    }
    Ok(())
}

/// Splits a SKILL.md into its front matter fields and body. Only flat `key: value` lines are read,
/// which is all a learned skill needs; anything else in the front matter is ignored.
pub fn parse(document: &str) -> Result<(Value, String)> {
    let document = document.strip_prefix('\u{feff}').unwrap_or(document);
    let normalized = document.replace("\r\n", "\n");
    let rest = normalized
        .strip_prefix("---\n")
        .ok_or("SKILL.md must start with --- front matter")?;
    let end = rest
        .find("\n---")
        .ok_or("SKILL.md front matter is not closed with ---")?;
    let (head, tail) = rest.split_at(end);
    let body = tail["\n---".len()..]
        .trim_start_matches(|c| c != '\n')
        .trim_start_matches('\n')
        .to_string();
    let mut fields = serde_json::Map::new();
    for line in head.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.starts_with(' ') || key.trim().is_empty() {
            continue;
        }
        let value = value.trim();
        let value = serde_json::from_str::<String>(value)
            .ok()
            .or_else(|| {
                value
                    .strip_prefix('\'')
                    .and_then(|v| v.strip_suffix('\''))
                    .map(|v| v.replace("''", "'"))
            })
            .unwrap_or_else(|| value.to_string());
        fields.insert(key.trim().to_string(), Value::String(value));
    }
    Ok((Value::Object(fields), body))
}

/// The SKILL.md a runner reads: the name carries the disk prefix, and the description is a JSON
/// string, which is valid YAML whatever punctuation it holds.
pub fn render(name: &str, description: &str, version: i64, body: &str) -> String {
    format!(
        "---\nname: {DISK_PREFIX}{name}\ndescription: {}\n---\n<!-- Learned skill, version {version}, approved in Xenia. To change it, see {PROPOSALS_DIR}/README.md. -->\n\n{}\n",
        serde_json::to_string(description.trim()).unwrap_or_default(),
        body.trim_end()
    )
}

/// The active skills a job's project receives, recorded as used by that job. Called in the claim
/// transaction, so a replayed claim response carries the same versions.
pub fn for_job(db: &Connection, job: &str) -> Result<Value> {
    let mut statement = sql(db.prepare(
        "SELECT s.id,s.name,s.description,s.body,s.version,s.project_id FROM skills s JOIN jobs j ON j.id=?1 WHERE s.state='active' AND (s.project_id IS NULL OR s.project_id=j.project_id) ORDER BY s.project_id IS NULL, s.updated DESC, s.name",
    ))?;
    let rows = sql(statement
        .query_map([job], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>()))?;
    let mut seen = std::collections::HashSet::new();
    let mut skills = Vec::new();
    for (id, name, description, body, version) in rows {
        // Why: a project's own skill shadows an all-projects skill of the same name.
        if !seen.insert(name.clone()) || skills.len() >= MAX_ACTIVE_PER_PROJECT {
            continue;
        }
        sql(db.execute(
            "INSERT OR IGNORE INTO skill_uses(job_id,skill_id,version) VALUES(?1,?2,?3)",
            params![job, id, version],
        ))?;
        skills.push(
            json!({"id":id,"name":name,"description":description,"body":body,"version":version}),
        );
    }
    Ok(Value::Array(skills))
}

/// Records a worker's proposals for a job it ran. Replays are idempotent per (job, name); each
/// proposal is accepted or refused on its own, and refusals come back with their reason.
pub fn record(db: &Connection, v: &Value, at: i64) -> Result<Value> {
    let node = text(v, "node_id")?;
    let job = text(v, "id")?;
    let owner: Option<(Option<String>, String, String)> = sql(db
        .query_row(
            "SELECT node_id,project_id,state FROM jobs WHERE id=?1",
            [job],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional())?;
    let Some((Some(owner), project, _)) = owner else {
        return Err("No job with this id belongs to this worker".into());
    };
    if owner != node {
        return Err("No job with this id belongs to this worker".into());
    }
    let proposals = v
        .get("proposals")
        .and_then(Value::as_array)
        .ok_or("proposals is required")?;
    let mut accepted = 0;
    let mut refused = Vec::new();
    for (index, proposal) in proposals.iter().enumerate() {
        let name = proposal.get("name").and_then(Value::as_str).unwrap_or("");
        if index >= MAX_PROPOSALS_PER_RUN {
            refused.push(json!({"name":name,"reason":format!("A run may propose at most {MAX_PROPOSALS_PER_RUN} skills")}));
            continue;
        }
        let description = proposal
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("");
        let body = proposal.get("body").and_then(Value::as_str).unwrap_or("");
        let reason: String = proposal
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(500)
            .collect();
        if let Err(error) = validate(name, description, body) {
            refused.push(json!({"name":name,"reason":error}));
            continue;
        }
        if let Some(what) = secret_reason(&reason) {
            refused.push(
                json!({"name":name,"reason":format!("The reason appears to contain {what}")}),
            );
            continue;
        }
        let exists: bool = sql(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM skill_proposals WHERE job_id=?1 AND name=?2)",
            params![job, name],
            |r| r.get(0),
        ))?;
        if exists {
            accepted += 1;
            continue;
        }
        let pending: i64 = sql(db.query_row(
            "SELECT COUNT(*) FROM skill_proposals WHERE state='pending'",
            [],
            |r| r.get(0),
        ))?;
        if pending >= MAX_PENDING {
            refused.push(json!({"name":name,"reason":format!("{MAX_PENDING} skill proposals already wait for review")}));
            continue;
        }
        let base = proposal.get("base_version").and_then(Value::as_i64);
        let base_skill = proposal
            .get("base_skill_id")
            .and_then(Value::as_str)
            .filter(|_| base.is_some());
        sql(db.execute(
            "INSERT INTO skill_proposals(id,job_id,node_id,project_id,name,description,body,base_version,reason,state,created,base_skill_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'pending',?10,?11)",
            params![uuid::Uuid::new_v4().to_string(), job, node, project, name, description.trim(), body.trim_end(), base, reason, at, base_skill],
        ))?;
        accepted += 1;
    }
    Ok(json!({"accepted":accepted,"refused":refused}))
}

fn skill_json(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": row.get::<_, String>(0)?,
        "project_id": row.get::<_, Option<String>>(1)?,
        "project": row.get::<_, Option<String>>(2)?,
        "name": row.get::<_, String>(3)?,
        "description": row.get::<_, String>(4)?,
        "body": row.get::<_, String>(5)?,
        "version": row.get::<_, i64>(6)?,
        "updated": row.get::<_, i64>(7)?,
        "uses": row.get::<_, i64>(8)?,
    }))
}

/// The active skill a proposal would change, as (id, version, body), in the proposal's project
/// first and then for all projects.
fn target(db: &Connection, project: &str, name: &str) -> Result<Option<(String, i64, String)>> {
    sql(db
        .query_row(
            "SELECT id,version,body FROM skills WHERE name=?2 AND state='active' AND (project_id=?1 OR project_id IS NULL) ORDER BY project_id IS NULL LIMIT 1",
            params![project, name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional())
}

/// The skill a proposal would change. An edit names the exact skill it was given, so a project
/// skill retired after the run never falls through to the all-projects skill of the same name.
fn edited(
    db: &Connection,
    project: &str,
    name: &str,
    base_skill: Option<&str>,
) -> Result<Option<(String, i64, String)>> {
    match base_skill {
        Some(id) => sql(db
            .query_row(
                "SELECT id,version,body FROM skills WHERE id=?1 AND state='active'",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()),
        None => target(db, project, name),
    }
}

fn list(db: &Connection) -> Result<Value> {
    let mut statement = sql(db.prepare(
        "SELECT s.id,s.project_id,p.name,s.name,s.description,s.body,s.version,s.updated,(SELECT COUNT(*) FROM skill_uses u WHERE u.skill_id=s.id) FROM skills s LEFT JOIN projects p ON p.id=s.project_id WHERE s.state='active' ORDER BY s.updated DESC",
    ))?;
    let skills = sql(statement
        .query_map([], skill_json)
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>()))?;
    let mut statement = sql(db.prepare(
        "SELECT q.id,q.job_id,q.project_id,p.name,q.name,q.description,q.body,q.base_version,q.reason,q.created,j.prompt,j.runner,q.node_id,q.base_skill_id FROM skill_proposals q LEFT JOIN projects p ON p.id=q.project_id LEFT JOIN jobs j ON j.id=q.job_id WHERE q.state='pending' ORDER BY q.created DESC",
    ))?;
    let rows = sql(statement
        .query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "job_id": r.get::<_, String>(1)?,
                "project_id": r.get::<_, String>(2)?,
                "project": r.get::<_, Option<String>>(3)?,
                "name": r.get::<_, String>(4)?,
                "description": r.get::<_, String>(5)?,
                "body": r.get::<_, String>(6)?,
                "base_version": r.get::<_, Option<i64>>(7)?,
                "reason": r.get::<_, String>(8)?,
                "created": r.get::<_, i64>(9)?,
                "job_prompt": r.get::<_, Option<String>>(10)?.map(|p| p.chars().take(200).collect::<String>()),
                "runner": r.get::<_, Option<String>>(11)?,
                "node_id": r.get::<_, String>(12)?,
                "base_skill_id": r.get::<_, Option<String>>(13)?,
            }))
        })
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>()))?;
    let mut proposals = Vec::new();
    for mut proposal in rows {
        let project = proposal["project_id"].as_str().unwrap_or("").to_string();
        let name = proposal["name"].as_str().unwrap_or("").to_string();
        let base_skill = proposal["base_skill_id"].as_str().map(str::to_string);
        let current = edited(db, &project, &name, base_skill.as_deref())?;
        proposal["stale"] =
            json!(current.as_ref().map(|c| c.1) != proposal["base_version"].as_i64());
        proposal["current"] = match current {
            Some((_, version, body)) => json!({"version":version,"body":body}),
            None => Value::Null,
        };
        proposals.push(proposal);
    }
    Ok(json!({"skills":skills,"proposals":proposals}))
}

fn decide(db: &Connection, v: &Value, at: i64) -> Result<Value> {
    let id = text(v, "id")?;
    let decision = text(v, "decision")?;
    let note: Option<String> = v
        .get("note")
        .and_then(Value::as_str)
        .map(|n| n.chars().take(500).collect());
    let proposal: Option<Proposal> = sql(db
        .query_row(
            "SELECT job_id,project_id,name,description,body,base_version,state,base_skill_id FROM skill_proposals WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
        )
        .optional())?;
    let Some((job, project, name, description, body, base, state, base_skill)) = proposal else {
        return Err("Unknown skill proposal".into());
    };
    if state != "pending" {
        return Err(format!("This proposal was already {state}"));
    }
    match decision {
        "reject" => {
            sql(db.execute(
                "UPDATE skill_proposals SET state='rejected',decided=?2,note=?3 WHERE id=?1",
                params![id, at, note],
            ))?;
            Ok(json!({"state":"rejected"}))
        }
        "approve" => {
            // Why: the reviewer may tighten the wording before it goes live; it passes the same checks.
            let description = v
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or(&description)
                .trim()
                .to_string();
            let body = v
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or(&body)
                .trim_end()
                .to_string();
            validate(&name, &description, &body)?;
            let scope_all = v
                .get("all_projects")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let tx = sql(db.unchecked_transaction())?;
            let current = if scope_all {
                sql(tx
                    .query_row(
                        "SELECT id,version,body FROM skills WHERE name=?1 AND state='active' AND project_id IS NULL",
                        [&name],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional())?
            } else {
                edited(&tx, &project, &name, base_skill.as_deref())?
            };
            let current_version = current.as_ref().map(|c: &(String, i64, String)| c.1);
            if current_version != base {
                return Err(match (base, current_version) {
                    (None, Some(v)) => format!("A skill named {name} became active (version {v}) after this run proposed a new one; reject this and let a run refine it"),
                    (Some(b), Some(v)) => format!("{name} changed from version {b} to {v} since this run proposed an edit; reject this and let a run refine the new version"),
                    (Some(_), None) => format!("{name} was retired after this run proposed an edit; reject this proposal"),
                    (None, None) => unreachable!(),
                });
            }
            let (skill, version) = match current {
                Some((skill, version, _)) => {
                    sql(tx.execute(
                        "UPDATE skills SET description=?2,body=?3,version=?4,updated=?5 WHERE id=?1",
                        params![skill, description, body, version + 1, at],
                    ))?;
                    (skill, version + 1)
                }
                None => {
                    let skill = uuid::Uuid::new_v4().to_string();
                    let scope = if scope_all {
                        None
                    } else {
                        Some(project.as_str())
                    };
                    // Why: a retired skill keeps its row and history; approving the name again revives it.
                    let retired: Option<(String, i64)> = sql(tx
                        .query_row(
                            "SELECT id,version FROM skills WHERE name=?1 AND COALESCE(project_id,'')=COALESCE(?2,'')",
                            params![name, scope],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional())?;
                    if let Some((skill, version)) = retired {
                        sql(tx.execute(
                            "UPDATE skills SET description=?2,body=?3,version=?4,updated=?5,state='active' WHERE id=?1",
                            params![skill, description, body, version + 1, at],
                        ))?;
                        (skill, version + 1)
                    } else {
                        sql(tx.execute(
                            "INSERT INTO skills(id,project_id,name,description,body,version,state,created,updated) VALUES(?1,?2,?3,?4,?5,1,'active',?6,?6)",
                            params![skill, scope, name, description, body, at],
                        ))?;
                        (skill, 1)
                    }
                }
            };
            sql(tx.execute(
                "INSERT INTO skill_versions(skill_id,version,description,body,proposal_id,job_id,note,created) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![skill, version, description, body, id, job, note, at],
            ))?;
            sql(tx.execute(
                "UPDATE skill_proposals SET state='approved',decided=?2,note=?3 WHERE id=?1",
                params![id, at, note],
            ))?;
            sql(tx.commit())?;
            Ok(json!({"state":"approved","skill_id":skill,"version":version}))
        }
        _ => Err("decision must be approve or reject".into()),
    }
}

fn history(db: &Connection, v: &Value) -> Result<Value> {
    let id = text(v, "id")?;
    let mut statement = sql(db.prepare(
        "SELECT version,description,body,proposal_id,job_id,note,created FROM skill_versions WHERE skill_id=?1 ORDER BY version DESC",
    ))?;
    let versions = sql(statement
        .query_map([id], |r| {
            Ok(json!({
                "version": r.get::<_, i64>(0)?,
                "description": r.get::<_, String>(1)?,
                "body": r.get::<_, String>(2)?,
                "proposal_id": r.get::<_, Option<String>>(3)?,
                "job_id": r.get::<_, Option<String>>(4)?,
                "note": r.get::<_, Option<String>>(5)?,
                "created": r.get::<_, i64>(6)?,
            }))
        })
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>()))?;
    if versions.is_empty() {
        return Err("Unknown skill".into());
    }
    Ok(json!({"versions":versions}))
}

/// A ready-to-run prompt that copies an approved skill into the repository, for the New work form.
/// The run's branch becomes a draft pull request like any other, so the repository's own review
/// decides whether the skill also reaches people's interactive sessions.
fn export(db: &Connection, v: &Value) -> Result<Value> {
    let row: Option<(Option<String>, String, String, String, i64)> = sql(db
        .query_row(
            "SELECT project_id,name,description,body,version FROM skills WHERE id=?1 AND state='active'",
            [text(v, "id")?],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional())?;
    let (project, name, description, body, version) = row.ok_or("No active skill with this id")?;
    let document = format!(
        "---\nname: {name}\ndescription: {}\n---\n{}\n",
        serde_json::to_string(&description).unwrap_or_default(),
        body.trim_end()
    );
    let prompt = format!(
        "Add the learned skill \"{name}\" (version {version}, approved in Xenia) to this repository so people's own Claude Code and Codex sessions can use it.\n\n1. Write the file below, exactly as given, to .claude/skills/{name}/SKILL.md and to .agents/skills/{name}/SKILL.md. If either path already holds a different skill, stop and explain instead of overwriting it.\n2. Change nothing else.\n3. Commit with the message \"docs(skills): add {name} skill\".\n\nSKILL.md:\n\n{document}"
    );
    Ok(json!({"project_id":project,"prompt":prompt,"name":name}))
}

/// The people-facing API: `GET /api/skills`, and POST `/api/skills/decide`, `/api/skills/retire`,
/// `/api/skills/history` and `/api/skills/export`.
pub fn handle(
    db: &Connection,
    method: &Method,
    path: &str,
    v: &Value,
    at: i64,
) -> Result<Option<Value>> {
    match (method, path) {
        (&Method::GET, "/api/skills") => list(db).map(Some),
        (&Method::POST, "/api/skills/decide") => decide(db, v, at).map(Some),
        (&Method::POST, "/api/skills/history") => history(db, v).map(Some),
        (&Method::POST, "/api/skills/export") => export(db, v).map(Some),
        (&Method::POST, "/api/skills/retire") => {
            let changed = sql(db.execute(
                "UPDATE skills SET state='retired',updated=?2 WHERE id=?1 AND state='active'",
                params![text(v, "id")?, at],
            ))?;
            if changed == 0 {
                return Err("No active skill with this id".into());
            }
            Ok(Some(json!({"state":"retired"})))
        }
        _ => Ok(None),
    }
}

/// Whether a job's prompt gets the learned-skills paragraph. Only prompts Xenia writes itself do
/// (standing agents and Monti worker agents); a prompt a person typed reaches the runner unchanged,
/// and that run finds the built-in propose skill on its own.
pub fn prompts_for(db: &Connection, job: &str, standing_agent: bool) -> Result<bool> {
    if standing_agent {
        return Ok(true);
    }
    sql(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM monti_links WHERE job_id=?1 AND agent_id IS NOT NULL)",
        [job],
        |r| r.get(0),
    ))
}

/// The paragraph added to a Xenia-written prompt.
pub fn prompt_section(skills: &[Value]) -> String {
    let mut text = String::from("\n\nLearned skills: ");
    if skills.is_empty() {
        text.push_str("this project has no learned skills yet. ");
    } else {
        let names: Vec<String> = skills
            .iter()
            .filter_map(|s| s["name"].as_str().map(|n| format!("{DISK_PREFIX}{n}")))
            .collect();
        text.push_str(&format!(
            "approved procedures from earlier runs are installed as skills ({}). Use one when its description fits. ",
            names.join(", ")
        ));
    }
    text.push_str(&format!(
        "If this run taught you a reusable procedure (a multi-step workflow worth repeating, a dead end and the path that worked, or a correction to how this project is done), propose a skill before you finish by following the {DISK_PREFIX}{PROPOSE_SKILL} skill. A person reviews proposals before any run uses them. Do not commit them.\n"
    ));
    text
}

/// The built-in skill every run gets, so a runner discovers how to propose even when its prompt is
/// exactly what a person typed.
pub const PROPOSE_SKILL: &str = "propose-skill";
const PROPOSE_DESCRIPTION: &str = "Use before you finish a run that taught you a reusable procedure for this project (a multi-step workflow worth repeating, a dead end and the path that worked, or a correction to how this project is done). Proposes a learned skill, or an edit of one, for a person to review.";
const README: &str = "# Proposing a learned skill

A person reviews every proposal before any run uses it. Propose at most 3 per run,
and only when this run taught something another run on this project would reuse.

New skill: write `.xenia/skill-proposals/<name>/SKILL.md`, where `<name>` uses
lowercase letters, digits and hyphens.

Write proposals under `.xenia/skill-proposals/`; git ignores that folder, so do
not commit or stage them.

Change a learned skill: copy `.claude/skills/xenia-<name>/SKILL.md` (or the same
file under `.agents/skills/`) to `.xenia/skill-proposals/<name>/SKILL.md`, using the
name without `xenia-`, and edit it. Keep what still holds; fix what this run proved wrong.

Format:

    ---
    name: <name>
    description: One line saying when to use this skill.
    reason: One line saying what this run learned that makes it worth keeping.
    ---
    ## When to use
    ## Procedure
    ## Pitfalls
    ## Verification

Write lessons, not a log: no ticket numbers, dates, run narration or quoted chat.
Never include tokens, keys, passwords or personal data. At most 16 KB.
";

fn git_exclude_path(worktree: &Path) -> Result<std::path::PathBuf> {
    let mut command = Command::new("git");
    command.arg("-C").arg(crate::external_path(worktree)).args([
        "rev-parse",
        "--git-path",
        "info/exclude",
    ]);
    // Why: a launcher's GIT_DIR or GIT_INDEX_FILE would point this at another checkout.
    crate::scrub_xenia_env(&mut command);
    let output = command.output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let path = std::path::PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    Ok(if path.is_absolute() {
        path
    } else {
        crate::external_path(worktree).join(path)
    })
}

/// Keeps learned skills and proposals out of commits, diffs and pushed branches. The exclude file
/// is shared by the checkout's worktrees, so the lines are added once.
fn exclude_from_git(worktree: &Path) -> Result<()> {
    let path = git_exclude_path(worktree)?;
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let missing: Vec<&str> = EXCLUDES
        .iter()
        .copied()
        .filter(|line| !existing.lines().any(|l| l.trim() == *line))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut text = existing;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("# Xenia learned skills (never committed)\n");
    for line in missing {
        text.push_str(line);
        text.push('\n');
    }
    fs::write(&path, text).map_err(|e| e.to_string())
}

/// The directory at `relative` inside the worktree, created if missing. Every component must be a
/// real directory: a checkout can track a symlink such as `.claude/skills -> /elsewhere`, and the
/// worker (which is not sandboxed) must never delete or write through it.
fn real_dir(worktree: &Path, relative: &str) -> Result<std::path::PathBuf> {
    let mut path = worktree.to_path_buf();
    for component in relative.split('/') {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!(
                    "{} is a symbolic link; learned skills are not installed through links",
                    path.display()
                ))
            }
            Ok(metadata) if !metadata.is_dir() => {
                return Err(format!("{} is not a directory", path.display()))
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&path).map_err(|e| e.to_string())?
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(path)
}

/// Removes one entry without following a link: a link is unlinked, a directory removed with its
/// contents (std's recursive removal does not follow links inside it).
fn remove_entry(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if metadata.is_dir() {
        fs::remove_dir_all(path).map_err(|e| e.to_string())
    } else {
        fs::remove_file(path).map_err(|e| e.to_string())
    }
}

/// Writes the claim's skills into the worktree for both runners, replacing whatever an earlier run
/// of this worktree left, and clears stale proposals so a follow-up run reports only its own.
pub fn install(worktree: &Path, skills: &[Value]) -> Result<()> {
    exclude_from_git(worktree)?;
    let mut roots = Vec::new();
    for root in [".claude/skills", ".agents/skills"] {
        let directory = real_dir(worktree, root)?;
        for entry in fs::read_dir(&directory)
            .map_err(|e| e.to_string())?
            .flatten()
        {
            if entry.file_name().to_string_lossy().starts_with(DISK_PREFIX) {
                remove_entry(&entry.path())?;
            }
        }
        roots.push(directory);
    }
    let state = real_dir(worktree, ".xenia")?;
    let proposals = state.join("skill-proposals");
    if fs::symlink_metadata(&proposals).is_ok() {
        remove_entry(&proposals)?;
    }
    let proposals = real_dir(worktree, PROPOSALS_DIR)?;
    debug_assert!(proposals.ends_with("skill-proposals"));
    let guide = format!(
        "---\nname: {DISK_PREFIX}{PROPOSE_SKILL}\ndescription: {}\n---\n{README}",
        serde_json::to_string(PROPOSE_DESCRIPTION).unwrap_or_default()
    );
    for root in &roots {
        let directory = root.join(format!("{DISK_PREFIX}{PROPOSE_SKILL}"));
        fs::create_dir(&directory).map_err(|e| e.to_string())?;
        fs::write(directory.join("SKILL.md"), &guide).map_err(|e| e.to_string())?;
    }
    let mut manifest = serde_json::Map::new();
    for skill in skills {
        let name = text(skill, "name")?;
        if !valid_name(name) || name == PROPOSE_SKILL {
            return Err(format!("Invalid learned skill name {name}"));
        }
        let version = skill["version"].as_i64().unwrap_or(1);
        let document = render(
            name,
            text(skill, "description")?,
            version,
            text(skill, "body")?,
        );
        for root in &roots {
            let directory = root.join(format!("{DISK_PREFIX}{name}"));
            fs::create_dir(&directory).map_err(|e| e.to_string())?;
            fs::write(directory.join("SKILL.md"), &document).map_err(|e| e.to_string())?;
        }
        manifest.insert(
            name.to_string(),
            json!({"id":skill["id"],"version":version,"body":skill["body"],"description":skill["description"]}),
        );
    }
    fs::write(
        state.join("skills.json"),
        Value::Object(manifest).to_string(),
    )
    .map_err(|e| e.to_string())
}

/// Reads the run's proposals for its report. A proposal identical to the skill it was given is
/// dropped; one naming a learned skill carries the version it edits. Unreadable proposals come
/// back as refusals so the run's output can say why.
pub fn collect(worktree: &Path) -> (Vec<Value>, Vec<String>) {
    let mut proposals = Vec::new();
    let mut problems = Vec::new();
    // Why: the run may have swapped the folder for a link; never read through one.
    for relative in [".xenia", PROPOSALS_DIR] {
        match fs::symlink_metadata(worktree.join(relative)) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                problems.push(format!("{relative} is not a real directory"));
                return (proposals, problems);
            }
            Err(_) => return (proposals, problems),
        }
    }
    let manifest: Value = fs::symlink_metadata(worktree.join(MANIFEST))
        .ok()
        .filter(|m| m.is_file())
        .and_then(|_| fs::read_to_string(worktree.join(MANIFEST)).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({}));
    let Ok(entries) = fs::read_dir(worktree.join(PROPOSALS_DIR)) else {
        return (proposals, problems);
    };
    let mut entries: Vec<_> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let directory = entry.file_name().to_string_lossy().into_owned();
        let file = entry.path().join("SKILL.md");
        let Ok(metadata) = fs::symlink_metadata(&file) else {
            problems.push(format!("{directory}: no SKILL.md"));
            continue;
        };
        if !metadata.is_file() || metadata.len() as usize > MAX_BODY_BYTES * 2 {
            problems.push(format!(
                "{directory}: SKILL.md must be a regular file of at most {} bytes",
                MAX_BODY_BYTES * 2
            ));
            continue;
        }
        let parsed = fs::read_to_string(&file)
            .map_err(|e| e.to_string())
            .and_then(|document| parse(&document));
        let (fields, body) = match parsed {
            Ok(parsed) => parsed,
            Err(error) => {
                problems.push(format!("{directory}: {error}"));
                continue;
            }
        };
        let name = fields["name"]
            .as_str()
            .unwrap_or(&directory)
            .trim_start_matches(DISK_PREFIX)
            .to_string();
        let body = strip_banner(&body);
        let description = fields["description"].as_str().unwrap_or("").to_string();
        let base = &manifest[&name];
        if base.is_object()
            && base["body"].as_str().map(str::trim_end) == Some(body.trim_end())
            && base["description"].as_str() == Some(description.trim())
        {
            continue;
        }
        proposals.push(json!({
            "name": name,
            "description": description,
            "body": body,
            "reason": fields["reason"].as_str().unwrap_or(""),
            "base_version": base["version"],
            "base_skill_id": base["id"],
        }));
    }
    (proposals, problems)
}

/// Drops the provenance comment `render` adds, so an edit of a learned skill compares and stores
/// only what a person wrote or approved.
fn strip_banner(body: &str) -> String {
    let trimmed = body.trim_start();
    if let Some(rest) = trimmed.strip_prefix("<!-- Learned skill, version ") {
        if let Some(end) = rest.find("-->") {
            return rest[end + 3..].trim_start_matches(['\r', '\n']).to_string();
        }
    }
    body.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE projects(id TEXT PRIMARY KEY, name TEXT NOT NULL, repository TEXT NOT NULL); CREATE TABLE jobs(id TEXT PRIMARY KEY, project_id TEXT NOT NULL, prompt TEXT NOT NULL, runner TEXT NOT NULL, node_id TEXT, state TEXT NOT NULL); INSERT INTO projects VALUES('p','monti','monti'),('q','xenia','xenia'); INSERT INTO jobs VALUES('j1','p','Fix the build','claude','n1','succeeded'),('j2','p','Again','codex','n1','succeeded'),('j3','q','Other','claude','n2','succeeded');").unwrap();
        setup(&db).unwrap();
        db
    }

    fn proposal(name: &str, body: &str, base: Option<i64>) -> Value {
        json!({"name":name,"description":"Use when the release build fails","body":body,"reason":"Found the fix","base_version":base})
    }

    #[test]
    fn names_are_checked() {
        assert!(valid_name("release-build"));
        assert!(valid_name("a1"));
        assert!(!valid_name(""));
        assert!(!valid_name("-x"));
        assert!(!valid_name("Release"));
        assert!(!valid_name("xenia-x"));
        assert!(!valid_name("a/b"));
        assert!(!valid_name(&"a".repeat(49)));
        assert!(validate(PROPOSE_SKILL, "Use x", "body").is_err());
    }

    #[test]
    fn secrets_are_refused_and_placeholders_are_not() {
        assert!(secret_reason("use ghp_abcdefghijklmnopqrstuvwxyz0123").is_some());
        assert!(secret_reason("-----BEGIN OPENSSH PRIVATE KEY-----").is_some());
        assert!(secret_reason("key sk-ant-api03-abcdefghijklmnopqrstuvwxyz").is_some());
        assert!(secret_reason("AKIAABCDEFGHIJKLMNOP").is_some());
        assert!(secret_reason("Authorization: Bearer abcdef0123456789xyz").is_some());
        assert!(secret_reason("Authorization: Bearer $MONTI_TOKEN").is_none());
        assert!(secret_reason("run gh pr create; the risk-free path").is_none());
        assert!(secret_reason("task-ant-colony").is_none());
        assert!(secret_reason("password=<from keychain>").is_none());
    }

    #[test]
    fn parse_reads_front_matter_and_body() {
        let (fields, body) = parse("---\nname: release-build\ndescription: \"Use: when x\"\nreason: 'it''s new'\nmetadata:\n  nested: ignored\n---\n## Procedure\n1. Run it\n").unwrap();
        assert_eq!(fields["name"], "release-build");
        assert_eq!(fields["description"], "Use: when x");
        assert_eq!(fields["reason"], "it's new");
        assert!(fields.get("nested").is_none());
        assert_eq!(body, "## Procedure\n1. Run it\n");
        assert!(parse("no front matter").is_err());
        assert!(parse("---\nname: x\n").is_err());
        let (_, body) = parse("\u{feff}---\r\nname: x\r\n---\r\nBody\r\n").unwrap();
        assert_eq!(body, "Body\n");
    }

    #[test]
    fn render_round_trips_through_parse_and_collect() {
        let document = render(
            "release-build",
            "Use: \"quoted\" text",
            3,
            "## Procedure\nStep\n",
        );
        let (fields, body) = parse(&document).unwrap();
        assert_eq!(fields["name"], "xenia-release-build");
        assert_eq!(fields["description"], "Use: \"quoted\" text");
        assert_eq!(strip_banner(&body).trim_end(), "## Procedure\nStep");
    }

    #[test]
    fn report_requires_the_owning_worker_and_is_idempotent() {
        let db = db();
        let report = json!({"id":"j1","node_id":"n2","proposals":[proposal("release-build","## Procedure\nRun make",None)]});
        assert!(record(&db, &report, 1).is_err());
        let report = json!({"id":"j1","node_id":"n1","proposals":[proposal("release-build","## Procedure\nRun make",None)]});
        assert_eq!(record(&db, &report, 1).unwrap()["accepted"], 1);
        assert_eq!(record(&db, &report, 2).unwrap()["accepted"], 1);
        let count: i64 = db
            .query_row("SELECT COUNT(*) FROM skill_proposals", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn report_refuses_bad_proposals_individually() {
        let db = db();
        let report = json!({"id":"j1","node_id":"n1","proposals":[
            proposal("Bad Name","body",None),
            proposal("leaky","token ghp_abcdefghijklmnopqrstuvwxyz0123",None),
            proposal("big",&"x".repeat(MAX_BODY_BYTES + 1),None),
            proposal("fine","## Procedure\nok",None),
            proposal("fifth","## Procedure\nok",None),
        ]});
        let result = record(&db, &report, 1).unwrap();
        assert_eq!(result["accepted"], 0);
        assert_eq!(result["refused"].as_array().unwrap().len(), 5);
        let report = json!({"id":"j1","node_id":"n1","proposals":[proposal("fine","## Procedure\nok",None)]});
        assert_eq!(record(&db, &report, 1).unwrap()["accepted"], 1);
    }

    #[test]
    fn nothing_is_active_until_approved_and_runs_get_approved_versions() {
        let db = db();
        record(&db, &json!({"id":"j1","node_id":"n1","proposals":[proposal("release-build","## Procedure\nRun make",None)]}), 1).unwrap();
        assert_eq!(for_job(&db, "j2").unwrap(), json!([]));
        let listed = list(&db).unwrap();
        let id = listed["proposals"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(listed["proposals"][0]["stale"], false);
        assert_eq!(listed["proposals"][0]["job_prompt"], "Fix the build");
        let approved = decide(&db, &json!({"id":id,"decision":"approve"}), 2).unwrap();
        assert_eq!(approved["version"], 1);
        assert!(decide(&db, &json!({"id":id,"decision":"reject"}), 3).is_err());
        let skills = for_job(&db, "j2").unwrap();
        assert_eq!(skills[0]["name"], "release-build");
        assert_eq!(skills[0]["version"], 1);
        // Another project does not see it.
        assert_eq!(for_job(&db, "j3").unwrap(), json!([]));
        assert_eq!(list(&db).unwrap()["skills"][0]["uses"], 1);
    }

    #[test]
    fn refinements_bump_the_version_and_stale_ones_are_refused() {
        let db = db();
        record(
            &db,
            &json!({"id":"j1","node_id":"n1","proposals":[proposal("release-build","v1",None)]}),
            1,
        )
        .unwrap();
        let id = list(&db).unwrap()["proposals"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        decide(&db, &json!({"id":id,"decision":"approve"}), 2).unwrap();
        // Two runs edit version 1; the first approved wins, the second is stale.
        record(&db, &json!({"id":"j2","node_id":"n1","proposals":[proposal("release-build","v2 from j2",Some(1))]}), 3).unwrap();
        db.execute(
            "INSERT INTO jobs VALUES('j4','p','Third','claude','n1','succeeded')",
            [],
        )
        .unwrap();
        record(&db, &json!({"id":"j4","node_id":"n1","proposals":[proposal("release-build","v2 from j4",Some(1))]}), 4).unwrap();
        let listed = list(&db).unwrap();
        let by_job = |job: &str| {
            listed["proposals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["job_id"] == job)
                .unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let (first, second) = (by_job("j2"), by_job("j4"));
        let approved = decide(
            &db,
            &json!({"id":first,"decision":"approve","body":"v2 edited by Don"}),
            5,
        )
        .unwrap();
        assert_eq!(approved["version"], 2);
        let error = decide(&db, &json!({"id":second,"decision":"approve"}), 6).unwrap_err();
        assert!(error.contains("changed from version 1 to 2"), "{error}");
        assert_eq!(list(&db).unwrap()["proposals"][0]["stale"], true);
        decide(
            &db,
            &json!({"id":second,"decision":"reject","note":"stale"}),
            7,
        )
        .unwrap();
        let skill = list(&db).unwrap()["skills"][0].clone();
        assert_eq!(skill["body"], "v2 edited by Don");
        let versions = history(&db, &json!({"id":skill["id"]})).unwrap();
        assert_eq!(versions["versions"].as_array().unwrap().len(), 2);
        assert_eq!(versions["versions"][0]["job_id"], "j2");
    }

    #[test]
    fn approving_for_all_projects_reaches_other_projects_and_project_skills_shadow_it() {
        let db = db();
        record(
            &db,
            &json!({"id":"j1","node_id":"n1","proposals":[proposal("open-pr","shared",None)]}),
            1,
        )
        .unwrap();
        let id = list(&db).unwrap()["proposals"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        decide(
            &db,
            &json!({"id":id,"decision":"approve","all_projects":true}),
            2,
        )
        .unwrap();
        assert_eq!(for_job(&db, "j3").unwrap()[0]["body"], "shared");
        db.execute(
            "INSERT INTO skills VALUES('local','p','open-pr','Local','local',1,'active',3,3)",
            [],
        )
        .unwrap();
        let skills = for_job(&db, "j2").unwrap();
        assert_eq!(skills.as_array().unwrap().len(), 1);
        assert_eq!(skills[0]["body"], "local");
    }

    #[test]
    fn an_edit_of_a_retired_project_skill_never_changes_the_all_projects_skill() {
        let db = db();
        db.execute_batch("INSERT INTO skills VALUES('global',NULL,'open-pr','Global','global',1,'active',1,1),('local','p','open-pr','Local','local',1,'active',1,1);").unwrap();
        let given = for_job(&db, "j1").unwrap();
        assert_eq!(given[0]["id"], "local");
        record(&db, &json!({"id":"j1","node_id":"n1","proposals":[{"name":"open-pr","description":"Local","body":"local v2","base_version":1,"base_skill_id":"local"}]}), 2).unwrap();
        handle(
            &db,
            &Method::POST,
            "/api/skills/retire",
            &json!({"id":"local"}),
            3,
        )
        .unwrap();
        let listed = list(&db).unwrap();
        assert_eq!(listed["proposals"][0]["stale"], true);
        let id = listed["proposals"][0]["id"].as_str().unwrap().to_string();
        assert!(decide(&db, &json!({"id":id,"decision":"approve"}), 4)
            .unwrap_err()
            .contains("retired"));
        let body: String = db
            .query_row("SELECT body FROM skills WHERE id='global'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(body, "global");
    }

    #[cfg(unix)]
    #[test]
    fn install_refuses_a_tracked_symlink_and_leaves_its_target_alone() {
        let repo = repository();
        let outside = tempdir::Dir::new();
        fs::create_dir_all(outside.path().join("xenia-keep")).unwrap();
        fs::create_dir_all(repo.path().join(".agents")).unwrap();
        std::os::unix::fs::symlink(outside.path(), repo.path().join(".agents/skills")).unwrap();
        let error = install(repo.path(), &[]).unwrap_err();
        assert!(error.contains("symbolic link"), "{error}");
        assert!(outside.path().join("xenia-keep").exists());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn collect_does_not_read_through_a_linked_proposals_folder() {
        let repo = repository();
        install(repo.path(), &[]).unwrap();
        let outside = tempdir::Dir::new();
        fs::create_dir_all(outside.path().join("stolen")).unwrap();
        fs::write(
            outside.path().join("stolen/SKILL.md"),
            "---\nname: stolen\ndescription: x\n---\nsecret\n",
        )
        .unwrap();
        fs::remove_dir_all(repo.path().join(PROPOSALS_DIR)).unwrap();
        std::os::unix::fs::symlink(outside.path(), repo.path().join(PROPOSALS_DIR)).unwrap();
        let (found, problems) = collect(repo.path());
        assert!(found.is_empty());
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn retired_skills_stop_reaching_runs_and_can_be_revived() {
        let db = db();
        record(
            &db,
            &json!({"id":"j1","node_id":"n1","proposals":[proposal("release-build","v1",None)]}),
            1,
        )
        .unwrap();
        let id = list(&db).unwrap()["proposals"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let skill =
            decide(&db, &json!({"id":id,"decision":"approve"}), 2).unwrap()["skill_id"].clone();
        handle(
            &db,
            &Method::POST,
            "/api/skills/retire",
            &json!({"id":skill}),
            3,
        )
        .unwrap();
        assert_eq!(for_job(&db, "j2").unwrap(), json!([]));
        assert!(handle(
            &db,
            &Method::POST,
            "/api/skills/retire",
            &json!({"id":skill}),
            3
        )
        .is_err());
        record(
            &db,
            &json!({"id":"j2","node_id":"n1","proposals":[proposal("release-build","v2",None)]}),
            4,
        )
        .unwrap();
        let id = list(&db).unwrap()["proposals"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            decide(&db, &json!({"id":id,"decision":"approve"}), 5).unwrap()["version"],
            2
        );
    }

    #[test]
    fn approval_rechecks_edited_text() {
        let db = db();
        record(
            &db,
            &json!({"id":"j1","node_id":"n1","proposals":[proposal("release-build","v1",None)]}),
            1,
        )
        .unwrap();
        let id = list(&db).unwrap()["proposals"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(decide(
            &db,
            &json!({"id":id,"decision":"approve","body":"ghp_abcdefghijklmnopqrstuvwxyz0123"}),
            2
        )
        .is_err());
        assert!(decide(&db, &json!({"id":id,"decision":"maybe"}), 2).is_err());
    }

    #[test]
    fn only_xenia_written_prompts_get_the_paragraph() {
        let db = db();
        db.execute_batch("CREATE TABLE monti_links(job_id TEXT PRIMARY KEY, ticket_id TEXT NOT NULL, agent_id TEXT); INSERT INTO monti_links VALUES('j1','t1','agent'),('j2','t2',NULL);").unwrap();
        assert!(prompts_for(&db, "j1", false).unwrap());
        assert!(!prompts_for(&db, "j2", false).unwrap());
        assert!(!prompts_for(&db, "j3", false).unwrap());
        assert!(prompts_for(&db, "j3", true).unwrap());
        let text = prompt_section(&[json!({"name":"release-build"})]);
        assert!(text.contains("xenia-release-build") && text.contains("xenia-propose-skill"));
    }

    #[test]
    fn export_builds_a_prompt_with_the_unprefixed_skill() {
        let db = db();
        record(&db, &json!({"id":"j1","node_id":"n1","proposals":[proposal("release-build","## Procedure\nRun make",None)]}), 1).unwrap();
        let id = list(&db).unwrap()["proposals"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let skill =
            decide(&db, &json!({"id":id,"decision":"approve"}), 2).unwrap()["skill_id"].clone();
        let exported = export(&db, &json!({"id":skill})).unwrap();
        assert_eq!(exported["project_id"], "p");
        let prompt = exported["prompt"].as_str().unwrap();
        assert!(prompt.contains(".claude/skills/release-build/SKILL.md"));
        assert!(prompt.contains(".agents/skills/release-build/SKILL.md"));
        assert!(prompt.contains("---\nname: release-build\ndescription: \"Use when the release build fails\"\n---\n## Procedure\nRun make\n"));
        assert!(export(&db, &json!({"id":"missing"})).is_err());
    }

    fn repository() -> tempdir::Dir {
        let dir = tempdir::Dir::new();
        let run = |args: &[&str]| {
            assert!(Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .output()
                .unwrap()
                .status
                .success());
        };
        run(&["init", "-q"]);
        run(&[
            "-c",
            "user.email=x@example.com",
            "-c",
            "user.name=x",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ]);
        dir
    }

    mod tempdir {
        pub struct Dir(std::path::PathBuf);
        impl Dir {
            pub fn new() -> Self {
                let path =
                    std::env::temp_dir().join(format!("xenia-skills-{}", uuid::Uuid::new_v4()));
                std::fs::create_dir_all(&path).unwrap();
                Self(path)
            }
            pub fn path(&self) -> &std::path::Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn install_writes_both_runners_and_keeps_git_clean() {
        let repo = repository();
        let path = repo.path();
        fs::create_dir_all(path.join(".claude/skills/repo-own")).unwrap();
        fs::write(path.join(".claude/skills/repo-own/SKILL.md"), "mine").unwrap();
        fs::create_dir_all(path.join(".claude/skills/xenia-old")).unwrap();
        let skills = vec![
            json!({"name":"release-build","description":"Use when releasing","body":"## Procedure\nRun make","version":2}),
        ];
        install(path, &skills).unwrap();
        install(path, &skills).unwrap();
        for root in [".claude/skills", ".agents/skills"] {
            let document =
                fs::read_to_string(path.join(root).join("xenia-release-build/SKILL.md")).unwrap();
            assert!(document.starts_with(
                "---\nname: xenia-release-build\ndescription: \"Use when releasing\"\n---\n"
            ));
            assert!(document.contains("version 2"));
        }
        assert!(!path.join(".claude/skills/xenia-old").exists());
        let guide =
            fs::read_to_string(path.join(".agents/skills/xenia-propose-skill/SKILL.md")).unwrap();
        let (fields, _) = parse(&guide).unwrap();
        assert_eq!(fields["name"], "xenia-propose-skill");
        assert!(fields["description"]
            .as_str()
            .unwrap()
            .starts_with("Use before you finish"));
        assert!(path.join(".claude/skills/repo-own/SKILL.md").exists());
        let status = Command::new("git")
            .arg("-C")
            .arg(path)
            .args(["status", "--porcelain", "--untracked-files=all"])
            .output()
            .unwrap();
        let status = String::from_utf8_lossy(&status.stdout);
        assert_eq!(status.trim(), "?? .claude/skills/repo-own/SKILL.md");
        let exclude = fs::read_to_string(git_exclude_path(path).unwrap()).unwrap();
        assert_eq!(exclude.matches("/.xenia/").count(), 1);
    }

    #[test]
    fn collect_reports_new_and_edited_skills_but_not_unchanged_copies() {
        let repo = repository();
        let path = repo.path();
        let skills = vec![
            json!({"id":"s1","name":"release-build","description":"Use when releasing","body":"## Procedure\nRun make","version":2}),
            json!({"name":"untouched","description":"Use when idle","body":"Same","version":1}),
        ];
        install(path, &skills).unwrap();
        let proposals = path.join(PROPOSALS_DIR);
        // An edit of a learned skill, made by copying the installed file.
        let installed =
            fs::read_to_string(path.join(".claude/skills/xenia-release-build/SKILL.md")).unwrap();
        fs::create_dir_all(proposals.join("release-build")).unwrap();
        fs::write(
            proposals.join("release-build/SKILL.md"),
            installed.replace("Run make", "Run make release"),
        )
        .unwrap();
        // An unchanged copy is not a proposal.
        let untouched =
            fs::read_to_string(path.join(".agents/skills/xenia-untouched/SKILL.md")).unwrap();
        fs::create_dir_all(proposals.join("untouched")).unwrap();
        fs::write(proposals.join("untouched/SKILL.md"), untouched).unwrap();
        // A new skill, and a broken one.
        fs::create_dir_all(proposals.join("lint-fix")).unwrap();
        fs::write(proposals.join("lint-fix/SKILL.md"), "---\nname: lint-fix\ndescription: Use when lint fails\nreason: Saved an hour\n---\n## Procedure\nRun fmt\n").unwrap();
        fs::create_dir_all(proposals.join("broken")).unwrap();
        fs::write(proposals.join("broken/SKILL.md"), "no front matter").unwrap();
        let (found, problems) = collect(path);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0]["name"], "lint-fix");
        assert_eq!(found[0]["base_version"], Value::Null);
        assert_eq!(found[0]["reason"], "Saved an hour");
        assert_eq!(found[1]["name"], "release-build");
        assert_eq!(found[1]["base_version"], 2);
        assert_eq!(found[1]["base_skill_id"], "s1");
        assert_eq!(
            found[1]["body"].as_str().unwrap().trim_end(),
            "## Procedure\nRun make release"
        );
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("broken:"));
        // A follow-up run in the same worktree starts with no proposals.
        install(path, &skills).unwrap();
        assert!(collect(path).0.is_empty());
    }
}
