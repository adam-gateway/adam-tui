//! The logins: which servers the person uses, side by side, and which one is current. Secrets are not in it ([`Vault`]).
use crate::Fault;
use serde::{Deserialize, Serialize};
use url::{Host, Url};

/// The name of the login that `adam auth login` makes.
pub const ANOTHER: &str = "another";
/// The name for "no account".
const NONE: &str = "none";

/// How the models of a gateway are called.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Wire {
    Responses,
    Chat,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoginKind {
    /// An Adam that runs on a server.
    Agent,
    /// Models, for the Adam on this computer.
    Models { wire: Wire, model: Option<String> },
}

/// How the person signs in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Account {
    /// In the browser, at this sign-in server.
    Browser { issuer: String, client: String },
    /// With a token or a key.
    Token,
    /// The server wants none.
    Open,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    pub name: String,
    pub url: String,
    pub kind: LoginKind,
    pub account: Account,
}

impl Login {
    pub fn another() -> Self {
        Self {
            name: ANOTHER.into(),
            url: "https://api.another.camer.digital/openai/v1".into(),
            kind: LoginKind::Models { wire: Wire::Responses, model: None },
            account: Account::Browser { issuer: "https://idp.another.camer.digital".into(), client: "another-tools".into() },
        }
    }

    /// Where its Adam works.
    pub fn is_here(&self) -> bool {
        matches!(self.kind, LoginKind::Models { .. })
    }

    /// The server, as a person reads it.
    pub fn host(&self) -> String {
        Url::parse(&self.url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| self.url.clone())
    }
}

/// What the person typed after `login`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Another,
    /// No account: the person's own model.
    None,
    Saved(Login),
    New(Url),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Logins {
    pub all: Vec<Login>,
    pub current: Option<String>,
}

impl Logins {
    pub fn get(&self, name: &str) -> Option<&Login> {
        self.all.iter().find(|l| l.name == name)
    }

    pub fn current(&self) -> Option<&Login> {
        self.get(self.current.as_deref()?)
    }

    /// Reads `adam auth login <nothing|none|name|address>`.
    pub fn target(&self, word: Option<&str>) -> Result<Target, Fault> {
        let Some(word) = word.map(str::trim).filter(|w| !w.is_empty()) else {
            return Ok(Target::Another);
        };
        // A saved name wins, also over `another`: the person may have saved it with their own settings.
        if word != NONE
            && let Some(login) = self.get(word)
        {
            return Ok(Target::Saved(login.clone()));
        }
        match word {
            NONE => Ok(Target::None),
            ANOTHER => Ok(Target::Another),
            _ if word.contains("://") => checked_url(word).map(Target::New),
            _ if word.contains('.') || word.contains(':') => checked_url(&format!("https://{word}")).map(Target::New),
            _ => Err(Fault::Failed(format!("There is no login with the name {word}. For a new server, give its address: https://…"))),
        }
    }

    /// Saves `login` and makes it current. It takes the place of one with the same name.
    pub fn save(&mut self, login: Login) {
        self.current = Some(login.name.clone());
        match self.all.iter_mut().find(|l| l.name == login.name) {
            Some(old) => *old = login,
            None => self.all.push(login),
        }
    }

    pub fn switch(&mut self, name: &str) -> Result<(), Fault> {
        let found = self.get(name).ok_or_else(|| Fault::Failed(format!("There is no login with the name {name}.")))?;
        self.current = Some(found.name.clone());
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> Option<Login> {
        let at = self.all.iter().position(|l| l.name == name)?;
        let gone = self.all.remove(at);
        if self.current.as_deref() == Some(name) {
            self.current = self.all.first().map(|l| l.name.clone());
        }
        Some(gone)
    }

    /// A free name for a new server: the first telling part of its address.
    pub fn name_for(&self, url: &Url) -> String {
        let base = match url.host() {
            Some(Host::Domain(host)) => {
                let parts: Vec<&str> = host.split('.').collect();
                let plain = ["www", "api", "adam", "gateway", "agent", "agents"];
                parts[..parts.len().saturating_sub(1).max(1)].iter().find(|p| !plain.contains(p)).unwrap_or(&parts[0]).to_string()
            }
            _ => "local".into(),
        };
        let taken = |n: &str| n == NONE || n == ANOTHER || self.get(n).is_some_and(|l| l.url != url.as_str());
        (1..).map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") }).find(|n| !taken(n)).unwrap_or(base)
    }

    /// Whether the person may call a login so.
    pub fn check_name(name: &str) -> Result<(), Fault> {
        let plain = !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c));
        if !plain || name == NONE {
            return Err(Fault::Failed(format!("{name} cannot be a name: use letters, digits, - and _.")));
        }
        Ok(())
    }
}

/// An address a token may be sent to: `https`, or `http` on this computer.
pub fn checked_url(text: &str) -> Result<Url, Fault> {
    let url = Url::parse(text.trim()).map_err(|_| Fault::Failed(format!("{text} is not an address.")))?;
    let here = match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Fault::Failed("Leave the name and the password out of the address.".into()));
    }
    if url.scheme() == "https" || (url.scheme() == "http" && here) {
        Ok(url)
    } else {
        Err(Fault::Failed("The address must start with https://. Only this computer may use http://.".into()))
    }
}

/// What opens a server.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    /// Seconds since 1970; `None` for one that does not end.
    pub expires: Option<u64>,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens").field("expires", &self.expires).finish_non_exhaustive()
    }
}

/// Where tokens are kept, by the name of their login.
pub trait Vault: Send + Sync {
    fn get(&self, login: &str) -> Result<Option<Tokens>, Fault>;
    fn put(&self, login: &str, tokens: Option<&Tokens>) -> Result<(), Fault>;
    /// Runs `work` while no other program may renew a token.
    fn alone(&self) -> Result<Box<dyn Send>, Fault>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(names: &[&str]) -> Logins {
        let mut logins = Logins::default();
        for name in names {
            let mut login = Login::another();
            login.name = (*name).into();
            login.url = format!("https://{name}.example.com/");
            logins.save(login);
        }
        logins
    }

    #[test]
    fn a_word_after_login_is_nothing_none_a_name_or_an_address() {
        let logins = with(&["work"]);
        assert_eq!(logins.target(None), Ok(Target::Another));
        assert_eq!(logins.target(Some("another")), Ok(Target::Another));
        assert_eq!(logins.target(Some("none")), Ok(Target::None));
        assert!(matches!(logins.target(Some("work")), Ok(Target::Saved(l)) if l.name == "work"));
        assert!(matches!(logins.target(Some("https://adam.example.com")), Ok(Target::New(_))));
        assert!(matches!(logins.target(Some("adam.example.com")), Ok(Target::New(u)) if u.scheme() == "https"));
        assert!(logins.target(Some("wrok")).is_err(), "a typo is not a server");
    }

    #[test]
    fn a_token_never_leaves_the_computer_in_clear() {
        for bad in ["http://example.com", "http://10.0.0.4:8080", "ftp://localhost", "https://me:pw@example.com"] {
            assert!(checked_url(bad).is_err(), "{bad}");
        }
        for good in ["https://example.com", "http://localhost:9", "http://[::1]:9", "http://127.0.0.1:1"] {
            assert!(checked_url(good).is_ok(), "{good}");
        }
    }

    #[test]
    fn logins_stay_side_by_side() {
        let mut logins = with(&["another", "work"]);
        assert_eq!(logins.current().map(|l| l.name.as_str()), Some("work"));
        logins.switch("another").unwrap();
        assert!(logins.switch("nobody").is_err());
        assert!(logins.remove("another").is_some());
        assert_eq!(logins.current().map(|l| l.name.as_str()), Some("work"));
        logins.remove("work");
        assert_eq!(logins.current(), None);
    }

    #[test]
    fn a_new_server_gets_a_short_free_name() {
        let logins = with(&["example"]);
        let url = Url::parse("https://adam.acme.com").unwrap();
        assert_eq!(logins.name_for(&url), "acme");
        assert_eq!(logins.name_for(&Url::parse("https://api.example.org").unwrap()), "example-2");
        assert_eq!(logins.name_for(&Url::parse("http://127.0.0.1:8080").unwrap()), "local");
        assert!(Logins::check_name("none").is_err() && Logins::check_name("a b").is_err());
    }
}
