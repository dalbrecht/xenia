//! One-use QR pairing. Only digests are persisted; the permanent token never
//! appears in the pairing link. Rotating it invalidates paired credentials.
use crate::{digest, id, now, response, Db, HttpResponse};
use hyper::Method;
use rusqlite::params;
use serde_json::{json, Value};

pub fn setup(db: &rusqlite::Connection) -> Result<(), String> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS pairing_codes(digest TEXT PRIMARY KEY, expires INTEGER NOT NULL, owner TEXT NOT NULL); CREATE TABLE IF NOT EXISTS paired_devices(id TEXT PRIMARY KEY,digest TEXT NOT NULL UNIQUE,created INTEGER NOT NULL,expires INTEGER NOT NULL,owner TEXT NOT NULL);").map_err(|e|e.to_string())?;
    // `login`: the Tailscale login a device signed in as, so a remote terminal can tell a
    // Tailscale sign-in from a QR pairing and hold the device to that login. NULL for others.
    if let Err(error) = db.execute("ALTER TABLE paired_devices ADD COLUMN login TEXT", []) {
        if !error.to_string().contains("duplicate column name") {
            return Err(error.to_string());
        }
    }
    Ok(())
}
pub fn authorized(db: &Db, supplied: &str, root: &str) -> Result<bool, String> {
    if supplied.is_empty() {
        return Ok(false);
    }
    db.lock().map_err(|e|e.to_string())?.query_row("SELECT EXISTS(SELECT 1 FROM paired_devices WHERE digest=?1 AND expires>?2 AND owner=?3)",params![digest(supplied),now(),digest(root)],|r|r.get(0)).map_err(|e|e.to_string())
}
/// Drops expired devices and those of an old controller token, then refuses a 33rd device.
fn make_room_for_device(tx: &rusqlite::Transaction, owner: &str) -> Result<(), String> {
    tx.execute(
        "DELETE FROM paired_devices WHERE expires<=?1 OR owner<>?2",
        params![now(), owner],
    )
    .map_err(|e| e.to_string())?;
    let count: i64 = tx
        .query_row("SELECT count(*) FROM paired_devices", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if count >= 32 {
        return Err("Device limit reached; revoke an existing device".into());
    }
    Ok(())
}

/// Stores a new 30-day device credential (its digest only) and returns it once. `login` is the
/// Tailscale login for a Tailscale sign-in, None for a QR pairing.
fn insert_device(
    tx: &rusqlite::Transaction,
    owner: &str,
    login: Option<&str>,
) -> Result<Value, String> {
    let credential = format!("{}{}", id().replace('-', ""), id().replace('-', ""));
    let expires = now() + 30 * 24 * 60 * 60;
    tx.execute(
        "INSERT INTO paired_devices(id,digest,created,expires,owner,login) VALUES(?1,?2,?3,?4,?5,?6)",
        params![id(), digest(&credential), now(), expires, owner, login],
    )
    .map_err(|e| e.to_string())?;
    Ok(json!({"token":credential,"expires":expires}))
}

/// Parses `XENIA_TAILSCALE_LOGINS`: comma-separated Tailscale logins, blanks dropped.
pub fn parse_tailscale_logins(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|login| !login.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Why a browser may not sign in with Tailscale, or `None` when it may. The login header is
/// believed only from loopback: `tailscale serve` connects from there after stripping any
/// identity headers a client sent, and Funnel and tagged devices get none.
pub fn tailscale_refusal(
    peer_is_loopback: bool,
    login: Option<&str>,
    allowed: &[String],
) -> Option<&'static str> {
    if allowed.is_empty() {
        return Some("tailscale_sign_in_off");
    }
    let login = login.map(str::trim).filter(|login| !login.is_empty());
    let Some(login) = login.filter(|_| peer_is_loopback) else {
        return Some("tailscale_sign_in_needs_tailscale_serve");
    };
    if login.len() > 256
        || !allowed
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(login))
    {
        return Some("tailscale_login_not_allowed");
    }
    None
}

/// Whether this browser could sign in with Tailscale right now, and if not why, without
/// issuing anything: `200 {available, reason, error}`.
pub fn tailscale_status(
    peer_is_loopback: bool,
    login: Option<&str>,
    allowed: &[String],
) -> HttpResponse {
    let refusal = tailscale_refusal(peer_is_loopback, login, allowed);
    response(
        200,
        json!({
            "available": refusal.is_none(),
            "reason": refusal,
            "error": refusal.map(tailscale_message),
        })
        .to_string(),
        "application/json",
    )
}

/// Signs a browser in from its Tailscale login with a 30-day device credential, the same kind a
/// scanned pairing code gives. `403 {error, reason}` says why not.
pub fn tailscale_sign_in(
    db: &Db,
    root: &str,
    peer_is_loopback: bool,
    login: Option<&str>,
    allowed: &[String],
) -> Result<HttpResponse, String> {
    let mut result = match tailscale_refusal(peer_is_loopback, login, allowed) {
        Some(reason) => response(
            403,
            json!({"error": tailscale_message(reason), "reason": reason}).to_string(),
            "application/json",
        ),
        None => {
            let mut db = db.lock().map_err(|e| e.to_string())?;
            let owner = digest(root);
            let tx = db.transaction().map_err(|e| e.to_string())?;
            match make_room_for_device(&tx, &owner) {
                Ok(()) => {
                    let login = login.map(str::trim);
                    let issued = insert_device(&tx, &owner, login)?;
                    tx.commit().map_err(|e| e.to_string())?;
                    response(200, issued.to_string(), "application/json")
                }
                Err(error) => response(400, json!({"error":error}).to_string(), "application/json"),
            }
        }
    };
    result.headers_mut().insert(
        hyper::header::CACHE_CONTROL,
        hyper::header::HeaderValue::from_static("no-store"),
    );
    Ok(result)
}

fn tailscale_message(reason: &str) -> &'static str {
    match reason {
        "tailscale_sign_in_off" => "Tailscale sign-in is off. Set XENIA_TAILSCALE_LOGINS to your Tailscale login on the controller, or sign in with the controller token.",
        "tailscale_login_not_allowed" => "Your Tailscale login is not in XENIA_TAILSCALE_LOGINS. Sign in with the controller token instead.",
        _ => "This browser did not reach Xenia through Tailscale. Open Xenia at its .ts.net address, or sign in with the controller token.",
    }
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
    if !path.starts_with("/api/pairing/") {
        return Ok(None);
    }
    if method != Method::POST {
        return Ok(Some(response(405, "Method not allowed", "text/plain")));
    }
    if path != "/api/pairing/redeem" && !admin {
        return Ok(Some(response(401, "Unauthorized", "text/plain")));
    }
    let result = (|| -> Result<Value, String> {
        let v: Value = serde_json::from_slice(body).map_err(|_| "Invalid JSON")?;
        let mut db = db.lock().map_err(|e| e.to_string())?;
        let owner = digest(root);
        match path {
            "/api/pairing/create" => {
                let origin = v["origin"].as_str().ok_or("HTTPS address required")?;
                let uri: hyper::Uri = origin.parse().map_err(|_| "Invalid HTTPS address")?;
                if uri.scheme_str() != Some("https")
                    || uri.authority().is_none()
                    || uri.authority().unwrap().as_str().contains('@')
                    || uri.path() != "/" && !uri.path().is_empty()
                    || uri.query().is_some()
                    || origin.contains('#')
                    || origin.len() > 512
                {
                    return Err(
                        "Use the controller's HTTPS origin without a path, credentials, or query"
                            .into(),
                    );
                }
                let code = format!("{}{}", id().replace('-', ""), id().replace('-', ""));
                let expires = now() + 120;
                let url = format!("{}/#pair={}", origin.trim_end_matches('/'), code);
                let qr = qrcode::QrCode::new(url.as_bytes())
                    .map_err(|_| "Could not encode pairing link")?;
                let svg = qr
                    .render::<qrcode::render::svg::Color>()
                    .min_dimensions(320, 320)
                    .build();
                db.execute("DELETE FROM pairing_codes", [])
                    .map_err(|e| e.to_string())?;
                db.execute(
                    "INSERT INTO pairing_codes VALUES(?1,?2,?3)",
                    params![digest(&code), expires, owner],
                )
                .map_err(|e| e.to_string())?;
                Ok(json!({"url":url,"svg":svg,"expires":expires}))
            }
            "/api/pairing/redeem" => {
                let code = v["code"]
                    .as_str()
                    .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or("Invalid pairing code")?;
                let tx = db.transaction().map_err(|e| e.to_string())?;
                make_room_for_device(&tx, &owner)?;
                if tx
                    .execute(
                        "DELETE FROM pairing_codes WHERE digest=?1 AND expires>?2 AND owner=?3",
                        params![digest(code), now(), owner],
                    )
                    .map_err(|e| e.to_string())?
                    != 1
                {
                    return Err("Pairing code expired or already used. Generate another QR code on the controller.".into());
                }
                let issued = insert_device(&tx, &owner, None)?;
                tx.commit().map_err(|e| e.to_string())?;
                Ok(issued)
            }
            "/api/pairing/cancel" => {
                db.execute("DELETE FROM pairing_codes WHERE owner=?1", [owner])
                    .map_err(|e| e.to_string())?;
                Ok(json!({"ok":true}))
            }
            "/api/pairing/end" => {
                db.execute(
                    "DELETE FROM paired_devices WHERE digest=?1",
                    [digest(supplied)],
                )
                .map_err(|e| e.to_string())?;
                Ok(json!({"ok":true}))
            }
            "/api/pairing/devices" => {
                let mut statement=db.prepare("SELECT id,created,expires FROM paired_devices WHERE owner=?1 AND expires>?2 ORDER BY created").map_err(|e|e.to_string())?;
                let entries=statement.query_map(params![owner,now()],|r|Ok(json!({"id":r.get::<_,String>(0)?,"created":r.get::<_,i64>(1)?,"expires":r.get::<_,i64>(2)?}))).map_err(|e|e.to_string())?.collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())?;
                Ok(json!(entries))
            }
            "/api/pairing/revoke" => {
                let device = v["id"].as_str().ok_or("Device ID required")?;
                db.execute(
                    "DELETE FROM paired_devices WHERE id=?1 AND owner=?2",
                    params![device, owner],
                )
                .map_err(|e| e.to_string())?;
                Ok(json!({"ok":true}))
            }
            _ => Err("Unknown pairing endpoint".into()),
        }
    })();
    let mut response = match result {
        Ok(v) => response(200, v.to_string(), "application/json"),
        Err(e) => response(400, json!({"error":e}).to_string(), "application/json"),
    };
    response.headers_mut().insert(
        hyper::header::CACHE_CONTROL,
        hyper::header::HeaderValue::from_static("no-store"),
    );
    Ok(Some(response))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailscale_logins_parse_without_blanks() {
        assert_eq!(parse_tailscale_logins(" a@x, ,b@y,"), vec!["a@x", "b@y"]);
        assert!(parse_tailscale_logins("").is_empty());
    }

    #[test]
    fn tailscale_sign_in_needs_loopback_an_allowed_login_and_a_list() {
        let allowed = vec!["Don@Example.com".to_owned()];
        assert_eq!(
            tailscale_refusal(true, Some(" don@example.com "), &allowed),
            None
        );
        assert_eq!(
            tailscale_refusal(true, Some("don@example.com"), &[]),
            Some("tailscale_sign_in_off")
        );
        for (loopback, login) in [
            (false, Some("don@example.com")),
            (true, None),
            (true, Some("  ")),
        ] {
            assert_eq!(
                tailscale_refusal(loopback, login, &allowed),
                Some("tailscale_sign_in_needs_tailscale_serve")
            );
        }
        assert_eq!(
            tailscale_refusal(true, Some("mallory@example.com"), &allowed),
            Some("tailscale_login_not_allowed")
        );
        let long = format!("{}@x", "a".repeat(300));
        assert_eq!(
            tailscale_refusal(true, Some(&long), &[long.clone()]),
            Some("tailscale_login_not_allowed")
        );
        assert!(tailscale_message("tailscale_sign_in_off").contains("XENIA_TAILSCALE_LOGINS"));
        assert!(tailscale_message("tailscale_login_not_allowed").contains("not in"));
        assert!(tailscale_message("other").contains(".ts.net"));
    }

    #[test]
    fn tailscale_status_reports_without_issuing() {
        use http_body_util::BodyExt;
        let allowed = vec!["don@x".to_owned()];
        for (login, available) in [(Some("don@x"), true), (Some("eve@x"), false)] {
            let answer = tailscale_status(true, login, &allowed);
            assert_eq!(answer.status(), 200);
            let collected = futures_body(answer.into_body().collect()).unwrap();
            let value: Value = serde_json::from_slice(&collected.to_bytes()).unwrap();
            assert_eq!(value["available"], available);
            assert_eq!(value["reason"].is_null(), available);
        }
    }

    fn futures_body<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }
}
