//! Agent pull requests: when a run succeeds, the worker pushes the job's `xenia/<job>` branch and
//! the controller opens a draft pull request for it; approving one marks it ready for review and
//! turns on auto-merge, so GitHub merges it once its checks and rules pass. Xenia never merges.
//!
//! The worker owns the checkout and its git credentials, so it pushes and reports through the
//! durable outbox. The controller owns `XENIA_GITHUB_TOKEN`, so it talks to GitHub from its own
//! thread, never while holding the database during a request. See `docs/agent-prs.md`.
use crate::github_watch::{Answer, HttpGitHub};
use hyper::Method;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

type Result<T> = std::result::Result<T, String>;

/// How often the controller opens and approves waiting pull requests.
pub const PASS_INTERVAL: Duration = Duration::from_secs(15);
/// The longest pull request title.
const MAX_TITLE: usize = 72;

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_prs(job_id TEXT PRIMARY KEY, repo TEXT, branch TEXT NOT NULL, base TEXT, head TEXT, state TEXT NOT NULL, number INTEGER, url TEXT, node TEXT, error TEXT, updated INTEGER NOT NULL);",
    )
    .map_err(sql)?;
    // `subject`: the head commit's subject, which titles the pull request (xenia#43).
    if let Err(error) = db.execute("ALTER TABLE agent_prs ADD COLUMN subject TEXT", []) {
        if !error.to_string().contains("duplicate column name") {
            return Err(error.to_string());
        }
    }
    Ok(())
}

fn sql(error: rusqlite::Error) -> String {
    error.to_string()
}

// ---- Worker side ----

/// `owner/name` from a GitHub remote URL, or `None` for any other host.
pub fn github_repo(remote: &str) -> Option<String> {
    let remote = remote.trim();
    let path = [
        "https://github.com/",
        "ssh://git@github.com/",
        "git@github.com:",
    ]
    .iter()
    .find_map(|prefix| remote.strip_prefix(prefix))?;
    let path = path
        .strip_suffix(".git")
        .unwrap_or(path)
        .trim_end_matches('/');
    let mut parts = path.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let valid = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    (parts.next().is_none() && valid(owner) && valid(name)).then(|| format!("{owner}/{name}"))
}

/// Pushes a succeeded job's branch to the checkout's `origin` and says what happened, for
/// `/api/agent-pr/report`. Never fails: a push that did not happen is reported with why.
pub fn push(worktree: &Path, checkout: &Path, branch: &str, job: &str, node: &str) -> Value {
    let mut report = json!({"id": job, "node_id": node, "branch": branch, "pushed": false});
    if let Err(error) = try_push(worktree, checkout, branch, &mut report) {
        report["error"] = json!(error);
    }
    report
}

fn try_push(worktree: &Path, checkout: &Path, branch: &str, report: &mut Value) -> Result<()> {
    let git = |dir: &Path, args: &[&str]| -> Result<String> {
        let mut command = Command::new("git");
        command.arg("-C").arg(crate::external_path(dir)).args(args);
        crate::scrub_xenia_env(&mut command);
        let out = command.output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let remote = git(checkout, &["remote", "get-url", "origin"]).map_err(|_| {
        "The checkout has no origin remote, so there is nowhere to push".to_string()
    })?;
    let repo = github_repo(&remote)
        .ok_or("The checkout's origin is not a GitHub repository, so no pull request is opened")?;
    report["repo"] = json!(repo);
    let base =
        git(checkout, &["symbolic-ref", "--short", "HEAD"]).unwrap_or_else(|_| "main".into());
    report["base"] = json!(base);
    let trunk = git(checkout, &["rev-parse", "HEAD"])?;
    let head = git(worktree, &["rev-parse", "HEAD"])?;
    report["head"] = json!(head);
    if let Ok(subject) = git(worktree, &["log", "-1", "--format=%s", "HEAD"]) {
        report["subject"] = json!(subject);
    }
    let fork = git(worktree, &["merge-base", "HEAD", &trunk])?;
    if fork == head {
        return Err("The run made no commits, so there is nothing to push".into());
    }
    git(
        worktree,
        &["push", "origin", &format!("HEAD:refs/heads/{branch}")],
    )
    .map_err(|error| format!("git push failed: {error}"))?;
    report["pushed"] = json!(true);
    Ok(())
}

// ---- Controller side ----

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{key} is required"))
}

/// Records a worker's push report. Only the worker that owns the job may send it; a replay
/// updates the same row, and a pull request already opened stays as it is with the new head.
pub fn record(db: &Connection, v: &Value, at: i64) -> Result<Value> {
    let node = text(v, "node_id")?;
    let job = text(v, "id")?;
    let owner: Option<Option<String>> = db
        .query_row("SELECT node_id FROM jobs WHERE id=?1", [job], |r| r.get(0))
        .optional()
        .map_err(sql)?;
    if owner.flatten().as_deref() != Some(node) {
        return Err("No job with this id belongs to this worker".into());
    }
    let branch = text(v, "branch")?;
    if !branch.starts_with("xenia/") {
        return Err("Only xenia/ branches are pushed".into());
    }
    let repo = v.get("repo").and_then(Value::as_str);
    if repo.is_some_and(|repo| {
        github_repo(&format!("https://github.com/{repo}")).as_deref() != Some(repo)
    }) {
        return Err("repo must be owner/name".into());
    }
    let pushed = v.get("pushed").and_then(Value::as_bool).unwrap_or(false);
    let error = v.get("error").and_then(Value::as_str);
    let state = if pushed { "opening" } else { "not_pushed" };
    db.execute(
        "INSERT INTO agent_prs(job_id,repo,branch,base,head,state,error,updated,subject) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
         ON CONFLICT(job_id) DO UPDATE SET repo=COALESCE(excluded.repo,repo),branch=excluded.branch,base=COALESCE(excluded.base,base),head=COALESCE(excluded.head,head),subject=COALESCE(excluded.subject,subject),
           state=CASE WHEN agent_prs.number IS NOT NULL AND excluded.state='opening' THEN agent_prs.state ELSE excluded.state END,
           error=CASE WHEN agent_prs.number IS NOT NULL AND excluded.state='opening' THEN NULL ELSE excluded.error END,updated=excluded.updated",
        params![job, repo, branch, v.get("base").and_then(Value::as_str), v.get("head").and_then(Value::as_str), state, error, at, v.get("subject").and_then(Value::as_str).map(str::trim).filter(|subject| !subject.is_empty())],
    )
    .map_err(sql)?;
    if let (true, Some(repo)) = (pushed, repo) {
        // Why: watching the repository puts the new pull request's checks on the GitHub screen.
        db.execute(
            "INSERT OR IGNORE INTO github_watch(repo,added) VALUES(?1,?2)",
            params![repo, at],
        )
        .map_err(sql)?;
    }
    Ok(json!({"ok": true}))
}

fn row(db: &Connection, job: &str) -> Result<Value> {
    let rows = crate::list_params(
        db,
        "SELECT job_id,repo,branch,base,head,state,number,url,error,updated FROM agent_prs WHERE job_id=?1",
        &["job", "repo", "branch", "base", "head", "state", "number", "url", "error", "updated"],
        [job],
    )?;
    Ok(rows
        .as_array()
        .and_then(|rows| rows.first().cloned())
        .unwrap_or_else(|| json!({"job": job, "state": "none"})))
}

/// `POST /api/agent-pr {id}` and `POST /api/agent-pr/approve {id}`.
pub fn handle(
    db: &Connection,
    method: &Method,
    path: &str,
    v: &Value,
    at: i64,
) -> Result<Option<Value>> {
    if path != "/api/agent-pr" && path != "/api/agent-pr/approve" {
        return Ok(None);
    }
    if method != Method::POST {
        return Err("Use POST".into());
    }
    let job = text(v, "id")?;
    if path.ends_with("/approve") {
        let changed = db
            .execute(
                "UPDATE agent_prs SET state='approving',error=NULL,updated=?2 WHERE job_id=?1 AND state IN ('open','approve_failed')",
                params![job, at],
            )
            .map_err(sql)?;
        if changed == 0 {
            let current = row(db, job)?;
            if current["state"] != "approving" && current["state"] != "approved" {
                return Err("This run has no open pull request to approve yet".into());
            }
        }
    }
    row(db, job).map(Some)
}

/// GitHub calls that change something: REST and GraphQL.
pub trait GitHubWriter {
    /// `method https://api.github.com{path}` with a JSON body; an error only when unreachable.
    fn send(&self, method: &str, path: &str, body: &Value) -> Result<Answer>;
    /// `GET https://api.github.com{path}`.
    fn get(&self, path: &str) -> Result<Answer>;
}

impl GitHubWriter for HttpGitHub {
    fn send(&self, method: &str, path: &str, body: &Value) -> Result<Answer> {
        let url = format!("https://api.github.com{path}");
        let request = match method {
            "POST" => self.agent.post(&url),
            "PUT" => self.agent.put(&url),
            _ => return Err(format!("Unsupported method {method}")),
        };
        let response = request
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "xenia-agent-prs")
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|e| format!("GitHub could not be reached: {e}"))?;
        Ok(crate::github_watch::read_answer(response))
    }

    fn get(&self, path: &str) -> Result<Answer> {
        crate::github_watch::GitHub::get(self, path)
    }
}

fn message(answer: &Answer) -> String {
    let base = answer.body["message"]
        .as_str()
        .unwrap_or("no message")
        .to_string();
    let detail = answer.body["errors"]
        .as_array()
        .and_then(|errors| errors.first())
        .and_then(|error| error["message"].as_str().or_else(|| error.as_str()));
    match detail {
        Some(detail) => format!("GitHub answered {}: {base} ({detail})", answer.status),
        None => format!("GitHub answered {}: {base}", answer.status),
    }
}

/// A pull request title: the head commit's subject when the branch has one, so a squash merge
/// keeps the agent's conventional-commit message (release notes read it, xenia#43); otherwise
/// the prompt's first line. Shortened to fit.
pub fn title(prompt: &str, subject: Option<&str>) -> String {
    let subject = subject.map(str::trim).filter(|line| !line.is_empty());
    let mut title = match subject {
        Some(subject) => subject.to_owned(),
        None => {
            let line = prompt
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("Agent changes");
            format!("Agent: {line}")
        }
    };
    if title.chars().count() > MAX_TITLE {
        title = title.chars().take(MAX_TITLE - 1).collect::<String>() + "…";
    }
    title
}

/// `N` when `external_ref` is issue `N` of `repo` on GitHub, so the pull request closes it.
pub fn issue_number(repo: &str, external_ref: &str) -> Option<u64> {
    let rest = external_ref.trim().strip_prefix("https://github.com/")?;
    let (issue_repo, number) = rest.rsplit_once("/issues/")?;
    if !issue_repo.eq_ignore_ascii_case(repo) {
        return None;
    }
    let number = number.trim_end_matches('/');
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number.parse().ok()
}

/// The pull request's description: where it came from, the Monti ticket and, when the ticket
/// was imported from an issue of the same repository, `Closes #N` so the merge closes it.
pub fn body(job: &str, ticket: Option<&Ticket>, repo: &str) -> String {
    let mut text = format!("Opened by Xenia when agent job `{job}` succeeded. Approve it in the console to mark it ready and turn on auto-merge.");
    if let Some(ticket) = ticket {
        match ticket.monti_url.as_deref() {
            Some(monti) => text.push_str(&format!(
                "\n\nMonti ticket: {}/tickets/{}",
                monti.trim_end_matches('/'),
                ticket.id
            )),
            None => text.push_str(&format!("\n\nMonti ticket: `{}`", ticket.id)),
        }
        if let Some(number) = ticket
            .external_ref
            .as_deref()
            .and_then(|external| issue_number(repo, external))
        {
            text.push_str(&format!("\n\nCloses #{number}"));
        }
    }
    text
}

/// The Monti ticket a job runs, for the pull request's description.
pub struct Ticket {
    pub id: String,
    pub external_ref: Option<String>,
    /// Monti's web address, when it is one a person can open (`https://`).
    pub monti_url: Option<String>,
}

struct Waiting {
    job: String,
    repo: String,
    branch: String,
    base: String,
    state: String,
    node: Option<String>,
    prompt: String,
    subject: Option<String>,
    number: Option<i64>,
    ticket: Option<Ticket>,
}

/// Opens waiting pull requests, approves the ones a person approved, and follows open ones
/// until GitHub merges or closes them, including one a person merged by hand after auto-merge
/// was refused. Holds the database only to read and write rows, never
/// while GitHub answers. `monti_url` is Monti's web address, for links in descriptions.
pub fn pass(
    db: &crate::Db,
    github: &dyn GitHubWriter,
    monti_url: Option<&str>,
    at: i64,
) -> Result<()> {
    let monti_url = monti_url
        .filter(|url| url.starts_with("https://"))
        .map(str::to_owned);
    let waiting: Vec<Waiting> = {
        let db = db.lock().map_err(|e| e.to_string())?;
        let mut statement = db
            .prepare(
                "SELECT a.job_id,a.repo,a.branch,COALESCE(a.base,'main'),a.state,a.node,COALESCE(j.prompt,''),a.subject,a.number,l.ticket_id,l.external_ref FROM agent_prs a LEFT JOIN jobs j ON j.id=a.job_id LEFT JOIN monti_links l ON l.job_id=a.job_id WHERE (a.state IN ('opening','approving','approved') OR (a.state IN ('open','approve_failed') AND a.number IS NOT NULL)) AND a.repo IS NOT NULL ORDER BY a.updated",
            )
            .map_err(sql)?;
        let rows = statement
            .query_map([], |r| {
                let ticket: Option<String> = r.get(9)?;
                Ok(Waiting {
                    job: r.get(0)?,
                    repo: r.get(1)?,
                    branch: r.get(2)?,
                    base: r.get(3)?,
                    state: r.get(4)?,
                    node: r.get(5)?,
                    prompt: r.get(6)?,
                    subject: r.get(7)?,
                    number: r.get(8)?,
                    ticket: match ticket {
                        Some(id) => Some(Ticket {
                            id,
                            external_ref: r.get(10)?,
                            monti_url: monti_url.clone(),
                        }),
                        None => None,
                    },
                })
            })
            .map_err(sql)?;
        rows.collect::<std::result::Result<_, _>>().map_err(sql)?
    };
    for item in waiting {
        let outcome = match item.state.as_str() {
            "opening" => open(github, &item),
            "approving" => approve(github, &item),
            _ => follow(github, &item),
        };
        let db = db.lock().map_err(|e| e.to_string())?;
        match outcome {
            Ok(Opened::Open { number, url, node }) => db.execute(
                "UPDATE agent_prs SET state='open',number=?2,url=?3,node=?4,error=NULL,updated=?5 WHERE job_id=?1",
                params![item.job, number, url, node, at],
            ),
            Ok(Opened::Approved) => db.execute(
                "UPDATE agent_prs SET state='approved',error=NULL,updated=?2 WHERE job_id=?1",
                params![item.job, at],
            ),
            Ok(Opened::Settled(state)) => db.execute(
                "UPDATE agent_prs SET state=?2,error=NULL,updated=?3 WHERE job_id=?1",
                params![item.job, state, at],
            ),
            Ok(Opened::Unchanged) => Ok(0),
            // Why: a pull request being followed keeps its state while GitHub cannot be asked.
            Err(error) if !matches!(item.state.as_str(), "opening" | "approving") => {
                eprintln!("Agent pull request for job {}: {error}", item.job);
                Ok(0)
            }
            Err(error) => db.execute(
                "UPDATE agent_prs SET state=?2,error=?3,updated=?4 WHERE job_id=?1",
                params![
                    item.job,
                    if item.state == "opening" { "open_failed" } else { "approve_failed" },
                    error,
                    at
                ],
            ),
        }
        .map_err(sql)?;
    }
    Ok(())
}

enum Opened {
    Open {
        number: i64,
        url: String,
        node: String,
    },
    Approved,
    /// GitHub merged (`merged`) or closed (`closed`) the approved pull request.
    Settled(&'static str),
    /// Still open with auto-merge on.
    Unchanged,
}

fn opened(body: &Value) -> Option<Opened> {
    Some(Opened::Open {
        number: body["number"].as_i64()?,
        url: body["html_url"].as_str()?.to_owned(),
        node: body["node_id"].as_str()?.to_owned(),
    })
}

fn open(github: &dyn GitHubWriter, item: &Waiting) -> Result<Opened> {
    let body = json!({
        "title": title(&item.prompt, item.subject.as_deref()),
        "head": item.branch,
        "base": item.base,
        "draft": true,
        "body": body(&item.job, item.ticket.as_ref(), &item.repo),
    });
    let answer = github.send("POST", &format!("/repos/{}/pulls", item.repo), &body)?;
    if answer.status == 201 {
        return opened(&answer.body)
            .ok_or_else(|| "GitHub's answer had no pull request number".into());
    }
    if answer.status == 422 {
        // Why: an outbox replay or an earlier pass may have opened it already.
        let owner = item.repo.split('/').next().unwrap_or("");
        let existing = github.get(&format!(
            "/repos/{}/pulls?state=open&head={owner}:{}",
            item.repo, item.branch
        ))?;
        if let Some(found) = existing
            .body
            .as_array()
            .and_then(|list| list.first())
            .and_then(opened)
        {
            return Ok(found);
        }
    }
    Err(message(&answer))
}

fn graphql(github: &dyn GitHubWriter, query: &str, node: &str) -> Result<()> {
    let answer = github.send(
        "POST",
        "/graphql",
        &json!({"query": query, "variables": {"id": node}}),
    )?;
    if answer.status != 200 {
        return Err(message(&answer));
    }
    match answer.body["errors"]
        .as_array()
        .and_then(|errors| errors.first())
    {
        Some(error) => Err(error["message"]
            .as_str()
            .unwrap_or("GitHub refused the change")
            .to_owned()),
        None => Ok(()),
    }
}

fn approve(github: &dyn GitHubWriter, item: &Waiting) -> Result<Opened> {
    let node = item
        .node
        .as_deref()
        .ok_or("The pull request's GitHub id is unknown")?;
    graphql(
        github,
        "mutation($id:ID!){markPullRequestReadyForReview(input:{pullRequestId:$id}){pullRequest{isDraft}}}",
        node,
    )
    .or_else(|error| {
        // Why: a pull request someone already marked ready is fine to approve.
        if error.contains("not a draft") { Ok(()) } else { Err(format!("Could not mark it ready: {error}")) }
    })?;
    graphql(
        github,
        "mutation($id:ID!){enablePullRequestAutoMerge(input:{pullRequestId:$id,mergeMethod:SQUASH}){pullRequest{number}}}",
        node,
    )
    .map_err(|error| auto_merge_refused(&error))?;
    Ok(Opened::Approved)
}

/// Says why GitHub would not turn on auto-merge and what to do. GitHub only accepts it while
/// something still blocks the merge, such as a required check; with nothing required it answers
/// that the pull request is in "clean" or "unstable" status (xenia#44).
fn auto_merge_refused(error: &str) -> String {
    let lower = error.to_ascii_lowercase();
    if lower.contains("clean status") || lower.contains("unstable status") {
        return format!("Could not turn on auto-merge: GitHub only turns it on while the branch still waits for a required check, and the base branch requires none ({error}). Require a check on the base branch in its branch rules, then approve again, or merge it yourself once its checks pass.");
    }
    if lower.contains("auto merge is not allowed") || lower.contains("auto-merge is not allowed") {
        return format!("Could not turn on auto-merge: {error}. Allow auto-merge in the repository's settings, then approve again.");
    }
    format!("Could not turn on auto-merge: {error}. Approve again to retry.")
}

/// Asks GitHub whether an approved pull request merged or was closed.
fn follow(github: &dyn GitHubWriter, item: &Waiting) -> Result<Opened> {
    let number = item.number.ok_or("The pull request's number is unknown")?;
    let answer = github.get(&format!("/repos/{}/pulls/{number}", item.repo))?;
    if answer.status != 200 {
        return Err(message(&answer));
    }
    Ok(
        match (
            answer.body["merged"].as_bool(),
            answer.body["state"].as_str(),
        ) {
            (Some(true), _) => Opened::Settled("merged"),
            (_, Some("closed")) => Opened::Settled("closed"),
            _ => Opened::Unchanged,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct Fake {
        answers: Mutex<Vec<(u16, Value)>>,
        calls: Mutex<Vec<(String, String, Value)>>,
    }

    impl Fake {
        fn new(answers: Vec<(u16, Value)>) -> Self {
            Self {
                answers: Mutex::new(answers),
                calls: Mutex::new(Vec::new()),
            }
        }
        fn next(&self, method: &str, path: &str, body: &Value) -> Result<Answer> {
            self.calls
                .lock()
                .unwrap()
                .push((method.into(), path.into(), body.clone()));
            let mut answers = self.answers.lock().unwrap();
            if answers.is_empty() {
                return Err("GitHub could not be reached: offline".into());
            }
            let (status, body) = answers.remove(0);
            Ok(Answer {
                status,
                body,
                remaining: None,
                reset: None,
            })
        }
    }

    impl GitHubWriter for Fake {
        fn send(&self, method: &str, path: &str, body: &Value) -> Result<Answer> {
            self.next(method, path, body)
        }
        fn get(&self, path: &str) -> Result<Answer> {
            self.next("GET", path, &Value::Null)
        }
    }

    fn database() -> crate::Db {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE jobs(id TEXT PRIMARY KEY, node_id TEXT, prompt TEXT NOT NULL, state TEXT NOT NULL);
             CREATE TABLE github_watch(repo TEXT PRIMARY KEY, added INTEGER NOT NULL);
             INSERT INTO jobs VALUES('j','node','Fix the board\nAnd more','succeeded');",
        )
        .unwrap();
        setup(&db).unwrap();
        crate::monti_link::setup(&db).unwrap();
        Arc::new(Mutex::new(db))
    }

    fn run(db: &crate::Db, github: &dyn GitHubWriter, at: i64) -> Result<()> {
        pass(db, github, None, at)
    }

    fn report(db: &crate::Db, extra: Value) -> Result<Value> {
        let mut v = json!({"id":"j","node_id":"node","branch":"xenia/j","repo":"dalbrecht/monti","base":"main","head":"abc","pushed":true});
        for (key, value) in extra.as_object().unwrap() {
            v[key] = value.clone();
        }
        record(&db.lock().unwrap(), &v, 10)
    }

    fn status(db: &crate::Db, path: &str) -> Result<Value> {
        handle(
            &db.lock().unwrap(),
            &Method::POST,
            path,
            &json!({"id":"j"}),
            20,
        )
        .map(Option::unwrap)
    }

    const PR: fn() -> Value = || json!({"number": 7, "html_url": "https://github.com/dalbrecht/monti/pull/7", "node_id": "PR_7"});

    #[test]
    fn should_read_only_github_remotes() {
        for remote in [
            "https://github.com/dalbrecht/monti.git",
            "https://github.com/dalbrecht/monti",
            "git@github.com:dalbrecht/monti.git",
            "ssh://git@github.com/dalbrecht/monti/",
        ] {
            assert_eq!(
                github_repo(remote).as_deref(),
                Some("dalbrecht/monti"),
                "{remote}"
            );
        }
        for remote in [
            "https://gitlab.com/a/b",
            "git@github.com:a",
            "https://github.com/a/b/c",
            "https://github.com/a b/c",
        ] {
            assert_eq!(github_repo(remote), None, "{remote}");
        }
    }

    #[test]
    fn should_title_a_pull_request_from_the_prompt() {
        assert_eq!(
            title("\n  Fix the board \nmore", None),
            "Agent: Fix the board"
        );
        assert_eq!(title("", Some("  ")), "Agent: Agent changes");
        let long = title(&"x".repeat(200), None);
        assert_eq!(long.chars().count(), MAX_TITLE);
        assert!(long.ends_with('…'));
        assert_eq!(
            title(
                "Fix the board",
                Some(" fix(backup): include schedules in backups ")
            ),
            "fix(backup): include schedules in backups"
        );
        assert_eq!(
            title("x", Some(&"y".repeat(100))).chars().count(),
            MAX_TITLE
        );
    }

    #[test]
    fn should_link_the_ticket_and_close_its_issue_in_the_same_repository() {
        assert_eq!(
            issue_number(
                "dalbrecht/monti",
                "https://github.com/dalbrecht/monti/issues/54"
            ),
            Some(54)
        );
        assert_eq!(
            issue_number(
                "dalbrecht/monti",
                "https://github.com/Dalbrecht/Monti/issues/54/"
            ),
            Some(54)
        );
        for other in [
            "https://github.com/dalbrecht/xenia/issues/54",
            "https://github.com/dalbrecht/monti/pull/54",
            "https://github.com/dalbrecht/monti/issues/",
            "https://github.com/dalbrecht/monti/issues/5x",
            "https://gitlab.com/dalbrecht/monti/issues/54",
            "MONTI-54",
        ] {
            assert_eq!(issue_number("dalbrecht/monti", other), None, "{other}");
        }
        let ticket = Ticket {
            id: "t1".into(),
            external_ref: Some("https://github.com/dalbrecht/monti/issues/54".into()),
            monti_url: Some("https://hub.example/".into()),
        };
        assert_eq!(
            body("j", Some(&ticket), "dalbrecht/monti"),
            "Opened by Xenia when agent job `j` succeeded. Approve it in the console to mark it ready and turn on auto-merge.\n\nMonti ticket: https://hub.example/tickets/t1\n\nCloses #54"
        );
        let local = Ticket {
            id: "t1".into(),
            external_ref: None,
            monti_url: None,
        };
        assert!(body("j", Some(&local), "dalbrecht/monti").ends_with("\n\nMonti ticket: `t1`"));
        assert!(!body("j", None, "dalbrecht/monti").contains("Monti"));
    }

    #[test]
    fn should_title_from_the_commit_and_describe_the_ticket_when_opening() {
        let db = database();
        db.lock()
            .unwrap()
            .execute(
                "INSERT INTO monti_links(job_id,ticket_id,updated,external_ref) VALUES('j','t1',0,'https://github.com/dalbrecht/monti/issues/54')",
                [],
            )
            .unwrap();
        report(&db, json!({"subject":"fix(backup): include schedules"})).unwrap();
        let github = Fake::new(vec![(201, PR())]);
        pass(&db, &github, Some("https://hub.example"), 30).unwrap();
        let calls = github.calls.lock().unwrap();
        assert_eq!(calls[0].2["title"], "fix(backup): include schedules");
        let body = calls[0].2["body"].as_str().unwrap();
        assert!(
            body.contains("Monti ticket: https://hub.example/tickets/t1"),
            "{body}"
        );
        assert!(body.ends_with("Closes #54"), "{body}");
        drop(calls);
        // A plain-HTTP Monti address is not linked.
        let db = database();
        db.lock()
            .unwrap()
            .execute(
                "INSERT INTO monti_links(job_id,ticket_id,updated) VALUES('j','t1',0)",
                [],
            )
            .unwrap();
        report(&db, json!({})).unwrap();
        let github = Fake::new(vec![(201, PR())]);
        pass(&db, &github, Some("http://127.0.0.1:5375"), 30).unwrap();
        assert!(github.calls.lock().unwrap()[0].2["body"]
            .as_str()
            .unwrap()
            .ends_with("Monti ticket: `t1`"));
    }

    #[test]
    fn should_follow_an_approved_pull_request_until_it_merges_or_closes() {
        let approved = || {
            let db = database();
            report(&db, json!({})).unwrap();
            run(&db, &Fake::new(vec![(201, PR())]), 30).unwrap();
            status(&db, "/api/agent-pr/approve").unwrap();
            run(
                &db,
                &Fake::new(vec![(200, json!({"data":{}})), (200, json!({"data":{}}))]),
                40,
            )
            .unwrap();
            assert_eq!(status(&db, "/api/agent-pr").unwrap()["state"], "approved");
            db
        };
        let db = approved();
        let github = Fake::new(vec![(200, json!({"state":"open","merged":false}))]);
        run(&db, &github, 50).unwrap();
        assert_eq!(
            github.calls.lock().unwrap()[0].1,
            "/repos/dalbrecht/monti/pulls/7"
        );
        assert_eq!(status(&db, "/api/agent-pr").unwrap()["state"], "approved");
        // GitHub unreachable or refusing: still approved, nothing recorded as failed.
        run(&db, &Fake::new(vec![]), 55).unwrap();
        run(
            &db,
            &Fake::new(vec![(404, json!({"message":"Not Found"}))]),
            56,
        )
        .unwrap();
        let row = status(&db, "/api/agent-pr").unwrap();
        assert_eq!(
            (row["state"].as_str(), row["error"].as_str()),
            (Some("approved"), None)
        );
        run(
            &db,
            &Fake::new(vec![(200, json!({"state":"closed","merged":true}))]),
            60,
        )
        .unwrap();
        assert_eq!(status(&db, "/api/agent-pr").unwrap()["state"], "merged");
        // Settled pull requests are not asked about again.
        let github = Fake::new(vec![]);
        run(&db, &github, 70).unwrap();
        assert!(github.calls.lock().unwrap().is_empty());

        let db = approved();
        run(
            &db,
            &Fake::new(vec![(200, json!({"state":"closed","merged":false}))]),
            60,
        )
        .unwrap();
        assert_eq!(status(&db, "/api/agent-pr").unwrap()["state"], "closed");

        let db = approved();
        db.lock()
            .unwrap()
            .execute("UPDATE agent_prs SET number=NULL", [])
            .unwrap();
        let github = Fake::new(vec![]);
        run(&db, &github, 60).unwrap();
        assert!(github.calls.lock().unwrap().is_empty());
        assert_eq!(status(&db, "/api/agent-pr").unwrap()["state"], "approved");
    }

    #[test]
    fn should_notice_a_pull_request_merged_by_hand_after_auto_merge_was_refused() {
        let db = database();
        report(&db, json!({})).unwrap();
        run(&db, &Fake::new(vec![(201, PR())]), 30).unwrap();
        // An open draft is followed too, and an unreachable GitHub changes nothing.
        run(&db, &Fake::new(vec![]), 35).unwrap();
        assert_eq!(status(&db, "/api/agent-pr").unwrap()["state"], "open");
        status(&db, "/api/agent-pr/approve").unwrap();
        run(
            &db,
            &Fake::new(vec![
                (200, json!({"data":{}})),
                (
                    200,
                    json!({"errors":[{"message":"Pull request is in clean status"}]}),
                ),
            ]),
            40,
        )
        .unwrap();
        assert_eq!(
            status(&db, "/api/agent-pr").unwrap()["state"],
            "approve_failed"
        );
        let github = Fake::new(vec![(200, json!({"state":"closed","merged":true}))]);
        run(&db, &github, 50).unwrap();
        assert_eq!(github.calls.lock().unwrap()[0].0, "GET");
        assert_eq!(status(&db, "/api/agent-pr").unwrap()["state"], "merged");
    }

    #[test]
    fn should_say_why_github_refused_auto_merge() {
        let clean = auto_merge_refused("Pull request Pull request is in unstable status");
        assert!(clean.contains("requires none"), "{clean}");
        assert!(!clean.contains("Allow auto-merge"), "{clean}");
        assert!(auto_merge_refused("Pull request is in clean status").contains("Require a check"));
        assert!(
            auto_merge_refused("Pull request Auto merge is not allowed for this repository")
                .contains("Allow auto-merge in the repository's settings")
        );
        assert_eq!(
            auto_merge_refused("boom"),
            "Could not turn on auto-merge: boom. Approve again to retry."
        );
    }

    #[test]
    fn should_open_a_draft_pull_request_for_a_pushed_branch_and_watch_its_repository() {
        let db = database();
        report(&db, json!({})).unwrap();
        assert_eq!(status(&db, "/api/agent-pr").unwrap()["state"], "opening");
        let github = Fake::new(vec![(201, PR())]);
        run(&db, &github, 30).unwrap();
        let calls = github.calls.lock().unwrap();
        assert_eq!(calls[0].0, "POST");
        assert_eq!(calls[0].1, "/repos/dalbrecht/monti/pulls");
        assert_eq!(calls[0].2["title"], "Agent: Fix the board");
        assert_eq!(calls[0].2["head"], "xenia/j");
        assert_eq!(calls[0].2["base"], "main");
        assert_eq!(calls[0].2["draft"], true);
        let row = status(&db, "/api/agent-pr").unwrap();
        assert_eq!(row["state"], "open");
        assert_eq!(row["number"], 7);
        assert_eq!(row["url"], "https://github.com/dalbrecht/monti/pull/7");
        let watched: i64 = db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM github_watch", [], |r| r.get(0))
            .unwrap();
        assert_eq!(watched, 1);
        // A later push (a follow-up run) keeps the open pull request and moves its head.
        report(&db, json!({"head":"def"})).unwrap();
        let row = status(&db, "/api/agent-pr").unwrap();
        assert_eq!(
            (row["state"].as_str(), row["head"].as_str()),
            (Some("open"), Some("def"))
        );
    }

    #[test]
    fn should_find_a_pull_request_that_already_exists_and_say_why_opening_failed() {
        let db = database();
        report(&db, json!({})).unwrap();
        let github = Fake::new(vec![
            (422, json!({"message":"Validation Failed"})),
            (200, json!([PR()])),
        ]);
        run(&db, &github, 30).unwrap();
        assert_eq!(
            github.calls.lock().unwrap()[1].1,
            "/repos/dalbrecht/monti/pulls?state=open&head=dalbrecht:xenia/j"
        );
        assert_eq!(status(&db, "/api/agent-pr").unwrap()["number"], 7);

        let db = database();
        report(&db, json!({})).unwrap();
        let github = Fake::new(vec![
            (
                422,
                json!({"message":"Validation Failed","errors":[{"message":"No commits between main and xenia/j"}]}),
            ),
            (200, json!([])),
        ]);
        run(&db, &github, 30).unwrap();
        let row = status(&db, "/api/agent-pr").unwrap();
        assert_eq!(row["state"], "open_failed");
        assert_eq!(
            row["error"],
            "GitHub answered 422: Validation Failed (No commits between main and xenia/j)"
        );

        let db = database();
        report(&db, json!({})).unwrap();
        run(&db, &Fake::new(vec![(201, json!({}))]), 30).unwrap();
        assert_eq!(
            status(&db, "/api/agent-pr").unwrap()["error"],
            "GitHub's answer had no pull request number"
        );
        report(&db, json!({})).unwrap();
        run(
            &db,
            &Fake::new(vec![(403, json!({"message":"Resource not accessible"}))]),
            30,
        )
        .unwrap();
        assert_eq!(
            status(&db, "/api/agent-pr").unwrap()["error"],
            "GitHub answered 403: Resource not accessible"
        );
        report(&db, json!({})).unwrap();
        run(&db, &Fake::new(vec![]), 30).unwrap();
        assert_eq!(
            status(&db, "/api/agent-pr").unwrap()["error"],
            "GitHub could not be reached: offline"
        );
    }

    #[test]
    fn should_mark_ready_and_turn_on_auto_merge_when_approved() {
        let db = database();
        report(&db, json!({})).unwrap();
        run(&db, &Fake::new(vec![(201, PR())]), 30).unwrap();
        assert_eq!(
            status(&db, "/api/agent-pr/approve").unwrap()["state"],
            "approving"
        );
        // Approving twice is fine while it is under way.
        assert_eq!(
            status(&db, "/api/agent-pr/approve").unwrap()["state"],
            "approving"
        );
        let github = Fake::new(vec![(200, json!({"data":{}})), (200, json!({"data":{}}))]);
        run(&db, &github, 40).unwrap();
        let calls = github.calls.lock().unwrap();
        assert_eq!(calls[0].1, "/graphql");
        assert!(calls[0].2["query"]
            .as_str()
            .unwrap()
            .contains("markPullRequestReadyForReview"));
        assert!(calls[1].2["query"]
            .as_str()
            .unwrap()
            .contains("enablePullRequestAutoMerge"));
        assert!(calls[1].2["query"].as_str().unwrap().contains("SQUASH"));
        assert_eq!(calls[1].2["variables"]["id"], "PR_7");
        assert_eq!(status(&db, "/api/agent-pr").unwrap()["state"], "approved");
        assert_eq!(
            status(&db, "/api/agent-pr/approve").unwrap()["state"],
            "approved"
        );
    }

    #[test]
    fn should_say_why_approval_failed_and_allow_another_try() {
        let db = database();
        report(&db, json!({})).unwrap();
        run(&db, &Fake::new(vec![(201, PR())]), 30).unwrap();
        status(&db, "/api/agent-pr/approve").unwrap();
        let github = Fake::new(vec![
            (
                200,
                json!({"errors":[{"message":"Pull request is not a draft"}]}),
            ),
            (
                200,
                json!({"errors":[{"message":"Pull request Auto merge is not allowed for this repository"}]}),
            ),
        ]);
        run(&db, &github, 40).unwrap();
        let row = status(&db, "/api/agent-pr").unwrap();
        assert_eq!(row["state"], "approve_failed");
        assert_eq!(row["error"], "Could not turn on auto-merge: Pull request Auto merge is not allowed for this repository. Allow auto-merge in the repository's settings, then approve again.");
        assert_eq!(
            status(&db, "/api/agent-pr/approve").unwrap()["state"],
            "approving"
        );
        run(
            &db,
            &Fake::new(vec![(502, json!({"message":"Bad gateway"}))]),
            50,
        )
        .unwrap();
        assert_eq!(
            status(&db, "/api/agent-pr").unwrap()["error"],
            "Could not mark it ready: GitHub answered 502: Bad gateway"
        );
        db.lock()
            .unwrap()
            .execute("UPDATE agent_prs SET node=NULL,state='approving'", [])
            .unwrap();
        run(&db, &Fake::new(vec![]), 60).unwrap();
        assert_eq!(
            status(&db, "/api/agent-pr").unwrap()["error"],
            "The pull request's GitHub id is unknown"
        );
    }

    #[test]
    fn should_refuse_reports_and_approvals_that_do_not_fit() {
        let db = database();
        assert_eq!(
            status(&db, "/api/agent-pr").unwrap(),
            json!({"job":"j","state":"none"})
        );
        assert_eq!(
            status(&db, "/api/agent-pr/approve").unwrap_err(),
            "This run has no open pull request to approve yet"
        );
        assert_eq!(
            report(&db, json!({"node_id":"other"})).unwrap_err(),
            "No job with this id belongs to this worker"
        );
        assert_eq!(
            report(&db, json!({"branch":"main"})).unwrap_err(),
            "Only xenia/ branches are pushed"
        );
        assert_eq!(
            report(&db, json!({"repo":"../x"})).unwrap_err(),
            "repo must be owner/name"
        );
        report(&db, json!({"pushed":false,"repo":null,"error":"The run made no commits, so there is nothing to push"})).unwrap();
        let row = status(&db, "/api/agent-pr").unwrap();
        assert_eq!(row["state"], "not_pushed");
        assert_eq!(
            row["error"],
            "The run made no commits, so there is nothing to push"
        );
        let watched: i64 = db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM github_watch", [], |r| r.get(0))
            .unwrap();
        assert_eq!(watched, 0);
        assert_eq!(
            handle(
                &db.lock().unwrap(),
                &Method::GET,
                "/api/agent-pr",
                &json!({}),
                1
            )
            .unwrap_err(),
            "Use POST"
        );
        assert_eq!(
            handle(
                &db.lock().unwrap(),
                &Method::POST,
                "/api/jobs",
                &json!({}),
                1
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn should_push_a_branch_with_commits_and_report_why_it_did_not_otherwise() {
        let dir = std::env::temp_dir().join(format!("xenia-agent-prs-{}", crate::id()));
        let run = |cwd: &Path, args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(cwd)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        let remote = dir.join("remote.git");
        let checkout = dir.join("checkout");
        std::fs::create_dir_all(&checkout).unwrap();
        run(
            &dir,
            &["init", "--bare", "-b", "main", remote.to_str().unwrap()],
        );
        run(&checkout, &["init", "-b", "main"]);
        run(
            &checkout,
            &[
                "-c",
                "user.email=a@b",
                "-c",
                "user.name=a",
                "commit",
                "--allow-empty",
                "-m",
                "base",
            ],
        );
        let worktree = dir.join("wt");
        run(
            &checkout,
            &[
                "worktree",
                "add",
                "-b",
                "xenia/j",
                worktree.to_str().unwrap(),
            ],
        );
        // No origin yet.
        let report = push(&worktree, &checkout, "xenia/j", "j", "node");
        assert_eq!(
            report["error"],
            "The checkout has no origin remote, so there is nowhere to push"
        );
        run(
            &checkout,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        assert_eq!(
            push(&worktree, &checkout, "xenia/j", "j", "node")["error"],
            "The checkout's origin is not a GitHub repository, so no pull request is opened"
        );
        // Why: a GitHub-looking origin whose pushes go to the local bare repository.
        run(
            &checkout,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/dalbrecht/monti.git",
            ],
        );
        run(
            &checkout,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                remote.to_str().unwrap(),
            ],
        );
        let report = push(&worktree, &checkout, "xenia/j", "j", "node");
        assert_eq!(
            report["error"],
            "The run made no commits, so there is nothing to push"
        );
        assert_eq!(report["repo"], "dalbrecht/monti");
        assert_eq!(report["base"], "main");
        run(
            &worktree,
            &[
                "-c",
                "user.email=a@b",
                "-c",
                "user.name=a",
                "commit",
                "--allow-empty",
                "-m",
                "work",
            ],
        );
        let report = push(&worktree, &checkout, "xenia/j", "j", "node");
        assert_eq!(report["pushed"], true, "{report}");
        assert_eq!(report.get("error"), None);
        run(&remote, &["rev-parse", "--verify", "refs/heads/xenia/j"]);
        run(
            &checkout,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                dir.join("missing.git").to_str().unwrap(),
            ],
        );
        run(
            &worktree,
            &[
                "-c",
                "user.email=a@b",
                "-c",
                "user.name=a",
                "commit",
                "--allow-empty",
                "-m",
                "more",
            ],
        );
        let report = push(&worktree, &checkout, "xenia/j", "j", "node");
        assert_eq!(report["pushed"], false);
        assert!(
            report["error"]
                .as_str()
                .unwrap()
                .starts_with("git push failed: "),
            "{report}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
