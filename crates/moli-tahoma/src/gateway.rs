//! Minimal HTTPS client for a TaHoma box's local API: the pinned connection
//! of `moli-net` (trust on first use), plus the person's token.

use anyhow::{Context as _, anyhow, bail};
use http::StatusCode;
use moli_net::{Method, PinnedHttps};
use serde_json::{Value as Json, json};

pub const PORT: u16 = 8443;
const BASE: &str = "/enduser-mobile-web/1/enduserAPI";

/// The box refused the token.
#[derive(Debug)]
pub struct TokenRejected;

impl std::fmt::Display for TokenRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("tahoma token rejected")
    }
}

impl std::error::Error for TokenRejected {}

/// One box and its token.
pub struct Gateway {
    http: PinnedHttps,
    token: String,
}

impl std::fmt::Debug for Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the token: it opens every shutter of the house.
        f.debug_struct("Gateway")
            .field("http", &self.http)
            .finish_non_exhaustive()
    }
}

impl Gateway {
    /// `pin`: the box's certificate fingerprint, always known before the
    /// token is sent (see [`Gateway::first_contact`]).
    pub fn new(host: &str, port: u16, pin: String, token: String) -> anyhow::Result<Self> {
        Ok(Self {
            http: PinnedHttps::new(host, port, Some(pin))?,
            token,
        })
    }

    /// A bare handshake, nothing sent: the fingerprint of the certificate
    /// the box presents, to store before the token leaves.
    pub async fn first_contact(host: &str, port: u16) -> anyhow::Result<String> {
        let probe = PinnedHttps::new(host, port, None)?;
        probe.handshake().await.context("first contact")?;
        probe.pinned_fingerprint().context("no certificate seen")
    }

    /// A request on the shared connection. Every one we send is safe to
    /// repeat: reads, and orders that name where a shutter goes.
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<&Json>,
    ) -> anyhow::Result<(StatusCode, Json)> {
        let builder = self
            .http
            .request(method, &format!("{BASE}{path}"))
            .header("authorization", format!("Bearer {}", self.token));
        let request = match body {
            Some(body) => moli_net::json_body(builder, body)?,
            None => moli_net::empty(builder)?,
        };
        let (status, body) = self.http.send(request).await?;
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(anyhow!(TokenRejected));
        }
        Ok((status, serde_json::from_slice(&body).unwrap_or_default()))
    }

    /// Every device of the house, with its states.
    pub async fn setup(&self) -> anyhow::Result<Json> {
        let (status, body) = self.call(Method::GET, "/setup", None).await?;
        if !status.is_success() {
            bail!("tahoma setup refused: {status}{}", said(&body));
        }
        Ok(body)
    }

    /// Opens an event listener. The box forgets it when nobody fetches.
    pub async fn listen(&self) -> anyhow::Result<String> {
        let (status, body) = self
            .call(Method::POST, "/events/register", Some(&json!({})))
            .await?;
        if !status.is_success() {
            bail!("tahoma events refused: {status}{}", said(&body));
        }
        let id = body["id"].as_str().context("no listener id")?;
        // It goes into a path.
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            bail!("tahoma listener id not understood");
        }
        Ok(id.to_owned())
    }

    /// What happened since the last call. `None`: the box no longer knows
    /// this listener (it restarted, or we were silent too long).
    pub async fn events(&self, listener: &str) -> anyhow::Result<Option<Vec<Json>>> {
        let (status, body) = self
            .call(Method::POST, &format!("/events/{listener}/fetch"), None)
            .await?;
        if !status.is_success() {
            tracing::debug!(%status, "tahoma event listener lost");
            return Ok(None);
        }
        Ok(Some(match body {
            Json::Array(events) => events,
            _ => Vec::new(),
        }))
    }

    /// Gives one device one command. Returns the execution's id: the box
    /// took the order, the device has not moved yet.
    pub async fn execute(
        &self,
        url: &str,
        command: &str,
        parameters: &[i64],
    ) -> anyhow::Result<String> {
        let body = json!({
            "label": "Moli OS",
            "actions": [{
                "deviceURL": url,
                "commands": [{ "name": command, "parameters": parameters }],
            }],
        });
        let (status, answer) = self.call(Method::POST, "/exec/apply", Some(&body)).await?;
        if !status.is_success() {
            bail!("{status}{}", said(&answer));
        }
        Ok(answer["execId"].as_str().unwrap_or_default().to_owned())
    }
}

/// The box's own words, when it gives some.
fn said(body: &Json) -> String {
    body["error"]
        .as_str()
        .map(|e| format!(" ({})", e.chars().take(200).collect::<String>()))
        .unwrap_or_default()
}
