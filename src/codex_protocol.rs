//! Codex app-server protocol state machine. Process I/O and controller transport
//! are intentionally kept outside this module so neither the CLI nor protocol
//! messages ever receive the worker credential.
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
};

/// Opt-in on a worker: Codex runs may use the network inside the workspace-write sandbox, for
/// projects whose tests bind to localhost.
pub const NETWORK_ENV: &str = "XENIA_CODEX_NETWORK";

/// Whether this worker lets Codex runs use the network (`XENIA_CODEX_NETWORK=1`).
pub fn network_allowed() -> bool {
    std::env::var(NETWORK_ENV).as_deref() == Ok("1")
}

/// The git directories a job's worktree writes to when it commits that lie outside the
/// worktree: a linked worktree's own git dir (`<checkout>/.git/worktrees/<job>`) and the
/// checkout's common git dir (objects and refs). Codex's workspace-write sandbox must be able to
/// write them, or every `git add` and `git commit` waits for an approval (xenia#42). Empty when
/// `cwd` is not in a git repository or git is unavailable.
pub fn git_writable_roots(cwd: &Path) -> Vec<PathBuf> {
    let mut command = Command::new("git");
    command.arg("-C").arg(crate::external_path(cwd)).args([
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
    ]);
    // Why: an inherited GIT_DIR would name another repository's directories.
    crate::scrub_xenia_env(&mut command);
    let Ok(out) = command.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    outside(
        cwd,
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(PathBuf::from),
    )
}

fn outside(cwd: &Path, dirs: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    let root = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let mut roots: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
        if dir.as_os_str().is_empty() || dir.starts_with(&root) || roots.contains(&dir) {
            continue;
        }
        roots.push(dir);
    }
    roots
}

/// Extra `codex exec` arguments that open the same sandbox as [`Session::with_sandbox`]: each
/// writable root as `--add-dir`, and network access when allowed. They go before any subcommand.
pub fn exec_sandbox_args(roots: &[PathBuf], network: bool) -> Vec<String> {
    let mut args = Vec::new();
    for root in roots {
        args.push("--add-dir".to_owned());
        args.push(root.to_string_lossy().into_owned());
    }
    if network {
        args.push("-c".to_owned());
        args.push("sandbox_workspace_write.network_access=true".to_owned());
    }
    args
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Send(Value),
    Output(Value),
    Approval {
        rpc_id: Value,
        kind: &'static str,
        details: Value,
    },
    Complete {
        state: &'static str,
        error: Option<String>,
    },
    /// Codex answered a `turn/steer`: the message reached the turn, or `error` says why not.
    Steered {
        message: String,
        error: Option<String>,
    },
}

/// A request Xenia made mid-turn, awaiting Codex's response.
#[derive(Debug, PartialEq)]
enum Pending {
    Steer(String),
    Interrupt,
}

#[derive(Debug, PartialEq)]
enum Phase {
    Initializing,
    StartingThread,
    StartingTurn,
    Running,
    Complete,
}

pub struct Session {
    phase: Phase,
    cwd: PathBuf,
    prompt: String,
    resume: Option<String>,
    thread: Option<String>,
    turn: Option<String>,
    turn_request: u64,
    next_id: u64,
    requests: HashMap<u64, Pending>,
    writable_roots: Vec<PathBuf>,
    network: bool,
}

impl Session {
    pub fn new(cwd: PathBuf, prompt: String, resume: Option<String>) -> Self {
        Self {
            phase: Phase::Initializing,
            cwd,
            prompt,
            resume,
            thread: None,
            turn: None,
            turn_request: 3,
            next_id: 10,
            requests: HashMap::new(),
            writable_roots: Vec::new(),
            network: false,
        }
    }

    /// Widens the workspace-write sandbox: `roots` become writable besides the working
    /// directory (see [`git_writable_roots`]), and `network` lets commands use the network.
    pub fn with_sandbox(mut self, roots: Vec<PathBuf>, network: bool) -> Self {
        self.writable_roots = roots;
        self.network = network;
        self
    }

    fn request_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// `turn/steer` for a person's message, or None while no turn is running to steer.
    pub fn steer(&mut self, message: &str, text: &str) -> Option<Value> {
        let (Phase::Running, Some(thread), Some(turn)) =
            (&self.phase, self.thread.clone(), self.turn.clone())
        else {
            return None;
        };
        let id = self.request_id();
        self.requests.insert(id, Pending::Steer(message.to_owned()));
        Some(
            json!({"id":id,"method":"turn/steer","params":{"threadId":thread,"input":[{"type":"text","text":text}],"expectedTurnId":turn}}),
        )
    }

    /// `turn/interrupt` for the running turn, or None while no turn is running.
    pub fn interrupt(&mut self) -> Option<Value> {
        let (Phase::Running, Some(thread), Some(turn)) =
            (&self.phase, self.thread.clone(), self.turn.clone())
        else {
            return None;
        };
        let id = self.request_id();
        self.requests.insert(id, Pending::Interrupt);
        Some(json!({"id":id,"method":"turn/interrupt","params":{"threadId":thread,"turnId":turn}}))
    }

    /// Starts another turn on the same thread once the last one completed, for a queued or
    /// interrupting message. None before the thread exists or while a turn is still running.
    pub fn next_turn(&mut self, text: &str) -> Option<Value> {
        if self.phase != Phase::Complete {
            return None;
        }
        let thread = self.thread.clone()?;
        let id = self.request_id();
        self.phase = Phase::StartingTurn;
        self.turn = None;
        self.turn_request = id;
        Some(
            json!({"id":id,"method":"turn/start","params":{"threadId":thread,"input":[{"type":"text","text":text}]}}),
        )
    }

    pub fn initialize() -> Value {
        json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"xenia","title":"Xenia","version":env!("CARGO_PKG_VERSION")}}})
    }

    pub fn is_running(&self) -> bool {
        self.phase == Phase::Running
    }

    pub fn decision(rpc_id: Value, decision: &str) -> Result<Value, String> {
        if !["accept", "decline", "cancel"].contains(&decision) {
            return Err("Invalid Codex approval decision".into());
        }
        if !rpc_id.is_string() && !rpc_id.is_i64() && !rpc_id.is_u64() {
            return Err("Invalid Codex request ID".into());
        }
        Ok(json!({"id":rpc_id,"result":{"decision":decision}}))
    }

    fn fail(&mut self, error: impl Into<String>) -> Vec<Action> {
        self.phase = Phase::Complete;
        vec![Action::Complete {
            state: "failed",
            error: Some(error.into()),
        }]
    }

    fn same_thread(&self, params: &Value) -> bool {
        self.thread.as_deref() == params.get("threadId").and_then(Value::as_str)
            && self.thread.is_some()
    }

    fn same_turn(&self, params: &Value) -> bool {
        self.same_thread(params)
            && self.turn.as_deref() == params.get("turnId").and_then(Value::as_str)
            && self.turn.is_some()
    }

    pub fn receive(&mut self, message: Value) -> Vec<Action> {
        // After a turn completes only answers to Xenia's own mid-turn requests still count.
        let answers_request = message.get("method").is_none()
            && message
                .get("id")
                .and_then(Value::as_u64)
                .is_some_and(|id| self.requests.contains_key(&id));
        if self.phase == Phase::Complete && !answers_request {
            return vec![];
        }
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            let params = message.get("params").unwrap_or(&Value::Null);
            if let Some(rpc_id) = message.get("id") {
                let unsupported = || {
                    vec![
                        Action::Send(
                            json!({"id":rpc_id,"error":{"code":-32601,"message":"This request is not supported by Xenia"}}),
                        ),
                        Action::Output(json!({"type":"codex.request_unsupported","method":method})),
                    ]
                };
                if !self.same_turn(params) {
                    return unsupported();
                }
                let kind = match method {
                    "item/commandExecution/requestApproval" => "command",
                    "item/fileChange/requestApproval" => "file_change",
                    _ => return unsupported(),
                };
                if !rpc_id.is_string() && !rpc_id.is_i64() && !rpc_id.is_u64() {
                    return unsupported();
                }
                // File-change requests do not carry a patch in this message.
                // Until patch updates are correlated safely, they are deny-only.
                let mut details = params.clone();
                if kind == "file_change" {
                    if let Some(object) = details.as_object_mut() {
                        object.remove("diff");
                    }
                }
                return vec![Action::Approval {
                    rpc_id: rpc_id.clone(),
                    kind,
                    details,
                }];
            }
            match method {
                "turn/started" if self.same_thread(params) => {
                    if let Some(turn) = params.pointer("/turn/id").and_then(Value::as_str) {
                        if self.turn.as_deref().is_some_and(|current| current != turn) {
                            return self.fail("Codex reported a different turn ID");
                        }
                        self.turn = Some(turn.to_owned());
                    }
                }
                "item/agentMessage/delta" if self.same_turn(params) => {
                    if let (Some(item), Some(delta)) = (
                        params.get("itemId").and_then(Value::as_str),
                        params.get("delta").and_then(Value::as_str),
                    ) {
                        return vec![Action::Output(
                            json!({"type":"codex.delta","item_id":item,"text":delta}),
                        )];
                    }
                }
                "item/started" if self.same_turn(params) => {
                    let item = &params["item"];
                    if item["type"] == "commandExecution" {
                        return vec![Action::Output(
                            json!({"type":"item.started","item":{"type":"command_execution","command":item["command"]}}),
                        )];
                    }
                }
                "item/completed" if self.same_turn(params) => {
                    let item = &params["item"];
                    if item["type"] == "agentMessage" {
                        return vec![Action::Output(
                            json!({"type":"codex.message","item_id":item["id"],"text":item["text"]}),
                        )];
                    }
                    if item["type"] == "commandExecution" {
                        return vec![Action::Output(
                            json!({"type":"item.completed","item":{"type":"command_execution","exit_code":item["exitCode"],"aggregated_output":item["aggregatedOutput"]}}),
                        )];
                    }
                }
                "turn/completed" if self.same_thread(params) => {
                    let turn = &params["turn"];
                    if self.turn.as_deref() != turn.get("id").and_then(Value::as_str)
                        || self.turn.is_none()
                    {
                        return self.fail("Codex completed an unexpected turn");
                    }
                    let (state, error) = match turn.get("status").and_then(Value::as_str) {
                        Some("completed") => ("succeeded", None),
                        Some("interrupted") => ("canceled", None),
                        Some("failed") => (
                            "failed",
                            Some(
                                turn.pointer("/error/message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("Codex turn failed")
                                    .to_owned(),
                            ),
                        ),
                        _ => return self.fail("Codex returned an unknown turn status"),
                    };
                    self.phase = Phase::Complete;
                    return vec![Action::Complete { state, error }];
                }
                _ => {}
            }
            return vec![];
        }
        let Some(id) = message.get("id").and_then(Value::as_u64) else {
            return vec![];
        };
        // A mid-turn request failing (the turn ended first) is reported, never fatal.
        if let Some(pending) = self.requests.remove(&id) {
            let error = message.get("error").map(|error| {
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Codex refused the request")
                    .to_owned()
            });
            return match pending {
                Pending::Steer(message) => vec![Action::Steered { message, error }],
                Pending::Interrupt => error
                    .map(|error| vec![Action::Output(json!({"type":"codex.request_failed","method":"turn/interrupt","error":error}))])
                    .unwrap_or_default(),
            };
        }
        if let Some(error) = message.get("error") {
            return self.fail(format!(
                "Codex protocol error: {}",
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error")
            ));
        }
        let result = &message["result"];
        match (&self.phase, id) {
            (Phase::Initializing, 1) => {
                if !result.is_object() {
                    return self.fail("Codex did not initialize successfully");
                }
                self.phase = Phase::StartingThread;
                let mut params = json!({"cwd":self.cwd,"sandbox":"workspace-write","approvalPolicy":"on-request"});
                if !self.writable_roots.is_empty() || self.network {
                    // Why: these are config overrides, applied like `codex -c key=value`.
                    let mut config = serde_json::Map::new();
                    if !self.writable_roots.is_empty() {
                        config.insert(
                            "sandbox_workspace_write.writable_roots".into(),
                            json!(self.writable_roots),
                        );
                    }
                    if self.network {
                        config.insert("sandbox_workspace_write.network_access".into(), json!(true));
                    }
                    params["config"] = Value::Object(config);
                }
                let method = if let Some(thread) = &self.resume {
                    params["threadId"] = json!(thread);
                    "thread/resume"
                } else {
                    "thread/start"
                };
                vec![
                    Action::Send(json!({"method":"initialized","params":{}})),
                    Action::Send(json!({"id":2,"method":method,"params":params})),
                ]
            }
            (Phase::StartingThread, 2) => {
                let Some(thread) = result.pointer("/thread/id").and_then(Value::as_str) else {
                    return self.fail("Codex did not return a thread ID");
                };
                if thread.len() > 256
                    || !crate::component(thread)
                    || self
                        .resume
                        .as_deref()
                        .is_some_and(|previous| previous != thread)
                {
                    return self.fail("Codex returned an unexpected thread ID");
                }
                if result.get("approvalPolicy").and_then(Value::as_str) != Some("on-request")
                    || result.pointer("/sandbox/type").and_then(Value::as_str)
                        != Some("workspaceWrite")
                {
                    return self
                        .fail("Codex did not apply the requested sandbox and approval policy");
                }
                let Some(cwd) = result.get("cwd").and_then(Value::as_str) else {
                    return self.fail("Codex did not report the working directory");
                };
                if std::fs::canonicalize(cwd).ok() != std::fs::canonicalize(&self.cwd).ok()
                    || std::fs::canonicalize(&self.cwd).is_err()
                {
                    return self.fail("Codex reported a different working directory");
                }
                self.thread = Some(thread.to_owned());
                self.phase = Phase::StartingTurn;
                vec![
                    Action::Output(json!({"type":"thread.started","thread_id":thread})),
                    Action::Send(
                        json!({"id":3,"method":"turn/start","params":{"threadId":thread,"input":[{"type":"text","text":self.prompt}]}}),
                    ),
                ]
            }
            (Phase::StartingTurn, id) if id == self.turn_request => {
                let Some(turn) = result.pointer("/turn/id").and_then(Value::as_str) else {
                    return self.fail("Codex did not return a turn ID");
                };
                if self.turn.as_deref().is_some_and(|current| current != turn) {
                    return self.fail("Codex returned an unexpected turn ID");
                }
                self.turn = Some(turn.to_owned());
                self.phase = Phase::Running;
                vec![]
            }
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(resume: Option<String>) -> Session {
        let cwd = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let mut session = Session::new(cwd.clone(), "do work".into(), resume);
        assert_eq!(Session::initialize()["method"], "initialize");
        let start = session.receive(json!({"id":1,"result":{}}));
        assert_eq!(start.len(), 2);
        assert_eq!(
            start[1],
            Action::Send(
                json!({"id":2,"method":if session.resume.is_some(){"thread/resume"}else{"thread/start"},"params":if let Some(thread)=&session.resume {json!({"cwd":cwd,"sandbox":"workspace-write","approvalPolicy":"on-request","threadId":thread})} else {json!({"cwd":cwd,"sandbox":"workspace-write","approvalPolicy":"on-request"})}})
            )
        );
        let started=session.receive(json!({"id":2,"result":{"thread":{"id":"thread-1"},"cwd":cwd,"sandbox":{"type":"workspaceWrite"},"approvalPolicy":"on-request"}}));
        assert_eq!(started.len(), 2);
        assert!(matches!(&started[0],Action::Output(event) if event["thread_id"]=="thread-1"));
        assert!(
            matches!(&started[1],Action::Send(request) if request["params"]["input"][0]["text"]=="do work")
        );
        assert!(session
            .receive(json!({"id":3,"result":{"turn":{"id":"turn-1"}}}))
            .is_empty());
        session
    }

    #[test]
    fn should_open_the_job_git_dirs_and_network_to_the_sandbox_when_asked() {
        let cwd = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let roots = vec![
            PathBuf::from("/repo/.git/worktrees/j"),
            PathBuf::from("/repo/.git"),
        ];
        let mut session =
            Session::new(cwd.clone(), "do work".into(), None).with_sandbox(roots.clone(), true);
        let start = session.receive(json!({"id":1,"result":{}}));
        let Action::Send(request) = &start[1] else {
            panic!("expected thread/start")
        };
        assert_eq!(
            request["params"]["config"],
            json!({"sandbox_workspace_write.writable_roots":["/repo/.git/worktrees/j","/repo/.git"],"sandbox_workspace_write.network_access":true})
        );
        let mut session =
            Session::new(cwd, "do work".into(), Some("t".into())).with_sandbox(Vec::new(), true);
        let start = session.receive(json!({"id":1,"result":{}}));
        let Action::Send(request) = &start[1] else {
            panic!("expected thread/resume")
        };
        assert_eq!(request["method"], "thread/resume");
        assert_eq!(
            request["params"]["config"],
            json!({"sandbox_workspace_write.network_access":true})
        );
        assert_eq!(
            exec_sandbox_args(&roots, true),
            [
                "--add-dir",
                "/repo/.git/worktrees/j",
                "--add-dir",
                "/repo/.git",
                "-c",
                "sandbox_workspace_write.network_access=true"
            ]
        );
        assert!(exec_sandbox_args(&[], false).is_empty());
    }

    #[test]
    fn should_find_a_linked_worktrees_git_dirs_outside_it() {
        let dir = std::env::temp_dir().join(format!("xenia-codex-git-{}", crate::id()));
        let checkout = dir.join("repo");
        std::fs::create_dir_all(&checkout).unwrap();
        let git = |cwd: &Path, args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(cwd)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&checkout, &["init", "-q", "-b", "main"]);
        git(
            &checkout,
            &[
                "-c",
                "user.name=x",
                "-c",
                "user.email=x@example.com",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "start",
            ],
        );
        let worktree = dir.join("worktrees").join("j");
        git(
            &checkout,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "xenia/j",
                worktree.to_str().unwrap(),
            ],
        );
        let common = std::fs::canonicalize(checkout.join(".git")).unwrap();
        assert_eq!(
            git_writable_roots(&worktree),
            vec![common.join("worktrees").join("j"), common.clone()]
        );
        // A plain checkout keeps its git dir inside the workspace, so nothing is added.
        assert!(git_writable_roots(&checkout).is_empty());
        assert!(git_writable_roots(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn steers_interrupts_and_continues_with_another_turn() {
        let mut session = Session::new(std::env::temp_dir(), "do work".into(), None);
        assert!(session.steer("m0", "early").is_none());
        assert!(session.interrupt().is_none());
        assert!(session.next_turn("early").is_none());
        let mut session = start(None);

        let steer = session.steer("m1", "focus on tests").unwrap();
        assert_eq!(steer["method"], "turn/steer");
        assert_eq!(steer["params"]["expectedTurnId"], "turn-1");
        assert_eq!(steer["params"]["input"][0]["text"], "focus on tests");
        assert_eq!(
            session.receive(json!({"id":steer["id"],"result":{"turnId":"turn-1"}})),
            vec![Action::Steered {
                message: "m1".into(),
                error: None
            }]
        );
        let refused = session.steer("m2", "too late").unwrap();
        assert_eq!(
            session.receive(json!({"id":refused["id"],"error":{"message":"no active turn"}})),
            vec![Action::Steered {
                message: "m2".into(),
                error: Some("no active turn".into())
            }]
        );
        assert!(session.is_running(), "a refused steer is not fatal");

        let interrupt = session.interrupt().unwrap();
        assert_eq!(interrupt["params"]["turnId"], "turn-1");
        assert!(session
            .receive(json!({"id":interrupt["id"],"result":{}}))
            .is_empty());
        assert!(session.next_turn("not yet").is_none());
        assert_eq!(
            session.receive(json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"interrupted"}}})),
            vec![Action::Complete { state: "canceled", error: None }]
        );

        let late = session.steer("m3", "after the end");
        assert!(late.is_none());
        let next = session.next_turn("now write docs").unwrap();
        assert_eq!(next["method"], "turn/start");
        assert_eq!(next["params"]["input"][0]["text"], "now write docs");
        assert!(session
            .receive(json!({"id":next["id"],"result":{"turn":{"id":"turn-2"}}}))
            .is_empty());
        assert!(session.is_running());
        let delta = session.receive(json!({"method":"item/agentMessage/delta","params":{"threadId":"thread-1","turnId":"turn-2","itemId":"i","delta":"ok"}}));
        assert_eq!(delta.len(), 1);
        assert_eq!(
            session.receive(json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-2","status":"completed"}}})),
            vec![Action::Complete { state: "succeeded", error: None }]
        );
    }

    #[test]
    fn reports_a_steer_answered_after_the_turn_completed_and_a_failed_interrupt() {
        let mut session = start(None);
        let steer = session.steer("m1", "x").unwrap();
        let interrupt = session.interrupt().unwrap();
        session.receive(json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}}}));
        assert_eq!(
            session.receive(json!({"id":steer["id"],"error":{}})),
            vec![Action::Steered {
                message: "m1".into(),
                error: Some("Codex refused the request".into())
            }]
        );
        assert!(matches!(
            &session.receive(json!({"id":interrupt["id"],"error":{"message":"gone"}}))[0],
            Action::Output(event) if event["type"] == "codex.request_failed"
        ));
        assert!(session.receive(json!({"id":99,"result":{}})).is_empty());
    }

    #[test]
    fn streams_only_matching_turn_and_routes_single_approval() {
        let mut session = start(None);
        let delta=session.receive(json!({"method":"item/agentMessage/delta","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"item-1","delta":"hello"}}));
        assert_eq!(
            delta,
            vec![Action::Output(
                json!({"type":"codex.delta","item_id":"item-1","text":"hello"})
            )]
        );
        assert!(session.receive(json!({"method":"item/agentMessage/delta","params":{"threadId":"other","turnId":"turn-1","itemId":"item-1","delta":"bad"}})).is_empty());
        let params = json!({"threadId":"thread-1","turnId":"turn-1","itemId":"item-2","command":"echo ok","cwd":"/tmp"});
        let approval = session.receive(
            json!({"id":"rpc-1","method":"item/commandExecution/requestApproval","params":params}),
        );
        assert_eq!(
            approval,
            vec![Action::Approval {
                rpc_id: json!("rpc-1"),
                kind: "command",
                details: params
            }]
        );
        assert_eq!(
            Session::decision(json!("rpc-1"), "accept").unwrap(),
            json!({"id":"rpc-1","result":{"decision":"accept"}})
        );
        assert!(Session::decision(json!("rpc-1"), "acceptForSession").is_err());
        let file = session.receive(json!({"id":44,"method":"item/fileChange/requestApproval","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"item-3","diff":"unverified"}}));
        assert!(
            matches!(&file[0], Action::Approval {kind:"file_change",details,..} if details.get("diff").is_none())
        );
        assert!(
            matches!(&session.receive(json!({"id":9,"method":"item/commandExecution/requestApproval","params":{"threadId":"other","turnId":"turn-1"}}))[0],Action::Send(response) if response["error"]["code"] == -32601)
        );
        assert_eq!(session.receive(json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}}})),vec![Action::Complete{state:"succeeded",error:None}]);
    }

    #[test]
    fn refuses_policy_drift_and_resumes_expected_thread() {
        let cwd = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let mut session = Session::new(cwd.clone(), "prompt".into(), None);
        session.receive(json!({"id":1,"result":{}}));
        assert!(matches!(&session.receive(json!({"id":2,"result":{"thread":{"id":"thread-1"},"cwd":cwd,"sandbox":{"type":"dangerFullAccess"},"approvalPolicy":"on-request"}}))[0],Action::Complete{state:"failed",..}));
        let mut resumed = start(Some("thread-1".into()));
        assert!(matches!(&resumed.receive(json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"different","status":"completed"}}}))[0],Action::Complete{state:"failed",..}));
    }

    #[test]
    #[ignore = "requires a locally installed Codex CLI"]
    fn installed_app_server_initializes_with_expected_policy() {
        use std::{
            io::{BufRead, BufReader, Write},
            process::{Command, Stdio},
            sync::mpsc,
            thread,
            time::Duration,
        };
        let dir =
            std::env::temp_dir().join(format!("xenia-codex-contract-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let cwd = std::fs::canonicalize(&dir).unwrap();
        let mut child = Command::new("codex")
            .args(["app-server", "--listen", "stdio://"])
            .env("CODEX_HOME", &dir)
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let result = (|| -> Result<(), String> {
            let send = |input: &mut std::process::ChildStdin, value: Value| -> Result<(), String> {
                writeln!(input, "{value}").map_err(|e| e.to_string())?;
                input.flush().map_err(|e| e.to_string())
            };
            send(&mut input, Session::initialize())?;
            let mut machine = Session::new(cwd.clone(), "synthetic prompt".into(), None);
            loop {
                let line = rx
                    .recv_timeout(Duration::from_secs(10))
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                let message: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
                for action in machine.receive(message) {
                    match action {
                        Action::Send(frame) if frame["method"] != "turn/start" => {
                            send(&mut input, frame)?
                        }
                        Action::Send(frame) if frame["method"] == "turn/start" => return Ok(()),
                        Action::Complete { error, .. } => {
                            return Err(error.unwrap_or("unexpected completion".into()))
                        }
                        _ => {}
                    }
                }
            }
        })();
        let _ = child.kill();
        let _ = child.wait();
        drop(input);
        std::fs::remove_dir_all(dir).unwrap();
        result.unwrap();
    }
}
