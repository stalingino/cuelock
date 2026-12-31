use anyhow::{Context, Result};
use std::{io::Read, sync::OnceLock, time::Duration};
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

pub fn get_text(url: &str) -> Result<String> {
    let mut body = Vec::new();
    agent()
        .get(url)
        .call()
        .with_context(|| format!("could not reach {}", host(url)))?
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
