//! Signing in: what a server is, a browser sign-in with a code (RFC 8628), and a key that renews itself.
use crate::http::{get, post_form};
use adam_tui_core::{Account, Fault, Keys, Login, LoginKind, Model, Tokens, Vault, Wire, checked_url, line};
use async_trait::async_trait;
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

const DEVICE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// The public client the sign-in server of an Adam gateway has for a person's own tools.
const CLIENT: &str = "another-tools";
/// A key is renewed when it has less than this left.
const EARLY: u64 = 60;

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What answers at an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub kind: LoginKind,
    pub url: String,
    pub account: Account,
    /// What it calls itself.
    pub title: Option<String>,
}

/// What the person has to do in the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    /// The page, and the page with the code in it.
    pub page: String,
    pub link: String,
    pub code: String,
    device: String,
    interval: u64,
    until: u64,
}

/// Signing in to servers.
pub struct Door;

impl Door {
    /// Asks the server what it is. `issuer` is the sign-in server the person named.
    pub async fn look(url: &Url, issuer: Option<&str>, client: Option<&str>) -> Result<Found, Fault> {
        let named = |issuer: &str| Account::Browser { issuer: issuer.trim_end_matches('/').into(), client: client.unwrap_or(CLIENT).into() };
        let at = |path: &str| url.join(path).map_err(Fault::new);
        let card = get(&at("/.well-known/agent-card.json")?, None).await?;
        if card.ok() && card.body["supportedInterfaces"].is_array() {
            let schemes = card.body["securitySchemes"].as_object().filter(|s| !s.is_empty());
            let offered = schemes.and_then(|all| all.values().find_map(|s| s["openIdConnectSecurityScheme"]["openIdConnectUrl"].as_str().and_then(issuer_of)));
            let account = match (issuer, offered.filter(|i| same_site(url, i)), schemes) {
                (Some(issuer), _, _) => named(checked_url(issuer)?.as_str()),
                (None, Some(issuer), _) if client.is_some() => named(&issuer),
                (None, _, None) => Account::Open,
                _ => Account::Token,
            };
            let title = card.body["name"].as_str().map(line);
            return Ok(Found { kind: LoginKind::Agent, url: url.as_str().into(), account, title });
        }
        // The catalogue of an Adam gateway names its sign-in server.
        let catalog = get(&at("/.well-known/api-catalog")?, None).await.ok().filter(|a| a.ok());
        let offered = catalog.as_ref().and_then(|c| {
            let links = c.body["linkset"].as_array()?.iter().flat_map(|l| l["item"].as_array().into_iter().flatten());
            links.filter_map(|i| i["href"].as_str()).find_map(issuer_of)
        });
        let base = url.as_str().trim_end_matches('/').to_owned();
        for base in [base.clone(), format!("{base}/v1"), format!("{base}/openai/v1")] {
            let list = get(&Url::parse(&format!("{base}/models")).map_err(Fault::new)?, None).await?;
            let refused = matches!(list.status, 401 | 403);
            if !(refused || list.ok() && list.body["data"].is_array()) {
                continue;
            }
            let account = match (issuer, offered.as_ref().filter(|i| same_site(url, i))) {
                (Some(issuer), _) => named(checked_url(issuer)?.as_str()),
                (None, Some(issuer)) => named(issuer),
                // A list that is open to all may still belong to models that are not, but a server of one's own has neither.
                (None, None) if !refused && url.scheme() == "http" => Account::Open,
                _ => Account::Token,
            };
            let wire = if catalog.is_some() { Wire::Responses } else { Wire::Chat };
            return Ok(Found { kind: LoginKind::Models { wire, model: None }, url: base, account, title: None });
        }
        Err(Fault::Failed(format!("Neither an Adam nor a model server answers at {}.", url.host_str().unwrap_or("this address"))))
    }

    /// Starts a sign-in in the browser.
    pub async fn code(issuer: &str, client: &str) -> Result<Code, Fault> {
        let home = checked_url(issuer)?;
        let (start, _) = endpoints(&home).await?;
        let answer = post_form(&start, &[("client_id", client), ("scope", "offline_access")]).await?;
        let word = |name: &str| answer.body[name].as_str().map(line);
        let (Some(device), Some(code), Some(page)) =
            (answer.body["device_code"].as_str(), word("user_code"), word("verification_uri").or_else(|| word("verification_uri_complete")))
        else {
            return Err(Fault::Failed(format!("The sign-in did not start ({}).", answer.status)));
        };
        let link = word("verification_uri_complete").unwrap_or_else(|| page.clone());
        for address in [&page, &link] {
            if !same_site(&home, address) || checked_url(address).is_err() {
                return Err(Fault::Failed("The sign-in page is not on the sign-in server.".into()));
            }
        }
        let number = |name: &str, other: u64| answer.body[name].as_u64().filter(|n| *n > 0).unwrap_or(other);
        Ok(Code { page, link, code, device: device.into(), interval: number("interval", 5), until: now() + number("expires_in", 600) })
    }

    /// Waits until the person said yes in the browser.
    pub async fn wait(issuer: &str, client: &str, code: &Code) -> Result<Tokens, Fault> {
        let (_, token) = endpoints(&checked_url(issuer)?).await?;
        let mut pause = code.interval;
        while now() < code.until {
            tokio::time::sleep(Duration::from_secs(pause)).await;
            let form = [("grant_type", DEVICE), ("client_id", client), ("device_code", &code.device)];
            // A lost connection is not a no.
            let Ok(answer) = post_form(&token, &form).await else { continue };
            if answer.ok() {
                return read_tokens(&answer.body, None);
            }
            match answer.body["error"].as_str() {
                Some("authorization_pending") => {}
                Some("slow_down") => pause += 5,
                Some("access_denied") => return Err(Fault::Failed("You said no in the browser.".into())),
                Some("expired_token") => break,
                // A server that restarts.
                None if answer.status >= 500 => {}
                _ => return Err(Fault::Failed(format!("The sign-in failed ({}).", answer.status))),
            }
        }
        Err(Fault::Failed("Nobody said yes in time. Try again.".into()))
    }

    /// Whether the server takes the key, before it is saved.
    pub async fn check(found: &Found, key: Option<&str>) -> Result<(), Fault> {
        match found.kind {
            LoginKind::Models { .. } => models(&found.url, key).await.map(|_| ()),
            LoginKind::Agent => crate::Server::connect(&found.url, Arc::new(Given(key.map(str::to_owned)))).await.map(|_| ()),
        }
    }
}

/// A key that is tried, not kept.
struct Given(Option<String>);

#[async_trait]
impl Keys for Given {
    async fn key(&self) -> Result<Option<String>, Fault> {
        Ok(self.0.clone())
    }

    async fn refused(&self, _sent: &str) -> bool {
        false
    }
}

/// The issuer of a discovery address.
fn issuer_of(address: &str) -> Option<String> {
    address.strip_suffix("/.well-known/openid-configuration").map(str::to_owned)
}

/// Whether `other` belongs to the server at `url`. A server that names a sign-in server of somebody else would get that
/// one's key, so the person has to name it themselves.
fn same_site(url: &Url, other: &str) -> bool {
    let Ok(other) = Url::parse(other) else { return false };
    let (Some(a), Some(b)) = (url.host_str(), other.host_str()) else { return false };
    if a == b {
        return true;
    }
    match a.split_once('.') {
        Some((_, parent)) if url.domain().is_some() && parent.contains('.') => b == parent || b.ends_with(&format!(".{parent}")),
        _ => false,
    }
}

/// Where a sign-in starts, and where its tokens come from.
async fn endpoints(issuer: &Url) -> Result<(Url, Url), Fault> {
    let base = issuer.as_str().trim_end_matches('/');
    let about = get(&Url::parse(&format!("{base}/.well-known/openid-configuration")).map_err(Fault::new)?, None).await?;
    let at = |name: &str| {
        let found = about.body[name].as_str().filter(|a| same_site(issuer, a)).and_then(|a| checked_url(a).ok());
        found.ok_or_else(|| Fault::Failed(format!("{} offers no sign-in with a code.", issuer.host_str().unwrap_or(base))))
    };
    Ok((at("device_authorization_endpoint")?, at("token_endpoint")?))
}

fn read_tokens(body: &Value, old: Option<&str>) -> Result<Tokens, Fault> {
    let access = body["access_token"].as_str().ok_or_else(|| Fault::Failed("The sign-in server sent no key.".into()))?;
    Ok(Tokens {
        access: access.into(),
        refresh: body["refresh_token"].as_str().or(old).map(str::to_owned),
        expires: Some(now() + body["expires_in"].as_u64().unwrap_or(300)),
    })
}

/// The models that can do this work: they write words, and call tools when the list says so.
pub async fn models(base: &str, key: Option<&str>) -> Result<Vec<Model>, Fault> {
    let url = checked_url(&format!("{}/models", base.trim_end_matches('/')))?;
    let answer = get(&url, key).await?;
    match answer.status {
        200..300 => Ok(read_models(&answer.body)),
        401 | 403 => Err(Fault::SignIn("The server does not take this key.".into())),
        status => Err(Fault::Failed(format!("There is no list of models at this address ({status}). It often ends in /v1."))),
    }
}

fn read_models(body: &Value) -> Vec<Model> {
    let has = |v: &Value, word: &str| v.as_array().is_none_or(|all| all.iter().any(|w| w == word));
    body["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| has(&m["architecture"]["output_modalities"], "text") && has(&m["supported_parameters"], "tools") && m["context_length"] != 0)
        .filter_map(|m| {
            let window = m["context_length"].as_u64().or_else(|| m["meta"]["n_ctx"].as_u64());
            Some(Model { id: line(m["id"].as_str()?), window })
        })
        .collect()
}

/// The key of a login, renewed before it ends.
pub struct SessionKeys {
    login: Login,
    vault: Arc<dyn Vault>,
    one: tokio::sync::Mutex<()>,
}

impl SessionKeys {
    pub fn new(login: Login, vault: Arc<dyn Vault>) -> Self {
        Self { login, vault, one: tokio::sync::Mutex::default() }
    }

    fn out(&self) -> Fault {
        Fault::SignIn(format!("Your sign-in to {0} has ended. Sign in again: adam auth login {0}", self.login.name))
    }

    /// Trades the refresh token. The server takes each one once, so only one program at a time may do it.
    async fn renew(&self, spent: &str) -> Result<String, Fault> {
        let Account::Browser { issuer, client } = &self.login.account else { return Err(self.out()) };
        let _one = self.one.lock().await;
        let vault = self.vault.clone();
        let _alone = tokio::task::spawn_blocking(move || vault.alone()).await.map_err(Fault::new)??;
        let held = self.vault.get(&self.login.name)?.ok_or_else(|| self.out())?;
        if held.access != spent {
            return Ok(held.access);
        }
        let refresh = held.refresh.ok_or_else(|| self.out())?;
        let (_, token) = endpoints(&checked_url(issuer)?).await?;
        let form = [("grant_type", "refresh_token"), ("client_id", client.as_str()), ("refresh_token", refresh.as_str())];
        let answer = post_form(&token, &form).await?;
        if !answer.ok() {
            return Err(match answer.body["error"].as_str() {
                Some("invalid_grant") => self.out(),
                _ => Fault::Failed(format!("The sign-in server answered {}.", answer.status)),
            });
        }
        let new = read_tokens(&answer.body, Some(&refresh))?;
        self.vault.put(&self.login.name, Some(&new))?;
        Ok(new.access)
    }
}

#[async_trait]
impl Keys for SessionKeys {
    async fn key(&self) -> Result<Option<String>, Fault> {
        if self.login.account == Account::Open {
            return Ok(None);
        }
        let held = self.vault.get(&self.login.name)?.ok_or_else(|| self.out())?;
        match held.expires {
            Some(end) if end < now() + EARLY => self.renew(&held.access).await.map(Some),
            _ => Ok(Some(held.access)),
        }
    }

    async fn refused(&self, key: &str) -> bool {
        self.renew(key).await.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_cannot_ask_for_the_key_of_another_one() {
        let at = |a: &str| Url::parse(a).unwrap();
        assert!(same_site(&at("https://api.acme.com"), "https://idp.acme.com"));
        assert!(same_site(&at("https://api.another.camer.digital/openai/v1"), "https://idp.another.camer.digital"));
        for other in ["https://idp.another.camer.digital", "https://evilacme.com", "nonsense"] {
            assert!(!same_site(&at("https://api.acme.com"), other), "{other}");
        }
        assert!(!same_site(&at("https://acme.com"), "https://evil.com"), "the ending alone is no owner");
        assert!(!same_site(&at("http://127.0.0.1:1"), "https://1.0.0.1"));
    }

    #[test]
    fn only_models_that_can_work_are_offered() {
        let list = serde_json::json!({"data": [
            {"id": "chat", "context_length": 9, "architecture": {"output_modalities": ["text"]}, "supported_parameters": ["tools"]},
            {"id": "voice", "context_length": 0, "architecture": {"output_modalities": ["audio"]}, "supported_parameters": []},
            {"id": "plain"},
        ]});
        let ids: Vec<String> = read_models(&list).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["chat", "plain"]);
    }
}
