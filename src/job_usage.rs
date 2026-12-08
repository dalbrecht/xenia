//! What a run used: its model, context size, tokens and cost, read from the runner's own JSON
//! events as output arrives, so the console's status line and the compute share's model-spend
//! measure read the same numbers.
//!
//! Claude Code names its model in `system`/`init`, reports each message's context in
//! `assistant.message.usage`, and totals each turn in `result` (`usage`, `total_cost_usd`).
//! Codex totals each turn in `turn.completed.usage` and reports no cost. Output arrives in
//! chunks that can split a line, so the unfinished tail is kept until the rest arrives.
use hyper::Method;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

type Result<T> = std::result::Result<T, String>;

/// The longest unfinished line kept between chunks; a longer one is not an event worth reading.
const MAX_PENDING: usize = 200_000;

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS job_usage(job_id TEXT PRIMARY KEY, model TEXT, context_tokens INTEGER, input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0, cost_usd REAL, turns INTEGER NOT NULL DEFAULT 0, pending TEXT NOT NULL DEFAULT '', updated INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS usage_events(job_id TEXT NOT NULL, project_id TEXT NOT NULL, at INTEGER NOT NULL, tokens INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS usage_events_at ON usage_events(at);",
    )
    .map_err(sql)
}

fn sql(error: rusqlite::Error) -> String {
    error.to_string()
}

/// One run's usage so far.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Usage {
    pub model: Option<String>,
    pub context_tokens: Option<i64>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_usd: Option<f64>,
    pub turns: i64,
}

fn number(value: &Value) -> i64 {
    value.as_i64().unwrap_or(0)
}

/// Applies one event; returns the tokens a finished turn added, if it finished one.
pub fn apply(usage: &mut Usage, event: &Value) -> Option<i64> {
    match event["type"].as_str()? {
        "system" if event["subtype"] == "init" => {
            usage.model = event["model"]
                .as_str()
                .map(str::to_owned)
                .or(usage.model.take());
            None
        }
        "assistant" => {
            let message = &event["message"];
            if let Some(model) = message["model"].as_str() {
                usage.model = Some(model.to_owned());
            }
            let counts = &message["usage"];
            if counts.is_object() {
                usage.context_tokens = Some(
                    number(&counts["input_tokens"])
                        + number(&counts["cache_read_input_tokens"])
                        + number(&counts["cache_creation_input_tokens"]),
                );
            }
            None
        }
        "result" => {
            let counts = &event["usage"];
            let input = number(&counts["input_tokens"])
                + number(&counts["cache_read_input_tokens"])
                + number(&counts["cache_creation_input_tokens"]);
            let output = number(&counts["output_tokens"]);
            usage.input_tokens += input;
            usage.output_tokens += output;
            if let Some(cost) = event["total_cost_usd"].as_f64() {
                usage.cost_usd = Some(usage.cost_usd.unwrap_or(0.0) + cost);
            }
            usage.turns += 1;
            Some(input + output)
        }
        "turn.completed" => {
            let counts = &event["usage"];
            let input = number(&counts["input_tokens"]);
            let output = number(&counts["output_tokens"]);
            usage.input_tokens += input;
            usage.output_tokens += output;
            usage.context_tokens = Some(input);
            usage.turns += 1;
            Some(input + output)
        }
        _ => None,
    }
}

fn load(db: &Connection, job: &str) -> Result<Option<(Usage, String)>> {
    db.query_row(
        "SELECT model,context_tokens,input_tokens,output_tokens,cost_usd,turns,pending FROM job_usage WHERE job_id=?1",
        [job],
        |r| {
            Ok((
                Usage {
                    model: r.get(0)?,
                    context_tokens: r.get(1)?,
                    input_tokens: r.get(2)?,
                    output_tokens: r.get(3)?,
                    cost_usd: r.get(4)?,
                    turns: r.get(5)?,
                },
                r.get(6)?,
            ))
        },
    )
    .optional()
    .map_err(sql)
}

/// Reads a chunk of a job's output. Lines that are not JSON events are ignored.
pub fn observe(db: &Connection, job: &str, chunk: &str, at: i64) -> Result<()> {
    if chunk.is_empty() {
        return Ok(());
    }
    let (mut usage, pending) = load(db, job)?.unwrap_or_default();
    let text = pending + chunk;
    let (complete, tail) = match text.rfind('\n') {
        Some(end) => (&text[..end], &text[end + 1..]),
        None => ("", text.as_str()),
    };
    let mut added = 0;
    for line in complete.lines() {
        if let Ok(event) = serde_json::from_str::<Value>(line.trim()) {
            added += apply(&mut usage, &event).unwrap_or(0);
        }
    }
    let tail = if tail.len() > MAX_PENDING { "" } else { tail };
    db.execute(
        "INSERT INTO job_usage(job_id,model,context_tokens,input_tokens,output_tokens,cost_usd,turns,pending,updated) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
         ON CONFLICT(job_id) DO UPDATE SET model=excluded.model,context_tokens=excluded.context_tokens,input_tokens=excluded.input_tokens,output_tokens=excluded.output_tokens,cost_usd=excluded.cost_usd,turns=excluded.turns,pending=excluded.pending,updated=excluded.updated",
        params![job, usage.model, usage.context_tokens, usage.input_tokens, usage.output_tokens, usage.cost_usd, usage.turns, tail, at],
    )
    .map_err(sql)?;
    if added > 0 {
        db.execute(
            "INSERT INTO usage_events(job_id,project_id,at,tokens) SELECT id,project_id,?2,?3 FROM jobs WHERE id=?1",
            params![job, at, added],
        )
        .map_err(sql)?;
    }
    Ok(())
}

/// `POST /api/usage {id}`: the run's model, context, tokens and cost so far.
pub fn handle(db: &Connection, method: &Method, path: &str, v: &Value) -> Result<Option<Value>> {
    if path != "/api/usage" {
        return Ok(None);
    }
    if method != Method::POST {
        return Err("Use POST".into());
    }
    let job = v["id"].as_str().ok_or("id is required")?;
    let usage = load(db, job)?.map(|(usage, _)| usage).unwrap_or_default();
    Ok(Some(json!({
        "id": job,
        "model": usage.model,
        "context_tokens": usage.context_tokens,
        "input_tokens": usage.input_tokens,
        "output_tokens": usage.output_tokens,
        "cost_usd": usage.cost_usd,
        "turns": usage.turns,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE jobs(id TEXT PRIMARY KEY, project_id TEXT NOT NULL); INSERT INTO jobs VALUES('j','p');",
        )
        .unwrap();
        setup(&db).unwrap();
        db
    }

    fn usage(db: &Connection) -> Value {
        handle(db, &Method::POST, "/api/usage", &json!({"id":"j"}))
            .unwrap()
            .unwrap()
    }

    #[test]
    fn should_read_claude_model_context_tokens_and_cost_across_split_chunks() {
        let db = database();
        let init = r#"{"type":"system","subtype":"init","model":"claude-opus-5-5"}"#;
        let assistant = r#"{"type":"assistant","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":4000,"cache_creation_input_tokens":200,"output_tokens":50}}}"#;
        let result = r#"{"type":"result","total_cost_usd":0.25,"usage":{"input_tokens":30,"cache_read_input_tokens":9000,"cache_creation_input_tokens":500,"output_tokens":700}}"#;
        let whole = format!("{init}\nplain log line\n{assistant}\n{result}\n");
        let (first, second) = whole.split_at(whole.find("cache_read").unwrap());
        observe(&db, "j", first, 1).unwrap();
        assert_eq!(usage(&db)["model"], "claude-opus-5-5");
        assert_eq!(usage(&db)["context_tokens"], Value::Null);
        observe(&db, "j", second, 2).unwrap();
        assert_eq!(
            usage(&db),
            json!({"id":"j","model":"claude-opus-5-5","context_tokens":4210,"input_tokens":9530,"output_tokens":700,"cost_usd":0.25,"turns":1})
        );
        observe(&db, "j", &format!("{result}\n"), 3).unwrap();
        assert_eq!(usage(&db)["cost_usd"], 0.5);
        assert_eq!(usage(&db)["turns"], 2);
        let events: Vec<(i64, i64)> = db
            .prepare("SELECT at,tokens FROM usage_events WHERE project_id='p' ORDER BY at")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        assert_eq!(events, [(2, 10_230), (3, 10_230)]);
    }

    #[test]
    fn should_read_codex_turns_without_a_cost() {
        let db = database();
        observe(
            &db,
            "j",
            "{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":1200,\"cached_input_tokens\":1000,\"output_tokens\":80}}\n",
            1,
        )
        .unwrap();
        assert_eq!(
            usage(&db),
            json!({"id":"j","model":null,"context_tokens":1200,"input_tokens":1200,"output_tokens":80,"cost_usd":null,"turns":1})
        );
    }

    #[test]
    fn should_keep_an_assistant_model_and_ignore_other_events() {
        let mut usage = Usage::default();
        assert_eq!(
            apply(
                &mut usage,
                &json!({"type":"assistant","message":{"model":"m2"}})
            ),
            None
        );
        assert_eq!(
            apply(&mut usage, &json!({"type":"system","subtype":"init"})),
            None
        );
        assert_eq!(
            apply(
                &mut usage,
                &json!({"type":"system","subtype":"other","model":"x"})
            ),
            None
        );
        assert_eq!(apply(&mut usage, &json!({"type":"item.started"})), None);
        assert_eq!(apply(&mut usage, &json!({"no":"type"})), None);
        assert_eq!(usage.model.as_deref(), Some("m2"));
        assert_eq!(usage.context_tokens, None);
    }

    #[test]
    fn should_drop_an_oversized_unfinished_line_and_answer_unknown_jobs() {
        let db = database();
        observe(&db, "j", &"x".repeat(MAX_PENDING + 1), 1).unwrap();
        observe(&db, "j", "", 2).unwrap();
        let pending: String = db
            .query_row("SELECT pending FROM job_usage", [], |r| r.get(0))
            .unwrap();
        assert_eq!(pending, "");
        let empty = handle(&db, &Method::POST, "/api/usage", &json!({"id":"other"}))
            .unwrap()
            .unwrap();
        assert_eq!(empty["input_tokens"], 0);
        assert_eq!(empty["model"], Value::Null);
        assert_eq!(
            handle(&db, &Method::GET, "/api/usage", &json!({})).unwrap_err(),
            "Use POST"
        );
        assert_eq!(
            handle(&db, &Method::POST, "/api/usage", &json!({})).unwrap_err(),
            "id is required"
        );
        assert_eq!(
            handle(&db, &Method::POST, "/api/jobs", &json!({})).unwrap(),
            None
        );
    }
}
