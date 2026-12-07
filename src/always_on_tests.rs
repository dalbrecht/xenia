use super::*;
use crate::always_on as aon;

fn database() -> Connection {
    crate::setup(":memory:").unwrap()
}
fn api(db: &Connection, path: &str, v: Value) -> Value {
    aon::handle(db, &Method::POST, &format!("/api/agents/{path}"), &v)
        .unwrap()
        .unwrap()
}
fn agent(db: &Connection, p: Value) -> String {
    db.execute(
        "INSERT OR IGNORE INTO projects VALUES('p','example','repo')",
        [],
    )
    .unwrap();
    api(db,"create",json!({"project_id":"p","name":"CI watcher","runner":"codex","instructions":"Check CI and report meaningful changes","policy":p}))["id"].as_str().unwrap().into()
}
fn task(db: &Connection, aid: &str) -> String {
    api(
        db,
        "task",
        json!({"agent_id":aid,"objective":"Watch CI","request_id":id()}),
    )["id"]
        .as_str()
        .unwrap()
        .into()
}
fn state(db: &Connection, tid: &str) -> String {
    db.query_row("SELECT state FROM agent_tasks WHERE id=?1", [tid], |r| {
        r.get(0)
    })
    .unwrap()
}
fn start(db: &Connection, tid: &str) -> (String, Value) {
    aon::tick(db).unwrap();
    let jid: String = db
        .query_row(
            "SELECT job_id FROM agent_runs WHERE task_id=?1 ORDER BY rowid DESC LIMIT 1",
            [tid],
            |r| r.get(0),
        )
        .unwrap();
    db.execute("INSERT OR REPLACE INTO nodes(id,name,capacity,last_seen,runners,instance_id) VALUES('node','node',2,?1,'[\"codex\"]','instance')",[now()]).unwrap();
    db.execute(
        "UPDATE jobs SET state='running',node_id='node' WHERE id=?1",
        [&jid],
    )
    .unwrap();
    let mut response = json!({"prompt":"event data"});
    aon::claim(db, &jid, "node", "instance", &mut response).unwrap();
    (jid, response)
}
fn finish(db: &Connection, jid: &str, outcome: &str) {
    let tx = db.unchecked_transaction().unwrap();
    tx.execute("UPDATE jobs SET state=?1,session_id='provider-session',worktree='/tmp/fixture-worktree',branch='fixture' WHERE id=?2",params![outcome,jid]).unwrap();
    aon::settle(&tx, jid, outcome).unwrap();
    tx.commit().unwrap();
}
fn capability(response: &Value) -> &str {
    response["agent"]["token"].as_str().unwrap()
}

#[test]
fn durable_cycle_stages_memory_timer_wait_and_outcome_once() {
    let db = database();
    let aid = agent(&db, json!({"min_wake_seconds":1}));
    let tid = task(&db, &aid);
    let (jid, response) = start(&db, &tid);
    let token = capability(&response);
    let write = json!({"action":"memory.write","request_id":"progress-1","key":"progress","body":"CI is pending","version":0});
    aon::tool(&db, token, &write).unwrap();
    assert_eq!(aon::tool(&db, token, &write).unwrap()["version"], 1);
    let mut changed = write.clone();
    changed["body"] = json!("changed");
    assert!(aon::tool(&db, token, &changed).is_err());
    let due = now() + 10;
    aon::tool(
        &db,
        token,
        &json!({"action":"timer.create","request_id":"check","due":due}),
    )
    .unwrap();
    assert_eq!(
        api(&db, "detail", json!({"id":tid}))["memory"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    finish(&db, &jid, "succeeded");
    aon::settle(&db, &jid, "succeeded").unwrap();
    assert_eq!(state(&db, &tid), "sleeping");
    let detail = api(&db, "detail", json!({"id":tid}));
    assert_eq!(detail["memory"][0]["version"], 1);
    assert_eq!(detail["timers"].as_array().unwrap().len(), 1);
    assert!(aon::tool(&db, token, &json!({"action":"memory.read"})).is_err());
    db.execute("UPDATE agent_timers SET due=?1", [now() - 1])
        .unwrap();
    db.execute("UPDATE agent_runs SET created=?1", [now() - 2])
        .unwrap();
    let (second, response) = start(&db, &tid);
    let token = capability(&response);
    assert!(response["prompt"]
        .as_str()
        .unwrap()
        .contains("CI is pending"));
    aon::tool(&db,token,&json!({"action":"wait","kind":"question","details":{"question":"Continue after CI failure?"},"request_id":"question"})).unwrap();
    finish(&db, &second, "succeeded");
    assert_eq!(state(&db, &tid), "waiting");
    let wait = api(&db, "detail", json!({"id":tid}))["waits"][0]["id"].clone();
    api(&db, "answer", json!({"id":wait,"answer":"yes"}));
    api(&db, "answer", json!({"id":wait,"answer":"yes"}));
    assert!(aon::handle(
        &db,
        &Method::POST,
        "/api/agents/answer",
        &json!({"id":wait,"answer":"different"})
    )
    .is_err());
    db.execute("UPDATE agent_runs SET created=?1", [now() - 2])
        .unwrap();
    let (third, response) = start(&db, &tid);
    let token = capability(&response);
    aon::tool(
        &db,
        token,
        &json!({"action":"send","body":"CI recovered","request_id":"outcome"}),
    )
    .unwrap();
    aon::tool(
        &db,
        token,
        &json!({"action":"complete","request_id":"done"}),
    )
    .unwrap();
    finish(&db, &third, "succeeded");
    assert_eq!(state(&db, &tid), "completed");
    assert_eq!(api(&db, "outbox", json!({})).as_array().unwrap().len(), 2);
    let attached: i64 = db
        .query_row(
            "SELECT count(*) FROM inbox_events WHERE state='attached'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(attached, 0);
}

#[test]
fn source_credentials_are_agent_scoped_and_replay_content_is_checked() {
    let db = database();
    let aid = agent(&db, json!({}));
    let tid = task(&db, &aid);
    let other = agent(&db, json!({}));
    let other_task = task(&db, &other);
    let source = api(&db, "source", json!({"agent_id":aid,"name":"CI"}));
    let token = source["token"].as_str().unwrap();
    let event = json!({"task_id":tid,"source_id":"delivery-1","payload":{"state":"green"}});
    let first = aon::ingest(&db, token, &event).unwrap();
    let second = aon::ingest(&db, token, &event).unwrap();
    assert_eq!(first["id"], second["id"]);
    let mut changed = event.clone();
    changed["payload"] = json!({"state":"red"});
    assert!(aon::ingest(&db, token, &changed).is_err());
    changed = event.clone();
    changed["task_id"] = json!(other_task);
    assert!(aon::ingest(&db, token, &changed).is_err());
    assert!(aon::tool(&db, token, &json!({"action":"memory.read"})).is_err());
    api(&db, "revoke-source", json!({"id":source["id"]}));
    assert!(aon::ingest(&db, token, &event).is_err());
}

#[test]
fn failures_uncertainty_and_effect_conflicts_do_not_publish_success() {
    for outcome in ["failed", "canceled", "interrupted"] {
        let db = database();
        let aid = agent(&db, json!({}));
        let tid = task(&db, &aid);
        let (jid, r) = start(&db, &tid);
        aon::tool(&db,capability(&r),&json!({"action":"memory.write","request_id":"checkpoint","key":"progress","body":"Investigation in progress; not verified","version":0})).unwrap();
        aon::tool(
            &db,
            capability(&r),
            &json!({"action":"send","body":"must not send","request_id":"send"}),
        )
        .unwrap();
        finish(&db, &jid, outcome);
        assert_eq!(state(&db, &tid), "blocked");
        let checkpoint = api(&db, "detail", json!({"id":tid}))["memory"][0].clone();
        assert_eq!(
            checkpoint["body"],
            "Investigation in progress; not verified"
        );
        assert_eq!(checkpoint["author_state"], outcome);
        assert!(!api(&db, "outbox", json!({}))
            .to_string()
            .contains("must not send"));
        aon::tick(&db).unwrap();
        assert_eq!(state(&db, &tid), "blocked");
    }
    let db = database();
    let aid = agent(&db, json!({}));
    let tid = task(&db, &aid);
    let (jid, r) = start(&db, &tid);
    aon::tool(&db,capability(&r),&json!({"action":"memory.write","request_id":"memory","key":"progress","body":"first","version":0})).unwrap();
    aon::tool(
        &db,
        capability(&r),
        &json!({"action":"send","request_id":"outcome","body":"must not publish failed effects"}),
    )
    .unwrap();
    aon::tool(
        &db,
        capability(&r),
        &json!({"action":"timer.create","request_id":"timer","due":now()+10}),
    )
    .unwrap();
    // Simulate operator-created timers consuming the remaining capacity while
    // this run is active. The failed batch must not poison report replay.
    for _ in 0..64 {
        api(&db, "timer", json!({"task_id":tid,"due":now()+100}));
    }
    finish(&db, &jid, "succeeded");
    assert_eq!(state(&db, &tid), "blocked");
    assert_eq!(
        api(&db, "detail", json!({"id":tid}))["memory"][0]["body"],
        "first"
    );
    assert!(!api(&db, "outbox", json!({}))
        .to_string()
        .contains("must not publish failed effects"));
}

#[test]
fn paused_agents_budgets_and_canceled_tasks_do_not_launch() {
    let db = database();
    let aid = agent(&db, json!({"max_runs_per_day":1,"min_wake_seconds":1}));
    let tid = task(&db, &aid);
    api(&db, "pause", json!({"id":aid,"paused":true}));
    aon::tick(&db).unwrap();
    assert_eq!(state(&db, &tid), "idle");
    api(&db, "pause", json!({"id":aid,"paused":false}));
    let (jid, r) = start(&db, &tid);
    api(&db, "pause", json!({"id":aid,"paused":true}));
    assert!(aon::tool(
        &db,
        capability(&r),
        &json!({"action":"complete","request_id":"done"})
    )
    .is_err());
    finish(&db, &jid, "succeeded");
    api(&db, "pause", json!({"id":aid,"paused":false}));
    api(
        &db,
        "event",
        json!({"task_id":tid,"source_id":"next","payload":"next"}),
    );
    aon::tick(&db).unwrap();
    assert_eq!(state(&db, &tid), "budget_exhausted");
    api(&db, "cancel-task", json!({"id":tid}));
    aon::tick(&db).unwrap();
    assert_eq!(state(&db, &tid), "canceled");
}

#[test]
fn unknown_jobs_block_replay_and_fence_run_capabilities() {
    let db = database();
    let aid = agent(&db, json!({}));
    let tid = task(&db, &aid);
    let (jid, r) = start(&db, &tid);
    db.execute("UPDATE jobs SET state='unknown' WHERE id=?1", [&jid])
        .unwrap();
    aon::tick(&db).unwrap();
    assert_eq!(state(&db, &tid), "blocked");
    assert!(aon::tool(&db, capability(&r), &json!({"action":"memory.read"})).is_err());
    assert!(aon::handle(
        &db,
        &Method::POST,
        "/api/agents/new-session",
        &json!({"id":tid})
    )
    .is_err());
}

#[test]
fn overdue_schedules_coalesce_and_waits_expire() {
    let db = database();
    let aid = agent(&db, json!({"min_wake_seconds":1}));
    let tid = task(&db, &aid);
    api(
        &db,
        "timer",
        json!({"task_id":tid,"due":now(),"every_seconds":60}),
    );
    db.execute("UPDATE agent_timers SET due=?1", [now() - 3600])
        .unwrap();
    aon::tick(&db).unwrap();
    aon::tick(&db).unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM inbox_events WHERE source LIKE 'timer:%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
    let due: i64 = db
        .query_row("SELECT due FROM agent_timers", [], |r| r.get(0))
        .unwrap();
    assert!(due > now());
}

#[test]
fn shared_agent_notes_cross_tasks_but_not_agent_boundaries() {
    let db = database();
    let aid = agent(&db, json!({"min_wake_seconds":1}));
    let tid = task(&db, &aid);
    let (jid, r) = start(&db, &tid);
    aon::tool(&db,capability(&r),&json!({"action":"memory.write","scope":"agent","key":"preferences","body":"Report only meaningful changes","version":0,"request_id":"note"})).unwrap();
    finish(&db, &jid, "succeeded");
    db.execute("UPDATE agent_runs SET created=?1", [now() - 2])
        .unwrap();
    let second = task(&db, &aid);
    let (_, r) = start(&db, &second);
    let notes = aon::tool(
        &db,
        capability(&r),
        &json!({"action":"memory.read","scope":"agent"}),
    )
    .unwrap();
    assert_eq!(notes[0]["body"], "Report only meaningful changes");
    assert!(aon::tool(
        &db,
        capability(&r),
        &json!({"action":"memory.read","scope":"task"})
    )
    .unwrap()
    .as_array()
    .unwrap()
    .is_empty());
    let other = agent(&db, json!({}));
    let other_task = task(&db, &other);
    let (_, other_r) = start(&db, &other_task);
    assert!(aon::tool(
        &db,
        capability(&other_r),
        &json!({"action":"memory.read","scope":"agent","task_id":tid})
    )
    .unwrap()
    .as_array()
    .unwrap()
    .is_empty());
}

#[test]
fn superseded_worker_cannot_commit_staged_effects_even_before_coordinator_tick() {
    let db = database();
    let aid = agent(&db, json!({}));
    let tid = task(&db, &aid);
    let (jid, r) = start(&db, &tid);
    aon::tool(
        &db,
        capability(&r),
        &json!({"action":"send","body":"must not publish stale success","request_id":"outcome"}),
    )
    .unwrap();
    db.execute(
        "UPDATE nodes SET instance_id='replacement' WHERE id='node'",
        [],
    )
    .unwrap();
    assert!(aon::tool(&db, capability(&r), &json!({"action":"memory.read"})).is_err());
    finish(&db, &jid, "succeeded");
    assert_eq!(state(&db, &tid), "blocked");
    assert!(!api(&db, "outbox", json!({}))
        .to_string()
        .contains("must not publish stale success"));
}

#[test]
fn queued_pause_expiry_and_changed_policy_require_explicit_recovery() {
    let db = database();
    let aid = agent(&db, json!({}));
    let tid = task(&db, &aid);
    aon::tick(&db).unwrap();
    let jid: String = db
        .query_row(
            "SELECT job_id FROM agent_runs WHERE task_id=?1",
            [&tid],
            |r| r.get(0),
        )
        .unwrap();
    assert!(aon::claimable(&db, &jid));
    api(&db, "pause", json!({"id":aid,"paused":true}));
    assert!(!aon::claimable(&db, &jid));
    api(&db, "pause", json!({"id":aid,"paused":false}));
    db.execute(
        "UPDATE jobs SET state='running',node_id='node' WHERE id=?1",
        [&jid],
    )
    .unwrap();
    db.execute("INSERT INTO nodes(id,name,capacity,last_seen,runners,instance_id) VALUES('node','node',1,0,'[]','instance')",[]).unwrap();
    let mut r = json!({"prompt":"event"});
    aon::claim(&db, &jid, "node", "instance", &mut r).unwrap();
    aon::tool(&db,capability(&r),&json!({"action":"wait","kind":"approval","details":{"command":"inspect this change"},"request_id":"wait"})).unwrap();
    finish(&db, &jid, "succeeded");
    let wait = api(&db, "detail", json!({"id":tid}))["waits"][0]["id"].clone();
    db.execute("UPDATE agent_waits SET expires=?1", [now() - 1])
        .unwrap();
    aon::tick(&db).unwrap();
    assert_eq!(state(&db, &tid), "blocked");
    assert!(aon::handle(
        &db,
        &Method::POST,
        "/api/agents/answer",
        &json!({"id":wait,"answer":true})
    )
    .is_err());
    api(&db, "new-session", json!({"id":tid}));
    let pending: i64 = db
        .query_row(
            "SELECT count(*) FROM inbox_events WHERE task_id=?1 AND state='pending'",
            [&tid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pending, 1);
}

#[test]
fn outcome_quiet_hours_do_not_delay_operator_requests() {
    let db = database();
    let hour = now() / 3600 % 24;
    let aid = agent(
        &db,
        json!({"quiet_start_utc":hour,"quiet_end_utc":(hour+1)%24}),
    );
    let tid = task(&db, &aid);
    let (jid, r) = start(&db, &tid);
    aon::tool(
        &db,
        capability(&r),
        &json!({"action":"send","body":"Routine outcome","request_id":"send"}),
    )
    .unwrap();
    aon::tool(
        &db,
        capability(&r),
        &json!({"action":"wait","kind":"question","details":"Needs input","request_id":"wait"}),
    )
    .unwrap();
    finish(&db, &jid, "succeeded");
    let visible = api(&db, "outbox", json!({}));
    assert_eq!(visible.as_array().unwrap().len(), 1);
    assert_eq!(visible[0]["kind"], "request");
    let due: i64 = db
        .query_row(
            "SELECT available FROM operator_outbox WHERE kind='outcome'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(due > now());
}

#[test]
fn recovery_before_coordinator_tick_cannot_be_blocked_by_the_prior_run() {
    let db = database();
    let aid = agent(&db, json!({"min_wake_seconds":1}));
    let tid = task(&db, &aid);
    let (jid, _) = start(&db, &tid);
    db.execute("UPDATE jobs SET state='unknown' WHERE id=?1", [&jid])
        .unwrap();
    aon::tick(&db).unwrap();
    // The operator inspects/resolves execution, then immediately starts a new
    // session before the coordinator has settled the interrupted predecessor.
    db.execute("UPDATE jobs SET state='interrupted' WHERE id=?1", [&jid])
        .unwrap();
    db.execute("UPDATE agent_runs SET created=?1", [now() - 2])
        .unwrap();
    api(&db, "new-session", json!({"id":tid}));
    aon::tick(&db).unwrap();
    assert_eq!(state(&db, &tid), "running");
    let next: String = db
        .query_row(
            "SELECT job_id FROM agent_runs WHERE task_id=?1 ORDER BY rowid DESC LIMIT 1",
            [&tid],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(next, jid);
    assert!(aon::claimable(&db, &next));
    let unfinished: i64 = db
        .query_row(
            "SELECT count(*) FROM agent_runs WHERE job_id=?1 AND finished IS NULL",
            [jid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unfinished, 0);
}

#[test]
fn operator_can_answer_a_wait_with_a_full_ordinary_inbox() {
    let db = database();
    let aid = agent(&db, json!({}));
    let tid = task(&db, &aid);
    let (jid, r) = start(&db, &tid);
    aon::tool(
        &db,
        capability(&r),
        &json!({"action":"wait","kind":"question","details":"Proceed?","request_id":"question"}),
    )
    .unwrap();
    finish(&db, &jid, "succeeded");
    let wait = api(&db, "detail", json!({"id":tid}))["waits"][0]["id"].clone();
    for n in 0..256 {
        api(
            &db,
            "event",
            json!({"task_id":tid,"source_id":n.to_string(),"payload":"pending"}),
        );
    }
    assert!(aon::handle(
        &db,
        &Method::POST,
        "/api/agents/event",
        &json!({"task_id":tid,"source_id":"overflow","payload":"pending"})
    )
    .is_err());
    api(&db, "answer", json!({"id":wait,"answer":"yes"}));
    assert_eq!(state(&db, &tid), "idle");
    let answers:i64=db.query_row("SELECT count(*) FROM inbox_events WHERE task_id=?1 AND source='answer' AND state='pending'",[tid],|r|r.get(0)).unwrap();
    assert_eq!(answers, 1);
}

#[test]
fn user_message_ids_cannot_suppress_internal_wait_notifications() {
    for wait_first in [false, true] {
        let db = database();
        let aid = agent(&db, json!({}));
        let tid = task(&db, &aid);
        let (jid, r) = start(&db, &tid);
        let send = json!({"action":"send","request_id":"wait","body":"Outcome"});
        let wait =
            json!({"action":"wait","request_id":"question","kind":"question","details":"Proceed?"});
        let calls = if wait_first {
            [wait, send]
        } else {
            [send, wait]
        };
        for call in calls {
            aon::tool(&db, capability(&r), &call).unwrap();
        }
        finish(&db, &jid, "succeeded");
        let outbox = api(&db, "outbox", json!({}));
        assert_eq!(outbox.as_array().unwrap().len(), 2);
        assert!(outbox
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["kind"] == "request"));
    }
}

#[test]
fn should_keep_agent_messages_in_task_detail_after_they_are_acknowledged() {
    let db = database();
    let aid = agent(&db, json!({}));
    let tid = task(&db, &aid);
    let (jid, response) = start(&db, &tid);
    let token = capability(&response);
    aon::tool(
        &db,
        token,
        &json!({"action":"send","body":"Tests are green","request_id":"send"}),
    )
    .unwrap();
    finish(&db, &jid, "succeeded");
    let message = api(&db, "detail", json!({"id":tid}))["messages"][0].clone();
    assert_eq!(message["body"], "Tests are green");
    assert_eq!(message["acked"], Value::Null);
    api(&db, "ack", json!({"id":message["id"]}));
    assert!(api(&db, "outbox", json!({})).as_array().unwrap().is_empty());
    let kept = api(&db, "detail", json!({"id":tid}))["messages"][0].clone();
    assert_eq!(kept["body"], "Tests are green");
    assert!(kept["acked"].is_i64());
}
