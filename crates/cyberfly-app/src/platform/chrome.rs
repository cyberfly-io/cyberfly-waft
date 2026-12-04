use anyhow::{Context, Result, bail, ensure};
use std::{
    io::Read,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};
use tiny_http::{Header, Method, Response, Server};

fn chrome() -> Result<PathBuf> {
    #[cfg(windows)]
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(root) = std::env::var_os(var) {
            let exe = PathBuf::from(root).join("Google/Chrome/Application/chrome.exe");
            if exe.is_file() {
                return Ok(exe);
            }
        }
    }
    #[cfg(target_os = "macos")]
    for root in [
        PathBuf::from("/Applications"),
        dirs::home_dir().unwrap_or_default().join("Applications"),
    ] {
        let exe = root.join("Google Chrome.app/Contents/MacOS/Google Chrome");
        if exe.is_file() {
            return Ok(exe);
        }
    }
    #[cfg(target_os = "linux")]
    return Ok("google-chrome".into());
    #[allow(unreachable_code)]
    Err(anyhow::anyhow!("Chrome unavailable"))
}

pub(super) fn request(prompt: Option<String>) -> Result<String> {
    let exe = chrome()?;
    let server = Server::http("127.0.0.1:0").map_err(anyhow::Error::msg)?;
    let host = server.server_addr().to_string();
    let origin = format!("http://{host}");
    let path = format!("/{}", uuid::Uuid::new_v4());
    let mut child = Command::new(exe)
        .arg(format!("--app={origin}{path}"))
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(if prompt.is_some() { 150 } else { 15 });
    let input = serde_json::json!({"prompt":prompt}).to_string();
    while let Some(wait) = deadline.checked_duration_since(Instant::now()) {
        let Some(mut req) = server.recv_timeout(wait)? else {
            break;
        };
        let header = |name: &'static str| {
            req.headers()
                .iter()
                .find(|h| h.field.equiv(name))
                .map(|h| h.value.as_str())
        };
        if header("Host") != Some(host.as_str()) {
            req.respond(Response::empty(403))?;
            continue;
        }
        let mut response = if req.method() == &Method::Get && req.url() == path {
            Response::from_string(include_str!("chrome.html")).with_header(
                Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap(),
            )
        } else if req.method() == &Method::Get && req.url() == format!("{path}/input") {
            Response::from_string(input.clone())
                .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
        } else if req.method() == &Method::Post
            && req.url() == format!("{path}/result")
            && header("Origin") == Some(origin.as_str())
        {
            let mut answer = String::new();
            req.as_reader().take(65537).read_to_string(&mut answer)?;
            req.respond(Response::empty(204))?;
            let _ = child.try_wait();
            ensure!(
                !answer.trim().is_empty() && answer.len() <= 65536,
                "Chrome chat unavailable"
            );
            return Ok(answer);
        } else {
            req.respond(Response::empty(404))?;
            continue;
        };
        for (k, v) in [
            ("Cache-Control", "no-store"),
            ("Referrer-Policy", "no-referrer"),
            (
                "Content-Security-Policy",
                "default-src 'none'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'",
            ),
        ] {
            response.add_header(Header::from_bytes(k, v).unwrap());
        }
        req.respond(response).context("Responding to Chrome")?;
    }
    bail!("Chrome model check timed out")
}
