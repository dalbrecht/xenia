//! What a finished job changed on its branch, for review.
//!
//! The worker that ran the job owns its worktree, so it captures the diff when the run ends and
//! sends it through the durable outbox; the controller keeps the latest capture per job and serves
//! it to people, so a review still opens after the worker goes offline or cleans the worktree up.
use hyper::Method;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;

type Result<T> = std::result::Result<T, String>;

/// The largest patch kept, in bytes; a larger one is cut at a line and marked truncated.
pub const MAX_PATCH_BYTES: usize = 300_000;
/// The most files listed.
pub const MAX_FILES: usize = 2_000;

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS job_diffs(job_id TEXT PRIMARY KEY, base TEXT NOT NULL, head TEXT NOT NULL, files TEXT NOT NULL, patch TEXT NOT NULL, truncated INTEGER NOT NULL, captured INTEGER NOT NULL);",
    )
    .map_err(|e| e.to_string())
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{key} is required"))
}

/// Records a worker's capture. Only the worker that owns the job may report it, and a replayed
/// report overwrites the same row, so outbox retries are safe.
pub fn record(db: &Connection, v: &Value, at: i64) -> Result<Value> {
    let node = text(v, "node_id")?;
    let job = text(v, "id")?;
    let owner: Option<Option<String>> = db
        .query_row("SELECT node_id FROM jobs WHERE id=?1", [job], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    if owner.flatten().as_deref() != Some(node) {
        return Err("No job with this id belongs to this worker".into());
    }
    let files = v
        .get("files")
        .and_then(Value::as_array)
        .ok_or("files is required")?;
    if files.len() > MAX_FILES {
        return Err(format!("At most {MAX_FILES} files are kept"));
    }
    let patch = text(v, "patch")?;
    if patch.len() > MAX_PATCH_BYTES {
        return Err(format!("The patch must be at most {MAX_PATCH_BYTES} bytes"));
    }
    db.execute(
        "INSERT INTO job_diffs(job_id,base,head,files,patch,truncated,captured) VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(job_id) DO UPDATE SET base=excluded.base,head=excluded.head,files=excluded.files,patch=excluded.patch,truncated=excluded.truncated,captured=excluded.captured",
        params![
            job,
            text(v, "base")?,
            text(v, "head")?,
            Value::Array(files.clone()).to_string(),
            patch,
            v.get("truncated").and_then(Value::as_bool).unwrap_or(false),
            at
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(json!({"ok":true}))
}

/// `POST /api/diff {id}`: the job's diff, or `{"available":false}` with why.
pub fn handle(db: &Connection, method: &Method, path: &str, v: &Value) -> Result<Option<Value>> {
    if method != Method::POST || path != "/api/diff" {
        return Ok(None);
    }
    let job = text(v, "id")?;
    let state: Option<String> = db
        .query_row("SELECT state FROM jobs WHERE id=?1", [job], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(state) = state else {
        return Err("Unknown job".into());
    };
    let row = db
        .query_row(
            "SELECT base,head,files,patch,truncated,captured FROM job_diffs WHERE job_id=?1",
            [job],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, bool>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((base, head, files, patch, truncated, captured)) = row else {
        let reason = if matches!(state.as_str(), "queued" | "running" | "cancel_requested") {
            "The run is still working; its changes appear when it ends."
        } else {
            "This run's machine did not report its changes. Runs that ended before this Xenia version, or on an older worker, have none."
        };
        return Ok(Some(json!({"available":false,"reason":reason})));
    };
    let files: Value = serde_json::from_str(&files).map_err(|e| e.to_string())?;
    Ok(Some(json!({
        "available": true,
        "base": base,
        "head": head,
        "files": files,
        "patch": patch,
        "truncated": truncated,
        "captured": captured,
    })))
}

/// One changed file as `git diff --numstat` reports it; binary files have no line counts.
pub fn parse_numstat(text: &str) -> Vec<Value> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let added = parts.next()?;
            let removed = parts.next()?;
            let path = parts.next()?;
            let count = |n: &str| n.parse::<u64>().map(Value::from).unwrap_or(Value::Null);
            Some(json!({"path": path, "added": count(added), "removed": count(removed)}))
        })
        .take(MAX_FILES)
        .collect()
}

/// Cuts a patch to at most `limit` bytes at a line boundary; true when anything was cut.
pub fn cap_patch(patch: &str, limit: usize) -> (&str, bool) {
    if patch.len() <= limit {
        return (patch, false);
    }
    let mut end = limit;
    while !patch.is_char_boundary(end) {
        end -= 1;
    }
    let end = patch[..end].rfind('\n').map_or(0, |index| index + 1);
    (&patch[..end], true)
}

/// Captures what the worktree changed since it left the checkout's current commit: committed and
/// uncommitted changes to tracked files, plus the names of untracked files (their content is left
/// out; agents are told to commit).
pub fn capture(worktree: &Path, checkout: &Path, job: &str, node: &str) -> Result<Value> {
    let git = |dir: &Path, args: &[&str]| -> Result<String> {
        let mut command = Command::new("git");
        command.arg("-C").arg(crate::external_path(dir)).args(args);
        crate::scrub_xenia_env(&mut command);
        let out = command.output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let trunk = git(checkout, &["rev-parse", "HEAD"])?;
    let head = git(worktree, &["rev-parse", "HEAD"])?.trim().to_string();
    let base = git(worktree, &["merge-base", "HEAD", trunk.trim()])?
        .trim()
        .to_string();
    let mut files = parse_numstat(&git(worktree, &["diff", "--numstat", &base])?);
    // Untracked files are listed without content so a review still shows that they exist.
    let untracked = git(worktree, &["ls-files", "--others", "--exclude-standard"])?;
    files.extend(
        untracked
            .lines()
            .filter(|path| !path.is_empty())
            .map(|path| json!({"path": path, "added": null, "removed": null, "untracked": true})),
    );
    files.truncate(MAX_FILES);
    let patch = git(worktree, &["diff", &base])?;
    let (patch, truncated) = cap_patch(&patch, MAX_PATCH_BYTES);
    Ok(json!({
        "id": job,
        "node_id": node,
        "base": base,
        "head": head,
        "files": files,
        "patch": patch,
        "truncated": truncated,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE jobs(id TEXT PRIMARY KEY, node_id TEXT, state TEXT NOT NULL);",
        )
        .unwrap();
        setup(&db).unwrap();
        db.execute("INSERT INTO jobs VALUES('j1','n1','succeeded'),('j2','n1','running'),('j3',NULL,'failed')", [])
            .unwrap();
        db
    }

    fn report(patch: &str) -> Value {
        json!({"id":"j1","node_id":"n1","base":"b","head":"h","files":[{"path":"a.rs","added":1,"removed":0}],"patch":patch})
    }

    #[test]
    fn keeps_the_owning_workers_latest_capture_and_serves_it() {
        let db = db();
        record(&db, &report("old"), 10).unwrap();
        record(&db, &report("new"), 11).unwrap();
        let diff = handle(&db, &Method::POST, "/api/diff", &json!({"id":"j1"}))
            .unwrap()
            .unwrap();
        assert_eq!(diff["available"], true);
        assert_eq!(diff["patch"], "new");
        assert_eq!(diff["files"][0]["path"], "a.rs");
        assert_eq!(diff["truncated"], false);
        assert_eq!(diff["captured"], 11);
    }

    #[test]
    fn refuses_other_workers_oversized_patches_and_missing_fields() {
        let db = db();
        let mut other = report("x");
        other["node_id"] = json!("n2");
        assert!(record(&db, &other, 1).is_err_and(|e| e.contains("belongs")));
        let mut unowned = report("x");
        unowned["id"] = json!("j3");
        assert!(record(&db, &unowned, 1).is_err());
        let big = "x".repeat(MAX_PATCH_BYTES + 1);
        assert!(record(&db, &report(&big), 1).is_err_and(|e| e.contains("at most")));
        let mut no_files = report("x");
        no_files["files"] = json!(null);
        assert!(record(&db, &no_files, 1).is_err());
        let mut many = report("x");
        many["files"] = json!(vec![json!({}); MAX_FILES + 1]);
        assert!(record(&db, &many, 1).is_err());
    }

    #[test]
    fn says_why_a_diff_is_missing() {
        let db = db();
        let live = handle(&db, &Method::POST, "/api/diff", &json!({"id":"j2"}))
            .unwrap()
            .unwrap();
        assert_eq!(live["available"], false);
        assert!(live["reason"].as_str().unwrap().contains("still working"));
        let ended = handle(&db, &Method::POST, "/api/diff", &json!({"id":"j3"}))
            .unwrap()
            .unwrap();
        assert!(ended["reason"].as_str().unwrap().contains("did not report"));
        assert!(handle(&db, &Method::POST, "/api/diff", &json!({"id":"nope"})).is_err());
        assert!(handle(&db, &Method::GET, "/api/diff", &json!({}))
            .unwrap()
            .is_none());
        assert!(handle(&db, &Method::POST, "/api/other", &json!({}))
            .unwrap()
            .is_none());
    }

    #[test]
    fn reads_numstat_including_binary_files_and_paths_with_tabs() {
        let files = parse_numstat("3\t1\tsrc/a.rs\n-\t-\tlogo.png\n1\t0\tdir/with\ttab\nbad\n");
        assert_eq!(files.len(), 3);
        assert_eq!(files[0], json!({"path":"src/a.rs","added":3,"removed":1}));
        assert_eq!(
            files[1],
            json!({"path":"logo.png","added":null,"removed":null})
        );
        assert_eq!(files[2]["path"], "dir/with\ttab");
    }

    #[test]
    fn cuts_a_long_patch_at_a_line() {
        assert_eq!(cap_patch("short", 10), ("short", false));
        assert_eq!(cap_patch("one\ntwo\nthree\n", 10), ("one\ntwo\n", true));
        assert_eq!(cap_patch("éééé", 3), ("", true));
    }

    #[test]
    fn captures_committed_and_uncommitted_changes_since_the_fork_point() {
        let dir = std::env::temp_dir().join(format!("xenia-diff-{}", crate::id()));
        let checkout = dir.join("repo");
        let worktree = dir.join("wt");
        std::fs::create_dir_all(&checkout).unwrap();
        let git = |cwd: &Path, args: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(cwd)
                .args(["-c", "user.email=x@example.com", "-c", "user.name=x"])
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        git(&checkout, &["init", "-q", "-b", "main"]);
        std::fs::write(checkout.join("a.txt"), "one\n").unwrap();
        git(&checkout, &["add", "."]);
        git(&checkout, &["commit", "-qm", "base"]);
        git(
            &checkout,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "xenia/j1",
                worktree.to_str().unwrap(),
            ],
        );
        std::fs::write(worktree.join("a.txt"), "one\ntwo\n").unwrap();
        git(&worktree, &["commit", "-qam", "agent"]);
        std::fs::write(worktree.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(worktree.join("new.txt"), "draft\n").unwrap();
        // The checkout moves on after the worktree forked; that change is not the agent's.
        std::fs::write(checkout.join("b.txt"), "trunk\n").unwrap();
        git(&checkout, &["add", "."]);
        git(&checkout, &["commit", "-qm", "trunk"]);
        let diff = capture(&worktree, &checkout, "j1", "n1").unwrap();
        assert_eq!(
            diff["files"],
            json!([
                {"path":"a.txt","added":2,"removed":0},
                {"path":"new.txt","added":null,"removed":null,"untracked":true}
            ])
        );
        assert!(diff["patch"].as_str().unwrap().contains("+three"));
        assert_eq!(diff["truncated"], false);
        assert_ne!(diff["base"], diff["head"]);
        assert!(capture(&dir.join("missing"), &checkout, "j1", "n1").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
