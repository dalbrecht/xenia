//! Opt-in loopback credential broker. Provider credentials stay in the worker.
//! This is an account trust boundary, not isolation from other same-user processes.
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

pub struct Broker {
    address: String,
    token: String,
    alive: Arc<AtomicBool>,
}
impl Drop for Broker {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

struct Keys {
    openai: Option<String>,
    anthropic: Option<String>,
}

impl Broker {
    pub fn start() -> Result<Option<Self>, String> {
        if std::env::var("XENIA_PROVIDER_BROKER").as_deref() != Ok("1") {
            return Ok(None);
        }
        let keys = Keys {
            openai: std::env::var("OPENAI_API_KEY").ok(),
            anthropic: std::env::var("ANTHROPIC_API_KEY").ok(),
        };
        if keys.openai.is_none() && keys.anthropic.is_none() {
            return Err("Provider broker requires OPENAI_API_KEY or ANTHROPIC_API_KEY in the worker environment".into());
        }
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let address = format!(
            "http://{}",
            listener.local_addr().map_err(|e| e.to_string())?
        );
        let token = format!("{}{}", crate::id(), crate::id());
        let secret = token.clone();
        let alive = Arc::new(AtomicBool::new(true));
        let running = alive.clone();
        let keys = Arc::new(keys);
        thread::spawn(move || {
            let active = Arc::new(AtomicUsize::new(0));
            while running.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if active.load(Ordering::Relaxed) >= 4 {
                            continue;
                        }
                        active.fetch_add(1, Ordering::Relaxed);
                        let (keys, secret, active, live) = (
                            keys.clone(),
                            secret.clone(),
                            active.clone(),
                            running.clone(),
                        );
                        thread::spawn(move || {
                            if let Err(_error) = serve(stream, &secret, &keys, &live) { /* Never log provider bodies or keys. */
                            }
                            active.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(50))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Some(Self {
            address,
            token,
            alive,
        }))
    }
    pub fn configure(&self, command: &mut Command) {
        command.env_remove("ANTHROPIC_AUTH_TOKEN");
        command
            .env("OPENAI_API_KEY", &self.token)
            .env("ANTHROPIC_API_KEY", &self.token)
            .env("OPENAI_BASE_URL", format!("{}/openai/v1", self.address))
            .env("ANTHROPIC_BASE_URL", format!("{}/anthropic", self.address));
    }
}

fn route(path: &str) -> Option<(&'static str, &'static str)> {
    match path {
        "/anthropic/v1/messages" => Some(("anthropic", "https://api.anthropic.com/v1/messages")),
        "/openai/v1/responses" => Some(("openai", "https://api.openai.com/v1/responses")),
        "/openai/v1/chat/completions" => {
            Some(("openai", "https://api.openai.com/v1/chat/completions"))
        }
        _ => None,
    }
}

struct Incoming {
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}
fn read_request(reader: &mut impl BufRead, token: &str) -> Result<Incoming, String> {
    let mut first = String::new();
    reader
        .by_ref()
        .take(2048)
        .read_line(&mut first)
        .map_err(|e| e.to_string())?;
    let parts: Vec<_> = first.split_whitespace().collect();
    if parts.len() != 3 || parts[0] != "POST" || parts[2] != "HTTP/1.1" || route(parts[1]).is_none()
    {
        return Err("Unsupported broker request".into());
    }
    let path = parts[1].to_string();
    let mut headers = Vec::new();
    let mut total = first.len();
    let mut size = None;
    let mut authorized = false;
    loop {
        let mut line = String::new();
        let n = reader
            .by_ref()
            .take(16385)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        total += n;
        if n == 0 || total > 16384 {
            return Err("Invalid broker headers".into());
        }
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').ok_or("Invalid broker header")?;
        let key = key.to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "authorization" => authorized = value == format!("Bearer {token}"),
            "x-api-key" => authorized = value == token,
            "content-length" => {
                if size.is_some() {
                    return Err("Duplicate content length".into());
                }
                size = Some(
                    value
                        .parse::<usize>()
                        .map_err(|_| "Invalid content length")?,
                );
            }
            "transfer-encoding" => return Err("Chunked broker requests are unsupported".into()),
            "content-type" | "anthropic-version" | "anthropic-beta" => {
                headers.push((key, value.to_string()))
            }
            _ => {}
        }
    }
    if !authorized {
        return Err("Invalid broker capability".into());
    }
    let size = size.ok_or("Content length required")?;
    if size > 2_000_000 {
        return Err("Provider request exceeds 2 MB".into());
    }
    let mut body = vec![0; size];
    reader.read_exact(&mut body).map_err(|e| e.to_string())?;
    Ok(Incoming {
        path,
        headers,
        body,
    })
}
fn serve(
    mut stream: TcpStream,
    token: &str,
    keys: &Keys,
    alive: &AtomicBool,
) -> Result<(), String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let req = match read_request(&mut reader, token) {
        Ok(req) => req,
        Err(e) => {
            let _ = stream.write_all(
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return Err(e);
        }
    };
    if !alive.load(Ordering::Relaxed) {
        return Err("Broker stopped".into());
    }
    let (provider, url) = route(&req.path).ok_or("Unsupported route")?;
    let key = if provider == "openai" {
        keys.openai.as_ref()
    } else {
        keys.anthropic.as_ref()
    }
    .ok_or("Provider key is unavailable")?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .into();
    let mut outgoing = agent.post(url);
    for (key, value) in &req.headers {
        outgoing = outgoing.header(key, value);
    }
    outgoing = if provider == "openai" {
        outgoing.header("Authorization", format!("Bearer {key}"))
    } else {
        outgoing.header("x-api-key", key)
    };
    let mut response = outgoing
        .send(&req.body)
        .map_err(|_| "Provider request failed")?;
    let status = response.status().as_u16();
    // Redirects are never followed or reflected; credential egress destinations are fixed.
    if (300..400).contains(&status) {
        stream
            .write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json");
    write!(
        stream,
        "HTTP/1.1 {status} Provider\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;
    let mut body = response.body_mut().as_reader();
    let mut total = 0;
    let mut buffer = [0; 8192];
    while alive.load(Ordering::Relaxed) {
        let n = body
            .read(&mut buffer)
            .map_err(|_| "Provider stream failed")?;
        if n == 0 {
            break;
        }
        total += n;
        if total > 16_000_000 {
            return Err("Provider response limit reached".into());
        }
        stream.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn destination_allowlist_is_exact() {
        assert!(route("/anthropic/v1/messages").is_some());
        for path in [
            "https://evil.example/v1/messages",
            "/anthropic/v1/messages?redirect=evil",
            "/openai/v1/files",
            "//evil.example",
            "/anthropic/../v1/messages",
        ] {
            assert!(route(path).is_none());
        }
    }
    #[test]
    fn broker_replaces_keys_in_child_environment() {
        let b = Broker {
            address: "http://127.0.0.1:1".into(),
            token: "scoped-dummy-key".into(),
            alive: Arc::new(AtomicBool::new(true)),
        };
        let mut command = Command::new("fixture");
        command
            .env("OPENAI_API_KEY", "real-key")
            .env("ANTHROPIC_AUTH_TOKEN", "oauth-secret");
        b.configure(&mut command);
        let env: std::collections::HashMap<_, _> = command
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().to_string(),
                    v.map(|v| v.to_string_lossy().to_string()),
                )
            })
            .collect();
        assert_eq!(env["OPENAI_API_KEY"].as_deref(), Some("scoped-dummy-key"));
        assert_eq!(env["ANTHROPIC_AUTH_TOKEN"], None);
    }
    #[test]
    fn request_authentication_framing_and_header_forwarding_are_bounded() {
        let request=b"POST /anthropic/v1/messages HTTP/1.1\r\nx-api-key: ephemeral\r\ncontent-length: 2\r\ncontent-type: application/json\r\nanthropic-version: 2023-06-01\r\nx-forwarded-host: attacker.example\r\n\r\n{}";
        let parsed = read_request(&mut std::io::Cursor::new(request), "ephemeral").unwrap();
        assert_eq!(parsed.body, b"{}");
        assert_eq!(parsed.headers.len(), 2);
        assert!(read_request(&mut std::io::Cursor::new(request), "different").is_err());
        for headers in [
            "content-length: 2000001",
            "content-length: 2\r\ncontent-length: 2",
            "transfer-encoding: chunked",
        ] {
            let request=format!("POST /openai/v1/responses HTTP/1.1\r\nAuthorization: Bearer ephemeral\r\n{headers}\r\n\r\n{{}}");
            assert!(read_request(&mut std::io::Cursor::new(request), "ephemeral").is_err());
        }
    }
}
