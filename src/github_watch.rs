//! What on GitHub needs the person: polled, because the controller sits behind Tailscale with no
//! public URL for webhooks.
//!
//! Every two minutes the controller reads the person's notifications, the review requests waiting
//! on them and the open pull requests of each watched repository, and keeps what needs them:
//! review requests, mentions, assignments, security alerts, and agent pull requests (head branch
//! `xenia/…`) that are stuck on failed checks, conflicts or requested changes. Every agent pull
//! request is also kept with its checks, review and auto-merge state. A failed pass keeps the last
//! good list and says why. See `docs/github-watch.md`.
use hyper::Method;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::time::Duration;

type Result<T> = std::result::Result<T, String>;

/// How often the watcher checks GitHub.
pub const PASS_INTERVAL: Duration = Duration::from_secs(120);
/// Below this many API calls left, a pass stops until the rate limit resets.
const RATE_FLOOR: i64 = 50;
/// The head-branch prefix Xenia gives an agent's work.
const AGENT_BRANCH_PREFIX: &str = "xenia/";
/// The most watched repositories.
const MAX_REPOS: i64 = 50;

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS github_watch(repo TEXT PRIMARY KEY, added INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS github_items(key TEXT PRIMARY KEY, kind TEXT NOT NULL, repo TEXT NOT NULL, number INTEGER, title TEXT NOT NULL, url TEXT NOT NULL, next_step TEXT NOT NULL, updated TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS github_agent_prs(repo TEXT NOT NULL, number INTEGER NOT NULL, title TEXT NOT NULL, url TEXT NOT NULL, branch TEXT NOT NULL, draft INTEGER NOT NULL, checks TEXT NOT NULL, review TEXT NOT NULL, mergeable TEXT NOT NULL, auto_merge INTEGER NOT NULL, PRIMARY KEY(repo, number));
         CREATE TABLE IF NOT EXISTS github_sync(id INTEGER PRIMARY KEY CHECK(id=1), checked INTEGER, error TEXT, remaining INTEGER, reset INTEGER);",
    )
    .map_err(|e| e.to_string())
}

/// One answer from GitHub's REST API, with the rate limit it reported.
pub struct Answer {
    pub status: u16,
    pub body: Value,
    pub remaining: Option<i64>,
    pub reset: Option<i64>,
}

/// GitHub's REST API, read-only.
pub trait GitHub {
    /// `GET https://api.github.com{path}`; an error only when GitHub could not be reached.
    fn get(&self, path: &str) -> Result<Answer>;
}

/// GitHub over HTTPS with `XENIA_GITHUB_TOKEN`.
pub struct HttpGitHub {
    pub(crate) token: String,
    pub(crate) agent: ureq::Agent,
}

impl HttpGitHub {
    /// `None` when `XENIA_GITHUB_TOKEN` is unset or empty: the watcher is off.
    pub fn from_env() -> Option<Self> {
        let token = std::env::var("XENIA_GITHUB_TOKEN").ok()?;
        if token.trim().is_empty() {
            return None;
        }
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .into();
        Some(Self {
            token: token.trim().to_owned(),
            agent,
        })
    }
}

impl GitHub for HttpGitHub {
    fn get(&self, path: &str) -> Result<Answer> {
        let response = self
            .agent
            .get(&format!("https://api.github.com{path}"))
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "xenia-github-watch")
            .call()
            .map_err(|e| format!("GitHub could not be reached: {e}"))?;
        Ok(read_answer(response))
    }
}

/// Reads a GitHub answer: its status, JSON body and rate limit.
pub fn read_answer(mut response: ureq::http::Response<ureq::Body>) -> Answer {
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<i64>().ok())
    };
    let remaining = header("x-ratelimit-remaining");
    let reset = header("x-ratelimit-reset");
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    Answer {
        status,
        body,
        remaining,
        reset,
    }
}

/// Whether the watcher is configured on this controller.
pub fn is_configured() -> bool {
    std::env::var("XENIA_GITHUB_TOKEN").is_ok_and(|token| !token.trim().is_empty())
}

fn valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let ok = |part: Option<&str>| {
        part.is_some_and(|p| {
            !p.is_empty()
                && p.len() <= 100
                && p != "."
                && p != ".."
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        })
    };
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

fn sql(error: rusqlite::Error) -> String {
    error.to_string()
}

/// `POST /api/github/attention`, `/api/github/watch` and `/api/github/unwatch`.
pub fn handle(db: &Connection, method: &Method, path: &str, v: &Value) -> Result<Option<Value>> {
    handle_with(db, method, path, v, is_configured(), crate::now())
}

pub fn handle_with(
    db: &Connection,
    method: &Method,
    path: &str,
    v: &Value,
    configured: bool,
    at: i64,
) -> Result<Option<Value>> {
    if !path.starts_with("/api/github/") || path.starts_with("/api/github-runners") {
        return Ok(None);
    }
    if method != Method::POST {
        return Err("Use POST".into());
    }
    match path {
        "/api/github/attention" => attention(db, configured).map(Some),
        "/api/github/watch" | "/api/github/unwatch" => {
            let repo = v["repo"].as_str().unwrap_or("").trim();
            if !valid_repo(repo) {
                return Err("Name a repository as owner/name".into());
            }
            if path.ends_with("/unwatch") {
                db.execute(
                    "DELETE FROM github_watch WHERE repo=?1 COLLATE NOCASE",
                    [repo],
                )
                .map_err(sql)?;
                db.execute(
                    "DELETE FROM github_items WHERE repo=?1 COLLATE NOCASE",
                    [repo],
                )
                .map_err(sql)?;
                db.execute(
                    "DELETE FROM github_agent_prs WHERE repo=?1 COLLATE NOCASE",
                    [repo],
                )
                .map_err(sql)?;
            } else {
                let count: i64 = db
                    .query_row("SELECT count(*) FROM github_watch", [], |r| r.get(0))
                    .map_err(sql)?;
                if count >= MAX_REPOS {
                    return Err(format!("Watch at most {MAX_REPOS} repositories"));
                }
                db.execute(
                    "INSERT OR IGNORE INTO github_watch(repo, added) VALUES(?1, ?2)",
                    params![repo, at],
                )
                .map_err(sql)?;
            }
            attention(db, configured).map(Some)
        }
        _ => Ok(None),
    }
}

fn attention(db: &Connection, configured: bool) -> Result<Value> {
    let repos = crate::list_params(
        db,
        "SELECT repo FROM github_watch ORDER BY repo COLLATE NOCASE",
        &["repo"],
        [],
    )?;
    let repos: Vec<Value> = repos
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| r["repo"].clone())
        .collect();
    let items = crate::list_params(
        db,
        "SELECT key,kind,repo,number,title,url,next_step,updated FROM github_items ORDER BY updated DESC",
        &["key", "kind", "repo", "number", "title", "url", "next_step", "updated"],
        [],
    )?;
    let mut prs = crate::list_params(
        db,
        "SELECT repo,number,title,url,branch,draft,checks,review,mergeable,auto_merge FROM github_agent_prs ORDER BY repo,number DESC",
        &["repo", "number", "title", "url", "branch", "draft", "checks", "review", "mergeable", "auto_merge"],
        [],
    )?;
    for pr in prs.as_array_mut().into_iter().flatten() {
        pr["draft"] = json!(pr["draft"] == json!(1));
        pr["auto_merge"] = json!(pr["auto_merge"] == json!(1));
    }
    let sync = crate::list_params(
        db,
        "SELECT checked,error,remaining,reset FROM github_sync WHERE id=1",
        &["checked", "error", "remaining", "reset"],
        [],
    )?;
    let sync = sync
        .as_array()
        .and_then(|rows| rows.first().cloned())
        .unwrap_or(json!({"checked":null,"error":null,"remaining":null,"reset":null}));
    Ok(json!({
        "configured": configured,
        "checked": sync["checked"],
        "error": sync["error"],
        "rate": {"remaining": sync["remaining"], "reset": sync["reset"]},
        "repos": repos,
        "items": items,
        "agent_prs": prs,
    }))
}

/// One thing on GitHub that needs the person.
#[derive(Debug, PartialEq)]
struct Item {
    key: String,
    kind: &'static str,
    repo: String,
    number: Option<i64>,
    title: String,
    url: String,
    next_step: String,
    updated: String,
}

/// An agent's pull request and where it stands.
#[derive(Debug, PartialEq)]
struct AgentPr {
    repo: String,
    number: i64,
    title: String,
    url: String,
    branch: String,
    draft: bool,
    checks: &'static str,
    review: &'static str,
    mergeable: String,
    auto_merge: bool,
}

/// Calls GitHub, stopping the pass when the rate limit runs low or GitHub refuses.
struct Session<'a> {
    github: &'a dyn GitHub,
    remaining: Option<i64>,
    reset: Option<i64>,
}

impl Session<'_> {
    fn get(&mut self, path: &str) -> Result<Answer> {
        if self.remaining.is_some_and(|left| left < RATE_FLOOR) {
            return Err(format!(
                "GitHub's rate limit is nearly used up; checking again after it resets{}",
                self.reset
                    .map(|reset| format!(" (at {reset})"))
                    .unwrap_or_default()
            ));
        }
        let answer = self.github.get(path)?;
        if answer.remaining.is_some() {
            self.remaining = answer.remaining;
            self.reset = answer.reset;
        }
        Ok(answer)
    }

    /// A successful JSON answer, or why not.
    fn json(&mut self, path: &str) -> Result<Value> {
        let answer = self.get(path)?;
        match answer.status {
            200..=299 => Ok(answer.body),
            401 => Err("GitHub refused XENIA_GITHUB_TOKEN; issue a new token".into()),
            status => Err(format!(
                "GitHub answered {status} for {path}: {}",
                answer.body["message"].as_str().unwrap_or("no message")
            )),
        }
    }
}

/// `https://api.github.com/repos/o/r/pulls/7` → `https://github.com/o/r/pull/7`.
fn html_url(api_url: &str, repo: &str) -> String {
    match api_url.strip_prefix("https://api.github.com/repos/") {
        Some(rest) => format!(
            "https://github.com/{}",
            rest.replacen("/pulls/", "/pull/", 1)
        ),
        None => format!("https://github.com/{repo}"),
    }
}

fn number_from(url: &str) -> Option<i64> {
    url.rsplit('/').next().and_then(|n| n.parse().ok())
}

fn notification_items(body: &Value, watched: &[String]) -> Vec<Item> {
    let mut items = Vec::new();
    for note in body.as_array().into_iter().flatten() {
        let repo = note["repository"]["full_name"].as_str().unwrap_or("");
        if !watched.iter().any(|w| w.eq_ignore_ascii_case(repo)) {
            continue;
        }
        let (kind, next_step) = match note["reason"].as_str().unwrap_or("") {
            "mention" | "team_mention" => ("mention", "Read the thread and reply."),
            "assign" => ("assigned", "Pick it up, or assign someone else."),
            "security_alert" => (
                "security_alert",
                "Open the alert and update the dependency.",
            ),
            _ => continue,
        };
        let api_url = note["subject"]["url"].as_str().unwrap_or("");
        let url = if kind == "security_alert" && api_url.is_empty() {
            format!("https://github.com/{repo}/security")
        } else {
            html_url(api_url, repo)
        };
        items.push(Item {
            key: format!("n:{}", note["id"].as_str().unwrap_or("")),
            kind,
            repo: repo.to_owned(),
            number: number_from(api_url),
            title: note["subject"]["title"].as_str().unwrap_or("").to_owned(),
            url,
            next_step: next_step.into(),
            updated: note["updated_at"].as_str().unwrap_or("").to_owned(),
        });
    }
    items
}

fn review_request_items(body: &Value, watched: &[String]) -> Vec<Item> {
    let mut items = Vec::new();
    for issue in body["items"].as_array().into_iter().flatten() {
        let url = issue["html_url"].as_str().unwrap_or("");
        let repo = url
            .strip_prefix("https://github.com/")
            .and_then(|rest| rest.split("/pull/").next())
            .unwrap_or("");
        if !watched.iter().any(|w| w.eq_ignore_ascii_case(repo)) {
            continue;
        }
        items.push(Item {
            key: format!("review:{repo}#{}", issue["number"]),
            kind: "review_requested",
            repo: repo.to_owned(),
            number: issue["number"].as_i64(),
            title: issue["title"].as_str().unwrap_or("").to_owned(),
            url: url.to_owned(),
            next_step: "Review the pull request.".into(),
            updated: issue["updated_at"].as_str().unwrap_or("").to_owned(),
        });
    }
    items
}

/// `failed`, `pending`, `passed` or `none`, from a commit's check runs.
fn checks_state(body: &Value) -> &'static str {
    let runs = body["check_runs"].as_array().cloned().unwrap_or_default();
    if runs.is_empty() {
        return "none";
    }
    let failed = [
        "failure",
        "timed_out",
        "cancelled",
        "action_required",
        "startup_failure",
    ];
    if runs
        .iter()
        .any(|run| failed.contains(&run["conclusion"].as_str().unwrap_or("")))
    {
        "failed"
    } else if runs.iter().any(|run| run["status"] != "completed") {
        "pending"
    } else {
        "passed"
    }
}

/// `changes_requested`, `approved` or `none`, from each reviewer's latest deciding review.
fn review_state(body: &Value) -> &'static str {
    let mut latest: Vec<(String, String)> = Vec::new();
    for review in body.as_array().into_iter().flatten() {
        let state = review["state"].as_str().unwrap_or("");
        if !["APPROVED", "CHANGES_REQUESTED", "DISMISSED"].contains(&state) {
            continue;
        }
        let user = review["user"]["login"].as_str().unwrap_or("").to_owned();
        latest.retain(|(who, _)| *who != user);
        latest.push((user, state.to_owned()));
    }
    if latest.iter().any(|(_, s)| s == "CHANGES_REQUESTED") {
        "changes_requested"
    } else if latest.iter().any(|(_, s)| s == "APPROVED") {
        "approved"
    } else {
        "none"
    }
}

fn agent_prs(session: &mut Session, repo: &str) -> Result<Vec<AgentPr>> {
    let pulls = session.json(&format!("/repos/{repo}/pulls?state=open&per_page=50"))?;
    let mut found = Vec::new();
    for pull in pulls.as_array().into_iter().flatten() {
        let branch = pull["head"]["ref"].as_str().unwrap_or("");
        if !branch.starts_with(AGENT_BRANCH_PREFIX) {
            continue;
        }
        let number = pull["number"].as_i64().unwrap_or(0);
        let sha = pull["head"]["sha"].as_str().unwrap_or("");
        // Why: only the single-PR endpoint computes mergeable_state.
        let detail = session.json(&format!("/repos/{repo}/pulls/{number}"))?;
        let checks = session.json(&format!(
            "/repos/{repo}/commits/{sha}/check-runs?per_page=100"
        ))?;
        let reviews = session.json(&format!(
            "/repos/{repo}/pulls/{number}/reviews?per_page=100"
        ))?;
        found.push(AgentPr {
            repo: repo.to_owned(),
            number,
            title: pull["title"].as_str().unwrap_or("").to_owned(),
            url: pull["html_url"].as_str().unwrap_or("").to_owned(),
            branch: branch.to_owned(),
            draft: pull["draft"] == true,
            checks: checks_state(&checks),
            review: review_state(&reviews),
            mergeable: detail["mergeable_state"]
                .as_str()
                .unwrap_or("unknown")
                .to_owned(),
            auto_merge: !detail["auto_merge"].is_null(),
        });
    }
    Ok(found)
}

/// An agent pull request that cannot merge until someone acts, with what to do.
fn blocked_item(pr: &AgentPr) -> Option<Item> {
    let next_step = if pr.checks == "failed" {
        "Checks failed: open the failing check, or send the agent the failure."
    } else if pr.mergeable == "dirty" {
        "It has conflicts: ask the agent to rebase its branch."
    } else if pr.review == "changes_requested" {
        "Changes were requested: send the agent the review."
    } else {
        return None;
    };
    Some(Item {
        key: format!("blocked:{}#{}", pr.repo, pr.number),
        kind: "agent_pr_blocked",
        repo: pr.repo.clone(),
        number: Some(pr.number),
        title: pr.title.clone(),
        url: pr.url.clone(),
        next_step: next_step.into(),
        updated: String::new(),
    })
}

/// One check of GitHub. The database is locked only to read the watch list and to save results,
/// never across a call to GitHub.
pub fn pass(db: &crate::Db, github: &dyn GitHub, at: i64) -> Result<()> {
    let watched: Vec<String> = {
        let db = db.lock().map_err(|e| e.to_string())?;
        let rows = crate::list_params(&db, "SELECT repo FROM github_watch", &["repo"], [])?;
        rows.as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["repo"].as_str().map(str::to_owned))
            .collect()
    };
    let mut session = Session {
        github,
        remaining: None,
        reset: None,
    };
    let mut items = Vec::new();
    let mut prs = Vec::new();
    let mut problems = Vec::new();
    if !watched.is_empty() {
        match session
            .json("/search/issues?q=is%3Aopen+is%3Apr+review-requested%3A%40me&per_page=50")
        {
            Ok(body) => items.extend(review_request_items(&body, &watched)),
            Err(error) => problems.push(error),
        }
        match session.get("/notifications?participating=true&per_page=50") {
            Ok(answer) if (200..300).contains(&answer.status) => {
                items.extend(notification_items(&answer.body, &watched));
            }
            Ok(answer) if answer.status == 403 => problems.push(
                "This token cannot read notifications, so mentions, assignments and security alerts are not shown; use a classic token with the notifications scope".into(),
            ),
            Ok(answer) => problems.push(format!("GitHub answered {} for notifications", answer.status)),
            Err(error) => problems.push(error),
        }
        for repo in &watched {
            match agent_prs(&mut session, repo) {
                Ok(found) => prs.extend(found),
                Err(error) => problems.push(format!("{repo}: {error}")),
            }
        }
    }
    items.extend(prs.iter().filter_map(blocked_item));
    // Why: a review request also arrives as a notification; keep one item per pull request.
    let mut seen = std::collections::HashSet::new();
    items.retain(|item| match item.number {
        Some(number) if item.kind != "agent_pr_blocked" => {
            seen.insert((item.repo.to_lowercase(), number, item.kind))
        }
        _ => true,
    });
    let error = (!problems.is_empty()).then(|| problems.join(". "));
    let unreachable = problems.len() >= 2 + watched.len();
    let db = db.lock().map_err(|e| e.to_string())?;
    let tx = db.unchecked_transaction().map_err(sql)?;
    // Why: when nothing answered, the last good list is better than an empty one.
    if !unreachable {
        tx.execute("DELETE FROM github_items", []).map_err(sql)?;
        tx.execute("DELETE FROM github_agent_prs", [])
            .map_err(sql)?;
        for item in &items {
            tx.execute(
                "INSERT OR REPLACE INTO github_items(key,kind,repo,number,title,url,next_step,updated) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![item.key, item.kind, item.repo, item.number, item.title, item.url, item.next_step, item.updated],
            )
            .map_err(sql)?;
        }
        for pr in &prs {
            tx.execute(
                "INSERT OR REPLACE INTO github_agent_prs(repo,number,title,url,branch,draft,checks,review,mergeable,auto_merge) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![pr.repo, pr.number, pr.title, pr.url, pr.branch, pr.draft, pr.checks, pr.review, pr.mergeable, pr.auto_merge],
            )
            .map_err(sql)?;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO github_sync(id,checked,error,remaining,reset) VALUES(1,?1,?2,?3,?4)",
        params![at, error, session.remaining, session.reset],
    )
    .map_err(sql)?;
    tx.commit().map_err(sql)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    struct Fake {
        answers: HashMap<String, (u16, Value)>,
        remaining: i64,
        calls: Mutex<Vec<String>>,
    }

    impl GitHub for Fake {
        fn get(&self, path: &str) -> Result<Answer> {
            self.calls.lock().unwrap().push(path.to_owned());
            let (status, body) = self
                .answers
                .get(path)
                .cloned()
                .unwrap_or((404, json!({"message":"Not Found"})));
            Ok(Answer {
                status,
                body,
                remaining: Some(self.remaining),
                reset: Some(9_999),
            })
        }
    }

    fn database() -> crate::Db {
        let db = Connection::open_in_memory().unwrap();
        setup(&db).unwrap();
        Arc::new(Mutex::new(db))
    }

    fn post(db: &crate::Db, path: &str, v: Value) -> Result<Value> {
        handle_with(&db.lock().unwrap(), &Method::POST, path, &v, true, 100).map(Option::unwrap)
    }

    fn github() -> Fake {
        let mut answers = HashMap::new();
        answers.insert(
            "/search/issues?q=is%3Aopen+is%3Apr+review-requested%3A%40me&per_page=50".into(),
            (200, json!({"items":[
                {"number":5,"title":"Tidy docs","html_url":"https://github.com/dalbrecht/monti/pull/5","updated_at":"2026-12-07T10:00:00Z"},
                {"number":9,"title":"Elsewhere","html_url":"https://github.com/other/repo/pull/9","updated_at":"2026-12-07T10:00:00Z"}
            ]})),
        );
        answers.insert(
            "/notifications?participating=true&per_page=50".into(),
            (200, json!([
                {"id":"1","reason":"mention","updated_at":"2026-12-07T11:00:00Z","repository":{"full_name":"dalbrecht/monti"},"subject":{"title":"Why is CI red?","url":"https://api.github.com/repos/dalbrecht/monti/issues/12"}},
                {"id":"2","reason":"security_alert","updated_at":"2026-12-07T09:00:00Z","repository":{"full_name":"dalbrecht/monti"},"subject":{"title":"rustls advisory","url":null}},
                {"id":"3","reason":"subscribed","updated_at":"2026-12-07T09:00:00Z","repository":{"full_name":"dalbrecht/monti"},"subject":{"title":"Noise","url":null}},
                {"id":"4","reason":"review_requested","updated_at":"2026-12-07T09:00:00Z","repository":{"full_name":"dalbrecht/monti"},"subject":{"title":"Tidy docs","url":"https://api.github.com/repos/dalbrecht/monti/pulls/5"}}
            ])),
        );
        answers.insert(
            "/repos/dalbrecht/monti/pulls?state=open&per_page=50".into(),
            (200, json!([
                {"number":40,"title":"Agent: fix board","html_url":"https://github.com/dalbrecht/monti/pull/40","draft":false,"head":{"ref":"xenia/j1","sha":"aaa"}},
                {"number":41,"title":"Agent: docs","html_url":"https://github.com/dalbrecht/monti/pull/41","draft":true,"head":{"ref":"xenia/j2","sha":"bbb"}},
                {"number":42,"title":"Human branch","html_url":"https://github.com/dalbrecht/monti/pull/42","draft":false,"head":{"ref":"feature/x","sha":"ccc"}}
            ])),
        );
        answers.insert(
            "/repos/dalbrecht/monti/pulls/40".into(),
            (
                200,
                json!({"mergeable_state":"blocked","auto_merge":{"merge_method":"squash"}}),
            ),
        );
        answers.insert(
            "/repos/dalbrecht/monti/pulls/41".into(),
            (200, json!({"mergeable_state":"dirty","auto_merge":null})),
        );
        answers.insert(
            "/repos/dalbrecht/monti/commits/aaa/check-runs?per_page=100".into(),
            (200, json!({"check_runs":[{"status":"completed","conclusion":"success"},{"status":"completed","conclusion":"failure"}]})),
        );
        answers.insert(
            "/repos/dalbrecht/monti/commits/bbb/check-runs?per_page=100".into(),
            (
                200,
                json!({"check_runs":[{"status":"in_progress","conclusion":null}]}),
            ),
        );
        answers.insert(
            "/repos/dalbrecht/monti/pulls/40/reviews?per_page=100".into(),
            (200, json!([{"user":{"login":"don"},"state":"CHANGES_REQUESTED"},{"user":{"login":"don"},"state":"APPROVED"}])),
        );
        answers.insert(
            "/repos/dalbrecht/monti/pulls/41/reviews?per_page=100".into(),
            (200, json!([])),
        );
        Fake {
            answers,
            remaining: 4_000,
            calls: Mutex::new(Vec::new()),
        }
    }

    #[test]
    fn should_list_what_needs_the_person_in_watched_repositories_only() {
        let db = database();
        post(&db, "/api/github/watch", json!({"repo":"dalbrecht/monti"})).unwrap();
        pass(&db, &github(), 500).unwrap();
        let view = post(&db, "/api/github/attention", json!({})).unwrap();
        let kinds: Vec<(String, String)> = view["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                (
                    i["kind"].as_str().unwrap().into(),
                    i["title"].as_str().unwrap().into(),
                )
            })
            .collect();
        assert!(kinds.contains(&("review_requested".into(), "Tidy docs".into())));
        assert!(kinds.contains(&("mention".into(), "Why is CI red?".into())));
        assert!(kinds.contains(&("security_alert".into(), "rustls advisory".into())));
        assert!(kinds.contains(&("agent_pr_blocked".into(), "Agent: fix board".into())));
        assert!(kinds.contains(&("agent_pr_blocked".into(), "Agent: docs".into())));
        assert!(!kinds.iter().any(|(_, t)| t == "Elsewhere" || t == "Noise"));
        let mention = view["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["kind"] == "mention")
            .unwrap();
        assert_eq!(
            mention["url"],
            "https://github.com/dalbrecht/monti/issues/12"
        );
        assert_eq!(view["checked"], 500);
        assert_eq!(view["error"], Value::Null);
        assert_eq!(view["rate"]["remaining"], 4_000);
    }

    #[test]
    fn should_keep_every_agent_pull_request_with_checks_review_and_auto_merge() {
        let db = database();
        post(&db, "/api/github/watch", json!({"repo":"dalbrecht/monti"})).unwrap();
        pass(&db, &github(), 500).unwrap();
        let view = post(&db, "/api/github/attention", json!({})).unwrap();
        let prs = view["agent_prs"].as_array().unwrap();
        assert_eq!(prs.len(), 2);
        assert_eq!(prs[0]["number"], 41);
        assert_eq!(prs[0]["checks"], "pending");
        assert_eq!(prs[0]["mergeable"], "dirty");
        assert_eq!(prs[0]["draft"], true);
        assert_eq!(prs[1]["checks"], "failed");
        assert_eq!(prs[1]["review"], "approved");
        assert_eq!(prs[1]["auto_merge"], true);
        let blocked: Vec<&str> = view["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["kind"] == "agent_pr_blocked")
            .map(|i| i["next_step"].as_str().unwrap())
            .collect();
        assert!(blocked.iter().any(|s| s.starts_with("Checks failed")));
        assert!(blocked.iter().any(|s| s.starts_with("It has conflicts")));
    }

    #[test]
    fn should_keep_the_last_list_when_github_cannot_be_reached() {
        let db = database();
        post(&db, "/api/github/watch", json!({"repo":"dalbrecht/monti"})).unwrap();
        pass(&db, &github(), 500).unwrap();
        let down = Fake {
            answers: HashMap::new(),
            remaining: 4_000,
            calls: Mutex::new(Vec::new()),
        };
        pass(&db, &down, 620).unwrap();
        let view = post(&db, "/api/github/attention", json!({})).unwrap();
        assert!(!view["items"].as_array().unwrap().is_empty());
        assert_eq!(view["checked"], 620);
        assert!(view["error"].as_str().unwrap().contains("404"));
    }

    #[test]
    fn should_stop_a_pass_when_the_rate_limit_runs_low() {
        let db = database();
        post(&db, "/api/github/watch", json!({"repo":"dalbrecht/monti"})).unwrap();
        let mut low = github();
        low.remaining = 10;
        pass(&db, &low, 500).unwrap();
        assert_eq!(low.calls.lock().unwrap().len(), 1);
        let view = post(&db, "/api/github/attention", json!({})).unwrap();
        assert!(view["error"].as_str().unwrap().contains("rate limit"));
    }

    #[test]
    fn should_say_when_the_token_cannot_read_notifications() {
        let db = database();
        post(&db, "/api/github/watch", json!({"repo":"dalbrecht/monti"})).unwrap();
        let mut fine_grained = github();
        fine_grained.answers.insert(
            "/notifications?participating=true&per_page=50".into(),
            (
                403,
                json!({"message":"Resource not accessible by personal access token"}),
            ),
        );
        pass(&db, &fine_grained, 500).unwrap();
        let view = post(&db, "/api/github/attention", json!({})).unwrap();
        assert!(view["error"]
            .as_str()
            .unwrap()
            .contains("cannot read notifications"));
        assert!(view["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["kind"] == "review_requested"));
    }

    #[test]
    fn should_validate_and_edit_the_watch_list() {
        let db = database();
        for bad in ["monti", "a/b/c", "../x", "a/..", "a b/c", ""] {
            assert!(
                post(&db, "/api/github/watch", json!({"repo":bad})).is_err(),
                "{bad}"
            );
        }
        post(&db, "/api/github/watch", json!({"repo":"dalbrecht/xenia"})).unwrap();
        let view = post(&db, "/api/github/watch", json!({"repo":"dalbrecht/monti"})).unwrap();
        assert_eq!(view["repos"], json!(["dalbrecht/monti", "dalbrecht/xenia"]));
        assert_eq!(view["configured"], true);
        pass(&db, &github(), 500).unwrap();
        let view = post(
            &db,
            "/api/github/unwatch",
            json!({"repo":"dalbrecht/monti"}),
        )
        .unwrap();
        assert_eq!(view["repos"], json!(["dalbrecht/xenia"]));
        assert!(view["items"].as_array().unwrap().is_empty());
        assert!(view["agent_prs"].as_array().unwrap().is_empty());
        assert!(handle_with(
            &db.lock().unwrap(),
            &Method::POST,
            "/api/github-runners",
            &json!({}),
            true,
            1
        )
        .unwrap()
        .is_none());
    }

    #[test]
    fn should_report_nothing_watched_without_calling_github() {
        let db = database();
        let quiet = github();
        pass(&db, &quiet, 500).unwrap();
        assert!(quiet.calls.lock().unwrap().is_empty());
        let view = handle_with(
            &db.lock().unwrap(),
            &Method::POST,
            "/api/github/attention",
            &json!({}),
            false,
            1,
        )
        .unwrap()
        .unwrap();
        assert_eq!(view["configured"], false);
        assert_eq!(view["checked"], 500);
    }
}
