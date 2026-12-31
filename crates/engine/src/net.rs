use anyhow::{Context, Result};
use std::{
    collections::HashMap,
    io::Read,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use ureq::{tls, Agent};

pub fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .user_agent(concat!(
                "cuelock/",
                env!("CARGO_PKG_VERSION"),
                " (+https://github.com/stalingino/cuelock)"
            ))
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(20)))
            // Trust what the system trusts, so company proxies work. Android's
            // store is only reachable through Java, so use a built-in list there.
            .tls_config(
                tls::TlsConfig::builder()
                    .root_certs(if cfg!(target_os = "android") {
                        tls::RootCerts::WebPki
                    } else {
                        tls::RootCerts::PlatformVerifier
                    })
                    .build(),
            )
            .build()
            .into()
    })
}

/// The service asked us to slow down.
#[derive(Debug)]
pub struct Busy {
    pub wait: Duration,
}

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "the subtitle service is busy, trying again in {} seconds",
            self.wait.as_secs().max(1)
        )
    }
}

impl std::error::Error for Busy {}

/// Hosts that told us to wait: until when, and how long that was.
static RESTING: Mutex<Option<HashMap<String, (Instant, Duration)>>> = Mutex::new(None);

fn check_rest(host: &str) -> Result<(), Busy> {
    let resting = RESTING.lock().unwrap_or_else(|e| e.into_inner());
    match resting.as_ref().and_then(|m| m.get(host)) {
        Some((until, _)) if *until > Instant::now() => Err(Busy {
            wait: *until - Instant::now(),
        }),
        _ => Ok(()),
    }
}

/// Believe the server's own figure, or else wait longer each time.
fn rest(host: &str, asked: Option<u64>) -> Busy {
    let mut resting = RESTING.lock().unwrap_or_else(|e| e.into_inner());
    let m = resting.get_or_insert_with(HashMap::new);
    let before = m.get(host).map(|r| r.1);
    let wait = match asked {
        Some(s) => Duration::from_secs(s.clamp(1, 600)),
        None => before.map_or(Duration::from_secs(20), |w| (w * 2).min(Duration::from_secs(300))),
    };
    m.insert(host.to_string(), (Instant::now() + wait, wait));
    Busy { wait }
}

pub fn get_text(url: &str) -> Result<String> {
    let mut body = Vec::new();
    check_rest(host(url))?;
    let reply = agent()
        .get(url)
        .config()
        .http_status_as_error(false)
        .build()
        .call()
        .with_context(|| format!("could not reach {}", host(url)))?;
    let status = reply.status().as_u16();
    if status == 429 || status == 503 {
        let asked = reply
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()?.trim().parse().ok());
        return Err(rest(host(url), asked).into());
    }
    if !reply.status().is_success() {
        anyhow::bail!("{} answered with error {status}", host(url));
    }
    if let Some(m) = RESTING.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.remove(host(url));
    }
    reply
        .into_body()
        .into_reader()
        .take(20_000_000)
        .read_to_end(&mut body)?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

pub fn get_json(url: &str) -> Result<serde_json::Value> {
    serde_json::from_str(&get_text(url)?).with_context(|| format!("unexpected reply from {}", host(url)))
}

fn host(url: &str) -> &str {
    url.split('/').nth(2).unwrap_or(url)
}

pub fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_off_longer_each_time_and_obeys_the_server() {
        assert!(check_rest("a.test").is_ok());
        assert_eq!(rest("a.test", None).wait.as_secs(), 20);
        assert!(check_rest("a.test").is_err());
        assert_eq!(rest("a.test", None).wait.as_secs(), 40);
        assert_eq!(rest("a.test", Some(5)).wait.as_secs(), 5);
        assert!(check_rest("b.test").is_ok());
    }
}
