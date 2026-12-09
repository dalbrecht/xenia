//! Node-initiated approval. The node chooses its credential; only its digest is
//! stored. Approval reserves an identity; authenticated polling activates it.
use crate::{component, digest, field, id, now, response, Db, HttpResponse};
use hyper::Method;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

pub fn setup(db: &Connection) -> Result<(), String> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS node_enrollments(id TEXT PRIMARY KEY,node_id TEXT NOT NULL,name TEXT NOT NULL,platform TEXT NOT NULL,proof TEXT NOT NULL UNIQUE,code TEXT NOT NULL,created INTEGER NOT NULL,expires INTEGER NOT NULL,state TEXT NOT NULL,owner TEXT NOT NULL); CREATE UNIQUE INDEX IF NOT EXISTS worker_credentials_digest ON worker_credentials(digest); CREATE INDEX IF NOT EXISTS node_enrollments_expiry ON node_enrollments(expires);").map_err(|e|e.to_string())
}
/// Codes are shown as eight uppercase hex characters; accept them typed in any
/// case, with spaces or a dash.
fn normalize_code(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_ascii_uppercase()
}
pub fn pending(db: &Connection, root: &str) -> Result<Value, String> {
    let mut stmt=db.prepare("SELECT id,node_id,name,platform,code,expires,state,created FROM node_enrollments WHERE expires>?1 AND owner=?2 AND state IN ('pending','approved') ORDER BY created,id LIMIT 32").map_err(|e|e.to_string())?;
    let rows=stmt.query_map(params![now(),digest(root)],|r|Ok(json!({"id":r.get::<_,String>(0)?,"node_id":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,"platform":r.get::<_,String>(3)?,"code":r.get::<_,String>(4)?,"expires":r.get::<_,i64>(5)?,"state":r.get::<_,String>(6)?,"created":r.get::<_,i64>(7)?}))).map_err(|e|e.to_string())?.collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())?;
    Ok(json!(rows))
}
fn clean_text(v: &Value, key: &str) -> Result<String, String> {
    let text = field(v, key)?;
    if text.len() > 80 || text.chars().any(|c| c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) {
        return Err(format!("Invalid {key}"));
    }
    Ok(text.to_owned())
}
pub fn handle(
    db: &Db,
    method: &Method,
    path: &str,
    body: &[u8],
    supplied: &str,
    root: &str,
    admin: bool,
) -> Result<Option<HttpResponse>, String> {
    if !path.starts_with("/api/node-pairing/") {
        return Ok(None);
    }
    if method != Method::POST {
        return Ok(Some(response(405, "Method not allowed", "text/plain")));
    }
    if matches!(path, "/api/node-pairing/list" | "/api/node-pairing/decide") && !admin {
        return Ok(Some(response(401, "Unauthorized", "text/plain")));
    }
    let result = (|| -> Result<Value, String> {
        let v: Value = serde_json::from_slice(body).map_err(|_| "Invalid JSON")?;
        let mut db = db.lock().map_err(|e| e.to_string())?;
        let tx = db.transaction().map_err(|e| e.to_string())?;
        let owner = digest(root);
        tx.execute(
            "DELETE FROM node_enrollments WHERE expires<=?1 OR owner<>?2",
            params![now(), owner],
        )
        .map_err(|e| e.to_string())?;
        let result = match path {
            "/api/node-pairing/request" => {
                let node = field(&v, "node_id")?;
                if !component(node) || node.len() > 128 {
                    return Err("Node ID must be a simple name".into());
                }
                let name = clean_text(&v, "name")?;
                let platform = clean_text(&v, "platform")?;
                let proof = field(&v, "proof")?;
                if proof.len() != 64
                    || !proof
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                {
                    return Err("Invalid credential digest".into());
                }
                let count: i64 = tx
                    .query_row("SELECT COUNT(*) FROM node_enrollments", [], |r| r.get(0))
                    .map_err(|e| e.to_string())?;
                if count >= 128 {
                    return Err(
                        "Pairing request limit reached; try again after requests expire".into(),
                    );
                }
                let active:i64=tx.query_row("SELECT COUNT(*) FROM node_enrollments WHERE state IN ('pending','approved')",[],|r|r.get(0)).map_err(|e|e.to_string())?;
                if active >= 32 {
                    return Err("Too many pending requests".into());
                }
                let occupied: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM worker_credentials WHERE node_id=?1 OR digest=?2)",
                        params![node, proof],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                if occupied {
                    return Err(
                        "Node ID already enrolled; choose a new ID or revoke the old credential"
                            .into(),
                    );
                }
                let request = id();
                let code = id().replace('-', "")[..8].to_uppercase();
                let expires = now() + 300;
                tx.execute(
                    "INSERT INTO node_enrollments VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'pending',?9)",
                    params![
                        request,
                        node,
                        name,
                        platform,
                        proof,
                        code,
                        now(),
                        expires,
                        owner
                    ],
                )
                .map_err(|e| e.to_string())?;
                json!({"id":request,"code":code,"expires":expires,"state":"pending","poll_seconds":3})
            }
            "/api/node-pairing/list" => pending(&tx, root)?,
            "/api/node-pairing/decide" => {
                let decision = field(&v, "decision")?;
                if !matches!(decision, "approved" | "rejected") {
                    return Err("Invalid decision".into());
                }
                let entered = normalize_code(v["code"].as_str().unwrap_or_default());
                // The operator may enter just the code shown on the worker; an
                // id, when given, must still agree with that code.
                let request = match v["id"].as_str() {
                    Some(id) => id.to_owned(),
                    None => tx
                        .query_row(
                            "SELECT id FROM node_enrollments WHERE code=?1 AND owner=?2 AND expires>?3 AND state='pending'",
                            params![entered, owner, now()],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(|e| e.to_string())?
                        .ok_or("No worker is waiting with that code. Check it, or run pairing again on the worker for a new code")?,
                };
                let row:Option<(String,String,String)>=tx.query_row("SELECT node_id,code,state FROM node_enrollments WHERE id=?1 AND owner=?2 AND expires>?3",params![request,owner,now()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|e|e.to_string())?;
                let (node, code, state) = row.ok_or("Request expired or unavailable")?;
                if entered != code {
                    return Err("Matching code required".into());
                }
                if state != "pending" {
                    return Err("Request already decided".into());
                }
                if decision == "approved" {
                    let occupied:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM worker_credentials WHERE node_id=?1) OR EXISTS(SELECT 1 FROM node_enrollments WHERE node_id=?1 AND state='approved' AND id<>?2)",params![node,request],|r|r.get(0)).map_err(|e|e.to_string())?;
                    if occupied {
                        return Err("Node ID already enrolled or reserved".into());
                    }
                }
                tx.execute(
                    "UPDATE node_enrollments SET state=?1 WHERE id=?2",
                    params![decision, request],
                )
                .map_err(|e| e.to_string())?;
                json!({"state":decision,"id":request,"node_id":node})
            }
            "/api/node-pairing/poll" | "/api/node-pairing/cancel" => {
                if supplied.len() != 64 {
                    return Err("Invalid request proof".into());
                }
                let request = field(&v, "id")?;
                let row:Option<(String,String,String)>=tx.query_row("SELECT node_id,state,proof FROM node_enrollments WHERE id=?1 AND proof=?2 AND owner=?3 AND expires>?4",params![request,digest(supplied),owner,now()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|e|e.to_string())?;
                let (node, mut state, proof) = row.ok_or("Request expired or unavailable")?;
                if path.ends_with("/cancel") {
                    if state == "completed" {
                        return Err("Already paired; revoke the worker in Nodes".into());
                    }
                    tx.execute(
                        "UPDATE node_enrollments SET state='cancelled' WHERE id=?1",
                        [request],
                    )
                    .map_err(|e| e.to_string())?;
                    state = "cancelled".into();
                } else if state == "approved" {
                    tx.execute(
                        "INSERT INTO worker_credentials(node_id,digest) VALUES(?1,?2)",
                        params![node, proof],
                    )
                    .map_err(|_| "Node ID already enrolled")?;
                    tx.execute(
                        "UPDATE node_enrollments SET state='completed' WHERE id=?1",
                        [request],
                    )
                    .map_err(|e| e.to_string())?;
                    state = "completed".into();
                } else if state == "completed" {
                    let current:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM worker_credentials WHERE node_id=?1 AND digest=?2)",params![node,proof],|r|r.get(0)).map_err(|e|e.to_string())?;
                    if !current {
                        return Err("Worker credential was revoked".into());
                    }
                }
                json!({"state":state,"node_id":node})
            }
            _ => return Err("Unknown node pairing endpoint".into()),
        };
        tx.commit().map_err(|e| e.to_string())?;
        Ok(result)
    })();
    let mut reply = match result {
        Ok(v) => response(200, v.to_string(), "application/json"),
        Err(e) => response(400, json!({"error":e}).to_string(), "application/json"),
    };
    reply.headers_mut().insert(
        hyper::header::CACHE_CONTROL,
        hyper::header::HeaderValue::from_static("no-store"),
    );
    Ok(Some(reply))
}
/// Where `xenia pair` keeps a headless worker's identity: `XENIA_WORKER_HOME`,
/// else `.xenia-worker` in the user's home directory.
pub fn worker_home() -> Option<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("XENIA_WORKER_HOME").filter(|p| !p.is_empty()) {
        return Some(dir.into());
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|p| !p.is_empty())
        .map(|h| std::path::Path::new(&h).join(".xenia-worker"))
}
/// worker.json's `policy` object, or null when there is none.
pub fn saved_policy() -> Result<Value, String> {
    Ok(saved_worker()?
        .map(|(_, v)| v["policy"].clone())
        .unwrap_or(Value::Null))
}
/// Rewrites worker.json's `policy` object, keeping the rest of the file.
pub fn save_policy(policy: Value) -> Result<std::path::PathBuf, String> {
    let home = worker_home().ok_or("Set HOME or XENIA_WORKER_HOME")?;
    let path = home.join("worker.json");
    let mut saved = saved_worker()?
        .map(|(_, v)| v)
        .unwrap_or_else(|| serde_json::json!({}));
    saved["policy"] = policy;
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    std::fs::write(&path, format!("{saved:#}\n"))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}
/// Records the Windows background service's stop file, the projects root and the effective
/// local policy in worker.json, keeping the rest of the file. Scheduled Tasks start the worker
/// without the environment a terminal has, so anything this process's environment sets
/// (XENIA_ALLOWED_PROJECTS, XENIA_ALLOW_*, XENIA_CAPACITY, XENIA_PROJECTS_ROOT) must be saved,
/// or the service would run with fewer limits than the foreground worker.
pub fn save_service_settings(stop_file: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let home = worker_home().ok_or("Set USERPROFILE or XENIA_WORKER_HOME")?;
    let path = home.join("worker.json");
    let saved = saved_worker()?
        .map(|(_, v)| v)
        .unwrap_or_else(|| serde_json::json!({}));
    let saved = service_settings(saved, stop_file, &|k| {
        std::env::var(k).ok().filter(|v| !v.is_empty())
    })?;
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    std::fs::write(&path, format!("{saved:#}\n"))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}
fn service_settings(
    mut saved: Value,
    stop_file: &std::path::Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Value, String> {
    if !saved.is_object() {
        saved = serde_json::json!({});
    }
    saved["policy"] = crate::policy::Policy::from_sources(env, &saved["policy"])?.to_saved();
    saved["stop_file"] = serde_json::json!(stop_file.display().to_string());
    if let Some(root) = env("XENIA_PROJECTS_ROOT") {
        saved["projects_root"] = serde_json::json!(root);
    }
    Ok(saved)
}
/// A path setting from worker.json (`stop_file`, `projects_root`), if there is one.
pub fn saved_worker_path(key: &str) -> Option<std::path::PathBuf> {
    saved_worker().ok().flatten().and_then(|(_, v)| {
        v[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(std::path::PathBuf::from)
    })
}
/// Hands a desktop app's pairing to the background worker service: writes `credential`
/// (owner-only) and `worker.json` in `home` for an app that already holds an approved token,
/// so the service runs as the same node without pairing again. The app's local permissions
/// become worker.json's `policy`, read through `Policy::from_sources` so they are checked
/// the same way. Refuses a home already paired as another node.
pub fn adopt(
    home: &std::path::Path,
    controller: &str,
    node: &str,
    name: &str,
    token: &str,
    database: Option<&std::path::Path>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<std::path::PathBuf, String> {
    let url = controller_origin(controller);
    crate::transport::validate(&url)?;
    if !component(node) || node.len() > 128 {
        return Err("Node ID must be a simple name (letters, digits, -, _ or .)".into());
    }
    let token = token.trim();
    if token.len() != 64 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("The app's worker credential is not valid; pair the app again first".into());
    }
    let path = home.join("worker.json");
    let mut saved = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .map_err(|e| format!("{}: {e}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    if !saved.is_object() {
        saved = json!({});
    }
    if let Some(other) = saved["node_id"].as_str().filter(|n| *n != node) {
        return Err(format!(
            "{} is already paired as {other}. Revoke {other} in Xenia Nodes and delete {} first, or keep using that worker",
            home.display(),
            home.display()
        ));
    }
    let policy = crate::policy::Policy::from_sources(env, &saved["policy"])?;
    private_dir(home)?;
    // Why: the app's database holds its durable outbox (results and reports not yet delivered);
    // the service must start from it, or those are stranded. A copy that already exists from an
    // earlier hand-over is kept, since the service may have queued more there since.
    if let Some(source) = database.filter(|d| d.exists()) {
        let target = home.join("worker.db");
        if !target.exists() {
            let db = rusqlite::Connection::open_with_flags(
                source,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .map_err(|e| format!("{}: {e}", source.display()))?;
            db.execute("VACUUM INTO ?1", [target.display().to_string()])
                .map_err(|e| {
                    format!("Copying {} to {}: {e}", source.display(), target.display())
                })?;
        }
    }
    let credential = home.join("credential");
    let staged = home.join(".credential.new");
    let _ = std::fs::remove_file(&staged);
    {
        use std::io::Write;
        let mut file = private_file(&staged).map_err(|e| format!("{}: {e}", staged.display()))?;
        file.write_all(token.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("{}: {e}", staged.display()))?;
    }
    std::fs::rename(&staged, &credential).map_err(|e| format!("{}: {e}", credential.display()))?;
    saved["controller"] = json!(url);
    saved["node_id"] = json!(node);
    saved["name"] = json!(if name.trim().is_empty() {
        node
    } else {
        name.trim()
    });
    saved["credential_file"] = json!(credential.display().to_string());
    saved["policy"] = policy.to_saved();
    std::fs::write(&path, format!("{saved:#}\n"))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}
fn saved_worker() -> Result<Option<(std::path::PathBuf, Value)>, String> {
    let Some(home) = worker_home() else {
        return Ok(None);
    };
    let path = home.join("worker.json");
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(|v| Some((home, v)))
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}
/// Accept `host`, `host:port` or a full origin; a bare host means HTTPS.
fn controller_origin(raw: &str) -> String {
    let raw = raw.trim().trim_end_matches('/');
    if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("https://{raw}")
    }
}
/// A node ID derived from the host name: lowercase, simple path component.
fn default_node_id(host: &str) -> String {
    let mut id = String::new();
    for c in host.trim().to_ascii_lowercase().chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            id.push(c);
        } else if !id.ends_with('-') && !id.is_empty() {
            id.push('-');
        }
    }
    let id = id.trim_end_matches('-');
    let id: String = id.chars().take(63).collect();
    if id.is_empty() {
        "worker".into()
    } else {
        id
    }
}
fn host_name() -> String {
    sysinfo::System::host_name()
        .ok()
        .map(|h| {
            h.chars()
                .filter(|c| !c.is_control())
                .take(80)
                .collect::<String>()
        })
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| "worker".into())
}
fn private_dir(path: &std::path::Path) -> Result<(), String> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(path)
        .map_err(|e| format!("{}: {e}", path.display()))
}
/// `xenia pair [SERVER] [--node-id ID] [--name NAME]`.
///
/// Headless (default): prints an eight-character code for the operator to enter
/// in Nodes, then saves the credential to an owner-only file and the controller
/// and node to `worker.json`, so `xenia worker` needs no configuration. Nothing
/// secret is printed.
///
/// Desktop apps set `XENIA_PAIR_OUTPUT=token`: stdout is then a private
/// JSON-lines channel whose final line contains the credential for the OS
/// secret store. Never pipe that mode to a log.
pub fn pair_cli() -> Result<(), String> {
    let mut args = std::env::args().skip(2);
    let (mut server, mut node, mut name) = (None, None, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--node-id" => node = Some(args.next().ok_or("--node-id needs a value")?),
            "--name" => name = Some(args.next().ok_or("--name needs a value")?),
            "-h" | "--help" => {
                println!("Usage: xenia pair [SERVER] [--node-id ID] [--name NAME]\nSERVER is the controller's HTTPS address, e.g. controller.example.ts.net:8443");
                return Ok(());
            }
            a if a.starts_with('-') => return Err(format!("Unknown option {a}")),
            a if server.is_none() => server = Some(a.to_owned()),
            a => return Err(format!("Unexpected argument {a}")),
        }
    }
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let url = controller_origin(
        &server
            .or_else(|| env("XENIA_CONTROLLER"))
            .ok_or("Usage: xenia pair SERVER (the controller's HTTPS address)")?,
    );
    crate::transport::validate(&url)?;
    let host = host_name();
    let node = node
        .or_else(|| env("XENIA_NODE_ID"))
        .unwrap_or_else(|| default_node_id(&host));
    if !component(&node) || node.len() > 128 {
        return Err("Node ID must be a simple name (letters, digits, -, _ or .)".into());
    }
    let name = name.or_else(|| env("XENIA_NODE_NAME")).unwrap_or(host);
    if env("XENIA_PAIR_OUTPUT").as_deref() == Some("token") {
        return pair(&url, &node, &name, None);
    }
    let home = worker_home().ok_or("Set XENIA_WORKER_HOME to a private directory")?;
    // A worker.json holding only local policy (`xenia worker allow` before pairing) is not a pairing.
    let existing = saved_worker()?.map(|(_, v)| v);
    if let Some(saved) = existing.as_ref().filter(|v| v.get("node_id").is_some()) {
        return Err(format!(
            "This computer is already paired with {} as {}. Start it with `xenia worker`. To pair again, revoke {} in Xenia Nodes, then delete {}.",
            saved["controller"].as_str().unwrap_or("?"),
            saved["node_id"].as_str().unwrap_or("?"),
            saved["node_id"].as_str().unwrap_or("?"),
            home.display()
        ));
    }
    private_dir(&home)?;
    let path = std::env::var_os("XENIA_CREDENTIAL_FILE")
        .filter(|p| !p.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join("credential"));
    // Reserve the file before asking for approval, so an approved credential is
    // never lost to a path that turns out to be unwritable or already in use.
    let reserved = private_file(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            format!(
                "Credential file {} already exists; start the worker with it, or revoke that node in Nodes and remove the file before pairing again",
                path.display()
            )
        } else {
            format!("Credential file {}: {e}", path.display())
        }
    })?;
    let result = pair(&url, &node, &name, Some((&path, reserved))).and_then(|()| {
        let mut saved = json!({"controller":url,"node_id":node,"name":name,"credential_file":path.display().to_string()});
        if let Some(policy) = existing.as_ref().map(|v| v["policy"].clone()).filter(|p| !p.is_null()) {
            saved["policy"] = policy;
        }
        std::fs::write(home.join("worker.json"), format!("{saved:#}\n"))
            .map_err(|e| format!("Approved, but saving {} failed ({e}); revoke {node} in Nodes and pair again", home.join("worker.json").display()))
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&path);
        return result;
    }
    println!("Paired as {node}. Start this worker with:\n\n    xenia worker\n");
    result
}
fn private_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}
/// A worker's controller, identity and credential. Environment variables win;
/// otherwise the values saved by `xenia pair` are used.
pub struct WorkerIdentity {
    pub token: String,
    pub url: String,
    pub node: String,
    pub name: String,
    pub database: Option<std::path::PathBuf>,
}
pub fn worker_identity() -> Result<WorkerIdentity, String> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let saved = saved_worker()?;
    let from_saved = |k: &str| {
        saved
            .as_ref()
            .and_then(|(_, v)| v[k].as_str().map(str::to_owned))
    };
    let not_paired = "Not paired: run `xenia pair SERVER` first, or set XENIA_CONTROLLER, XENIA_NODE_ID and XENIA_WORKER_TOKEN";
    let url = env("XENIA_CONTROLLER")
        .or_else(|| from_saved("controller"))
        .ok_or(not_paired)?;
    let node = env("XENIA_NODE_ID")
        .or_else(|| from_saved("node_id"))
        .ok_or(not_paired)?;
    let name = env("XENIA_NODE_NAME")
        .or_else(|| from_saved("name"))
        .unwrap_or_else(|| node.clone());
    let token = match env("XENIA_WORKER_TOKEN") {
        Some(token) => token,
        None => {
            let path = env("XENIA_CREDENTIAL_FILE")
                .or_else(|| from_saved("credential_file"))
                .ok_or(not_paired)?;
            read_credential(std::path::Path::new(&path))?
        }
    };
    let database = saved.map(|(home, _)| home.join("worker.db"));
    Ok(WorkerIdentity {
        token,
        url,
        node,
        name,
        database,
    })
}
fn read_credential(path: &std::path::Path) -> Result<String, String> {
    let metadata =
        std::fs::metadata(path).map_err(|e| format!("Credential file {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(format!(
                "Credential file {} is readable by other users; run chmod 600 on it",
                path.display()
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = metadata;
    let token = std::fs::read_to_string(path)
        .map_err(|e| format!("Credential file {}: {e}", path.display()))?
        .trim()
        .to_owned();
    if token.len() != 64 {
        return Err(format!(
            "Credential file {} does not hold a credential; pairing may not have finished. Remove it and run `xenia pair` again",
            path.display()
        ));
    }
    Ok(token)
}
fn pair(
    url: &str,
    node: &str,
    name: &str,
    file: Option<(&std::path::Path, std::fs::File)>,
) -> Result<(), String> {
    use std::io::Write;
    let secret = digest(&format!("{}{}{}", id(), id(), id()));
    let request = crate::post(
        url,
        "",
        "/api/node-pairing/request",
        json!({"node_id":node,"name":name,"platform":std::env::consts::OS,"proof":digest(&secret)}),
    )?;
    if file.is_some() {
        println!(
            "Pairing this computer with {url} as {node}.\n\n    Code: {}\n\nIn Xenia, open Nodes and approve this computer under Connect a worker\n(check that the code there matches).\nWaiting for approval (the code expires in 5 minutes)…",
            request["code"].as_str().unwrap_or("?")
        );
    } else {
        println!("{request}");
    }
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let request_id = field(&request, "id")?;
    loop {
        if crate::now() >= request["expires"].as_i64().unwrap_or(0) {
            return Err("Pairing code expired; run `xenia pair` again for a new code".into());
        }
        if std::env::var_os("XENIA_PAIR_STOP_FILE")
            .is_some_and(|p| std::path::Path::new(&p).exists())
        {
            let _ = crate::post(
                url,
                &secret,
                "/api/node-pairing/cancel",
                json!({"id":request_id}),
            );
            return Err("Pairing cancelled".into());
        }
        std::thread::sleep(std::time::Duration::from_secs(3));
        let reply = match crate::post(
            url,
            &secret,
            "/api/node-pairing/poll",
            json!({"id":request_id}),
        ) {
            Ok(v) => v,
            Err(_) => continue,
        };
        match reply["state"].as_str() {
            Some("completed") => {
                let Some((path, mut handle)) = file else {
                    println!(
                        "{}",
                        json!({"state":"completed","node_id":node,"token":secret})
                    );
                    return Ok(());
                };
                return handle
                    .write_all(format!("{secret}\n").as_bytes())
                    .and_then(|_| handle.sync_all())
                    .map_err(|e| {
                        format!(
                            "Approved, but writing {} failed ({e}); revoke node {node} in Nodes and pair again",
                            path.display()
                        )
                    });
            }
            Some("rejected" | "cancelled") => return Err("Pairing rejected or cancelled".into()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn service_settings_keep_the_terminals_limits_for_the_scheduled_worker() {
        let saved = json!({"node_id": "pc", "policy": {"allow_codex": true, "max_workers": 3}});
        let env = |k: &str| match k {
            "XENIA_ALLOWED_PROJECTS" => Some("monti".to_owned()),
            "XENIA_ALLOW_CODEX" => Some("0".to_owned()),
            "XENIA_PROJECTS_ROOT" => Some(r"D:\code".to_owned()),
            _ => None,
        };
        let out = service_settings(saved, std::path::Path::new("stop"), &env).unwrap();
        assert_eq!(out["node_id"], "pc");
        assert_eq!(out["policy"]["allowed_projects"], json!(["monti"]));
        assert_eq!(out["policy"]["allow_codex"], false);
        assert_eq!(out["policy"]["max_workers"], 3);
        assert_eq!(out["stop_file"], "stop");
        assert_eq!(out["projects_root"], r"D:\code");
        let bad = |k: &str| (k == "XENIA_ALLOW_CODEX").then(|| "yes".to_owned());
        assert!(service_settings(json!({}), std::path::Path::new("stop"), &bad).is_err());
    }
    use super::*;

    fn adopt_home() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("xa-{}", uuid::Uuid::new_v4().simple()))
    }

    #[test]
    fn adopt_saves_the_apps_pairing_and_permissions_for_the_service() {
        let home = adopt_home();
        let token = "a".repeat(64);
        let env = |k: &str| match k {
            "XENIA_ALLOWED_PROJECTS" => Some("monti, xenia".to_owned()),
            "XENIA_ALLOW_CODEX" => Some("0".to_owned()),
            "XENIA_ALLOW_PROJECT_CHECKOUT" => Some("1".to_owned()),
            "XENIA_CAPACITY" => Some("2".to_owned()),
            _ => None,
        };
        let path = adopt(
            &home,
            "hub.example.ts.net:8443",
            "mini",
            "Mac mini",
            &token,
            None,
            &env,
        )
        .unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(saved["controller"], "https://hub.example.ts.net:8443");
        assert_eq!(saved["node_id"], "mini");
        assert_eq!(saved["name"], "Mac mini");
        assert_eq!(
            saved["policy"]["allowed_projects"],
            json!(["monti", "xenia"])
        );
        assert_eq!(saved["policy"]["allow_codex"], false);
        assert_eq!(saved["policy"]["allow_claude"], true);
        assert_eq!(saved["policy"]["allow_project_checkout"], true);
        assert_eq!(saved["policy"]["max_workers"], 2);
        let credential = home.join("credential");
        assert_eq!(read_credential(&credential).unwrap(), token);
        // Adopting again as the same node replaces the credential; another node is refused.
        let newer = "b".repeat(64);
        adopt(
            &home,
            "https://hub.example.ts.net:8443",
            "mini",
            "",
            &newer,
            None,
            &|_| None,
        )
        .unwrap();
        assert_eq!(read_credential(&credential).unwrap(), newer);
        let saved: Value =
            serde_json::from_slice(&std::fs::read(home.join("worker.json")).unwrap()).unwrap();
        assert_eq!(saved["name"], "mini");
        assert_eq!(
            saved["policy"]["max_workers"], 2,
            "saved permissions are kept"
        );
        let other = adopt(
            &home,
            "hub.example.ts.net",
            "book",
            "",
            &newer,
            None,
            &|_| None,
        )
        .unwrap_err();
        assert!(other.contains("already paired as mini"), "{other}");
    }

    #[test]
    fn adopt_carries_the_apps_undelivered_reports_over() {
        let home = adopt_home();
        let app = adopt_home();
        std::fs::create_dir_all(&app).unwrap();
        let source = app.join("worker.db");
        {
            let db = rusqlite::Connection::open(&source).unwrap();
            db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE outbox(body TEXT); INSERT INTO outbox VALUES('pending result');")
                .unwrap();
            let token = "c".repeat(64);
            // Copied while the WAL still holds the row: VACUUM INTO reads through it.
            adopt(
                &home,
                "hub.example.ts.net",
                "mini",
                "",
                &token,
                Some(&source),
                &|_| None,
            )
            .unwrap();
        }
        let copied = rusqlite::Connection::open(home.join("worker.db")).unwrap();
        let body: String = copied
            .query_row("SELECT body FROM outbox", [], |r| r.get(0))
            .unwrap();
        assert_eq!(body, "pending result");
        // A second hand-over keeps the service's own copy.
        copied
            .execute("INSERT INTO outbox VALUES('queued by the service')", [])
            .unwrap();
        drop(copied);
        adopt(
            &home,
            "hub.example.ts.net",
            "mini",
            "",
            &"c".repeat(64),
            Some(&source),
            &|_| None,
        )
        .unwrap();
        let rows: i64 = rusqlite::Connection::open(home.join("worker.db"))
            .unwrap()
            .query_row("SELECT COUNT(*) FROM outbox", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 2);
        // No database (or a missing one) is fine.
        adopt(
            &adopt_home(),
            "hub.example.ts.net",
            "mini",
            "",
            &"c".repeat(64),
            Some(&app.join("missing.db")),
            &|_| None,
        )
        .unwrap();
    }

    #[test]
    fn adopt_refuses_bad_input() {
        let home = adopt_home();
        let token = "a".repeat(64);
        for (controller, node, token, needle) in [
            ("http://hub.example.ts.net", "mini", token.as_str(), "HTTPS"),
            ("hub.example.ts.net", "../x", token.as_str(), "Node ID"),
            ("hub.example.ts.net", "mini", "short", "pair the app again"),
        ] {
            let error = adopt(&home, controller, node, "", token, None, &|_| None).unwrap_err();
            assert!(error.contains(needle), "{error}");
        }
        let bad_policy = |k: &str| (k == "XENIA_CAPACITY").then(|| "0".to_owned());
        assert!(adopt(
            &home,
            "hub.example.ts.net",
            "mini",
            "",
            &token,
            None,
            &bad_policy
        )
        .is_err());
        assert!(!home.join("credential").exists());
    }

    #[test]
    fn controller_origin_defaults_to_https() {
        assert_eq!(
            controller_origin("mac.example.ts.net:8443/"),
            "https://mac.example.ts.net:8443"
        );
        assert_eq!(
            controller_origin(" http://127.0.0.1:8080 "),
            "http://127.0.0.1:8080"
        );
    }

    #[test]
    fn default_node_id_is_a_simple_lowercase_name() {
        assert_eq!(
            default_node_id("Don's Mac mini.local"),
            "don-s-mac-mini-local"
        );
        assert_eq!(default_node_id("--"), "worker");
        assert!(component(&default_node_id(&"x".repeat(200))));
        assert_eq!(default_node_id(&"x".repeat(200)).len(), 63);
    }

    #[test]
    fn decision_codes_ignore_case_spaces_and_dashes() {
        assert_eq!(normalize_code(" 7f3a-9c21 "), "7F3A9C21");
    }
}
