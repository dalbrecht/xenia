//! Host metrics: workers sample their machine, the controller keeps one hour per node.
//! Metrics are secondary to the heartbeat, so a bad sample is reported back to the
//! worker instead of failing the heartbeat that carries it.
use hyper::Method;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

/// How long the controller keeps samples for each node.
pub const RETENTION_SECONDS: i64 = 3600;
/// Samples closer together than this are dropped, which bounds rows per node.
pub const MIN_SPACING_SECONDS: i64 = 15;
/// How often a worker takes a sample.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(30);

type Result<T> = std::result::Result<T, String>;

/// One validated host sample.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub cpu_percent: f64,
    pub load1: Option<f64>,
    pub memory_used_bytes: u64,
    pub memory_total_bytes: u64,
    pub disk_free_bytes: u64,
    pub disk_total_bytes: u64,
}

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS node_metrics(node_id TEXT NOT NULL, at INTEGER NOT NULL, cpu_percent REAL NOT NULL, load1 REAL, memory_used INTEGER NOT NULL, memory_total INTEGER NOT NULL, disk_free INTEGER NOT NULL, disk_total INTEGER NOT NULL); CREATE INDEX IF NOT EXISTS node_metrics_node_at ON node_metrics(node_id,at);")
        .map_err(|e| e.to_string())
}

fn bytes(v: &Value, key: &str) -> Result<u64> {
    v.get(key)
        .and_then(Value::as_u64)
        .filter(|n| i64::try_from(*n).is_ok())
        .ok_or_else(|| format!("metrics.{key} must be a whole number of bytes"))
}

/// Checks a worker-reported sample; the error names the field to fix.
pub fn validate(v: &Value) -> Result<Sample> {
    if !v.is_object() {
        return Err("metrics must be an object".into());
    }
    let cpu_percent = v
        .get("cpu_percent")
        .and_then(Value::as_f64)
        .filter(|c| (0.0..=100.0).contains(c))
        .ok_or("metrics.cpu_percent must be 0–100")?;
    let load1 = match v.get("load1") {
        None | Some(Value::Null) => None,
        Some(l) => Some(
            l.as_f64()
                .filter(|l| l.is_finite() && (0.0..=100_000.0).contains(l))
                .ok_or("metrics.load1 must be a non-negative number")?,
        ),
    };
    let sample = Sample {
        cpu_percent,
        load1,
        memory_used_bytes: bytes(v, "memory_used_bytes")?,
        memory_total_bytes: bytes(v, "memory_total_bytes")?,
        disk_free_bytes: bytes(v, "disk_free_bytes")?,
        disk_total_bytes: bytes(v, "disk_total_bytes")?,
    };
    if sample.memory_used_bytes > sample.memory_total_bytes {
        return Err("metrics.memory_used_bytes exceeds memory_total_bytes".into());
    }
    if sample.disk_free_bytes > sample.disk_total_bytes {
        return Err("metrics.disk_free_bytes exceeds disk_total_bytes".into());
    }
    Ok(sample)
}

/// Stores a sample unless one arrived within [`MIN_SPACING_SECONDS`], and prunes
/// this node's samples older than [`RETENTION_SECONDS`]. Returns whether it was kept.
pub fn record(db: &Connection, node: &str, sample: &Sample, at: i64) -> Result<bool> {
    let sql = |e: rusqlite::Error| e.to_string();
    db.execute(
        "DELETE FROM node_metrics WHERE node_id=?1 AND at<?2",
        params![node, at - RETENTION_SECONDS],
    )
    .map_err(sql)?;
    let recent: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM node_metrics WHERE node_id=?1 AND at>?2 AND at<=?3)",
            params![node, at - MIN_SPACING_SECONDS, at],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if recent {
        return Ok(false);
    }
    db.execute(
        "INSERT INTO node_metrics(node_id,at,cpu_percent,load1,memory_used,memory_total,disk_free,disk_total) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            node,
            at,
            sample.cpu_percent,
            sample.load1,
            sample.memory_used_bytes as i64,
            sample.memory_total_bytes as i64,
            sample.disk_free_bytes as i64,
            sample.disk_total_bytes as i64
        ],
    )
    .map_err(sql)?;
    Ok(true)
}

/// Handles the heartbeat's optional `metrics` field. Returns the reason a sample was
/// rejected, for the heartbeat response, without failing the heartbeat itself.
pub fn accept_from_heartbeat(
    db: &Connection,
    node: &str,
    heartbeat: &Value,
    at: i64,
) -> Option<String> {
    let reported = heartbeat.get("metrics").filter(|m| !m.is_null())?;
    validate(reported)
        .and_then(|s| record(db, node, &s, at))
        .err()
}

/// `GET /api/node-metrics`: every node's samples from the last hour, oldest first.
pub fn handle(db: &Connection, method: &Method, path: &str, at: i64) -> Result<Option<Value>> {
    if !(method == Method::GET && path == "/api/node-metrics") {
        return Ok(None);
    }
    let sql = |e: rusqlite::Error| e.to_string();
    let mut statement = db
        .prepare("SELECT node_id,at,cpu_percent,load1,memory_used,memory_total,disk_free,disk_total FROM node_metrics WHERE at>=?1 ORDER BY node_id,at")
        .map_err(sql)?;
    let rows = statement
        .query_map([at - RETENTION_SECONDS], |r| {
            Ok((
                r.get::<_, String>(0)?,
                json!({"at":r.get::<_,i64>(1)?,"cpu_percent":r.get::<_,f64>(2)?,"load1":r.get::<_,Option<f64>>(3)?,"memory_used_bytes":r.get::<_,i64>(4)?,"memory_total_bytes":r.get::<_,i64>(5)?,"disk_free_bytes":r.get::<_,i64>(6)?,"disk_total_bytes":r.get::<_,i64>(7)?}),
            ))
        })
        .map_err(sql)?;
    let mut nodes: Vec<Value> = Vec::new();
    for row in rows {
        let (node, sample) = row.map_err(sql)?;
        match nodes.last_mut() {
            Some(last) if last["node_id"] == node => {
                last["samples"].as_array_mut().unwrap().push(sample)
            }
            _ => nodes.push(json!({"node_id":node,"samples":[sample]})),
        }
    }
    Ok(Some(
        json!({"nodes":nodes,"retention_seconds":RETENTION_SECONDS,"now":at}),
    ))
}

/// Picks the disk holding `root`: the mounted disk with the longest matching mount point.
pub fn disk_for<'a, I>(root: &Path, disks: I) -> Option<(u64, u64)>
where
    I: IntoIterator<Item = (&'a Path, u64, u64)>,
{
    disks
        .into_iter()
        .filter(|(mount, _, _)| root.starts_with(mount))
        .max_by_key(|(mount, _, _)| mount.as_os_str().len())
        .map(|(_, free, total)| (free, total))
}

/// The newest sample, filled by a background thread so that sampling (which can take
/// seconds on Windows) never delays a heartbeat. Each sample is sent at most once.
#[derive(Clone, Default)]
pub struct Latest(std::sync::Arc<std::sync::Mutex<Option<Value>>>);

impl Latest {
    /// Removes and returns the waiting sample, if any.
    pub fn take(&self) -> Option<Value> {
        self.0.lock().ok().and_then(|mut slot| slot.take())
    }

    fn put(&self, sample: Value) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = Some(sample);
        }
    }
}

/// Starts sampling `root`'s host every [`SAMPLE_INTERVAL`] on its own thread.
pub fn spawn(root: &Path) -> Latest {
    let latest = Latest::default();
    let (shared, root) = (latest.clone(), root.to_path_buf());
    std::thread::spawn(move || {
        let mut sampler = Sampler::new(&root);
        loop {
            if let Some(sample) = sampler.due() {
                shared.put(sample);
            }
            std::thread::sleep(SAMPLE_INTERVAL);
        }
    });
    latest
}

/// Worker-side sampler; takes at most one sample per [`SAMPLE_INTERVAL`].
pub struct Sampler {
    system: Option<sysinfo::System>,
    root: std::path::PathBuf,
    last: Option<Instant>,
}

impl Sampler {
    pub fn new(root: &Path) -> Self {
        let system = match sysinfo::System::new() {
            Ok(mut system) => {
                // CPU usage is a difference between two refreshes, so prime it now.
                system.refresh_cpu_usage();
                Some(system)
            }
            Err(error) => {
                eprintln!("Host metrics unavailable: {error}");
                None
            }
        };
        Sampler {
            system,
            root: root.to_path_buf(),
            last: None,
        }
    }

    /// Returns a sample for the heartbeat when one is due, otherwise `None`.
    pub fn due(&mut self) -> Option<Value> {
        if self.last.is_some_and(|t| t.elapsed() < SAMPLE_INTERVAL) {
            return None;
        }
        let system = self.system.as_mut()?;
        self.last = Some(Instant::now());
        system.refresh_cpu_usage();
        system.refresh_memory();
        let disks = match sysinfo::Disks::new_with_refreshed_list() {
            Ok(disks) => disks,
            Err(error) => {
                eprintln!("Disk metrics unavailable: {error}");
                return None;
            }
        };
        let root = self
            .root
            .canonicalize()
            .unwrap_or_else(|_| self.root.clone());
        let (disk_free, disk_total) = disk_for(
            &root,
            disks
                .iter()
                .map(|d| (d.mount_point(), d.available_space(), d.total_space())),
        )?;
        Some(json!({
            "cpu_percent": f64::from(system.global_cpu_usage()).clamp(0.0, 100.0),
            "load1": sysinfo::System::load_average().ok().map(|l| l.one),
            "memory_used_bytes": system.used_memory().min(system.total_memory()),
            "memory_total_bytes": system.total_memory(),
            "disk_free_bytes": disk_free.min(disk_total),
            "disk_total_bytes": disk_total,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        setup(&db).unwrap();
        db
    }

    fn reported() -> Value {
        json!({"cpu_percent":42.5,"load1":1.25,"memory_used_bytes":8,"memory_total_bytes":16,"disk_free_bytes":100,"disk_total_bytes":500})
    }

    #[test]
    fn should_accept_a_complete_sample() {
        let s = validate(&reported()).unwrap();
        assert_eq!(s.cpu_percent, 42.5);
        assert_eq!(s.load1, Some(1.25));
        assert_eq!(s.disk_total_bytes, 500);
    }

    #[test]
    fn should_accept_a_missing_load_average() {
        let mut v = reported();
        v["load1"] = Value::Null;
        assert_eq!(validate(&v).unwrap().load1, None);
        v.as_object_mut().unwrap().remove("load1");
        assert_eq!(validate(&v).unwrap().load1, None);
    }

    #[test]
    fn should_name_the_field_when_a_sample_is_invalid() {
        for (key, bad, expected) in [
            ("cpu_percent", json!(101), "cpu_percent"),
            ("cpu_percent", json!("high"), "cpu_percent"),
            ("load1", json!(-1), "load1"),
            ("memory_total_bytes", json!(-5), "memory_total_bytes"),
            ("disk_free_bytes", json!(u64::MAX), "disk_free_bytes"),
            ("memory_used_bytes", json!(17), "memory_used_bytes exceeds"),
            ("disk_free_bytes", json!(501), "disk_free_bytes exceeds"),
        ] {
            let mut v = reported();
            v[key] = bad;
            let error = validate(&v).unwrap_err();
            assert!(error.contains(expected), "{key}: {error}");
        }
        assert!(validate(&json!([1])).is_err());
    }

    #[test]
    fn should_space_samples_and_prune_after_an_hour() {
        let db = db();
        let s = validate(&reported()).unwrap();
        assert!(record(&db, "a", &s, 1000).unwrap());
        assert!(!record(&db, "a", &s, 1010).unwrap());
        assert!(record(&db, "b", &s, 1010).unwrap());
        assert!(record(&db, "a", &s, 1015).unwrap());
        assert!(record(&db, "a", &s, 1000 + RETENTION_SECONDS + 1).unwrap());
        let count: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM node_metrics WHERE node_id='a'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn should_report_rejected_metrics_without_failing() {
        let db = db();
        assert_eq!(accept_from_heartbeat(&db, "a", &json!({}), 10), None);
        assert_eq!(
            accept_from_heartbeat(&db, "a", &json!({"metrics":null}), 10),
            None
        );
        assert_eq!(
            accept_from_heartbeat(&db, "a", &json!({"metrics":reported()}), 10),
            None
        );
        let error = accept_from_heartbeat(&db, "a", &json!({"metrics":{"cpu_percent":-1}}), 40);
        assert!(error.unwrap().contains("cpu_percent"));
    }

    #[test]
    fn should_list_recent_samples_grouped_by_node() {
        let db = db();
        let s = validate(&reported()).unwrap();
        record(&db, "b", &s, 100).unwrap();
        record(&db, "a", &s, 100).unwrap();
        record(&db, "a", &s, 200).unwrap();
        assert!(handle(&db, &Method::POST, "/api/node-metrics", 300)
            .unwrap()
            .is_none());
        assert!(handle(&db, &Method::GET, "/api/state", 300)
            .unwrap()
            .is_none());
        let out = handle(&db, &Method::GET, "/api/node-metrics", 300)
            .unwrap()
            .unwrap();
        assert_eq!(out["retention_seconds"], RETENTION_SECONDS);
        let nodes = out["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0]["node_id"], "a");
        assert_eq!(nodes[0]["samples"].as_array().unwrap().len(), 2);
        assert_eq!(nodes[0]["samples"][1]["at"], 200);
        assert_eq!(nodes[0]["samples"][0]["memory_total_bytes"], 16);
        let later = handle(
            &db,
            &Method::GET,
            "/api/node-metrics",
            150 + RETENTION_SECONDS,
        )
        .unwrap()
        .unwrap();
        assert_eq!(later["nodes"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn should_pick_the_deepest_mount_holding_the_root() {
        let disks = [
            (Path::new("/"), 1, 10),
            (Path::new("/Users"), 2, 20),
            (Path::new("/Volumes/Other"), 3, 30),
        ];
        assert_eq!(
            disk_for(Path::new("/Users/don/projects"), disks),
            Some((2, 20))
        );
        assert_eq!(disk_for(Path::new("/opt"), disks), Some((1, 10)));
        assert_eq!(
            disk_for(Path::new("relative"), [(Path::new("/"), 1, 1)]),
            None
        );
    }

    #[test]
    fn should_hand_each_background_sample_over_once() {
        let latest = Latest::default();
        assert!(latest.take().is_none());
        latest.put(json!({"cpu_percent": 1}));
        assert_eq!(latest.take(), Some(json!({"cpu_percent": 1})));
        assert!(latest.take().is_none());
    }

    #[test]
    fn should_sample_in_the_background() {
        let latest = spawn(Path::new("/"));
        let deadline = Instant::now() + Duration::from_secs(20);
        // Why: a host without a disk mounted at "/" (Windows) yields no sample; that is allowed.
        while cfg!(unix) && Instant::now() < deadline {
            if let Some(sample) = latest.take() {
                validate(&sample).unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn should_sample_this_host_once_per_interval() {
        let mut sampler = Sampler::new(Path::new("/"));
        let first = sampler.due();
        if let Some(sample) = first {
            validate(&sample).unwrap();
        }
        assert!(sampler.due().is_none());
    }
}
