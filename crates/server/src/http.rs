use adam_tui_core::{Fault, checked_url};
use serde_json::Value;
use std::time::Duration;
use url::Url;

/// A client that follows no redirect: one could carry a token to an address nobody named.
pub fn client(url: &str) -> Result<reqwest::Client, Fault> {
    let url = checked_url(url)?;
    let mut http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("adam-tui/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10));
    if url.scheme() == "http" {
        http = http.no_proxy();
    }
    http.build().map_err(Fault::new)
}

/// What a server answered: its status, and its words when they are JSON.
pub struct Answer {
    pub status: u16,
    pub body: Value,
}

impl Answer {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// The most a small answer may weigh.
const MOST: usize = 4 * 1024 * 1024;

async fn read(sent: Result<reqwest::Response, reqwest::Error>, host: &str) -> Result<Answer, Fault> {
    let mut response = sent.map_err(|_| Fault::Failed(format!("{host} does not answer.")))?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    while let Some(piece) = response.chunk().await.map_err(Fault::new)? {
        bytes.extend_from_slice(&piece);
        if bytes.len() > MOST {
            return Err(Fault::Failed(format!("{host} sends too much.")));
        }
    }
    Ok(Answer { status, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null) })
}

fn host(url: &Url) -> String {
    url.host_str().unwrap_or("the server").to_owned()
}

pub async fn get(url: &Url, key: Option<&str>) -> Result<Answer, Fault> {
    let mut ask = client(url.as_str())?.get(url.clone()).timeout(Duration::from_secs(20)).header("accept", "application/json");
    if let Some(key) = key {
        ask = ask.bearer_auth(key);
    }
    read(ask.send().await, &host(url)).await
}

pub async fn post_form(url: &Url, form: &[(&str, &str)]) -> Result<Answer, Fault> {
    let ask = client(url.as_str())?.post(url.clone()).timeout(Duration::from_secs(20)).header("accept", "application/json").form(form);
    read(ask.send().await, &host(url)).await
}
