//! What is kept on this computer: settings, logins, keys and chats. Only the person may read it.
use crate::app::Chat;
use adam_tui_core::{Fault, Logins, Tokens, Vault};
use adam_tui_local::{private_dir, write_private};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub light: bool,
    /// The model picked last, for each login.
    pub models: BTreeMap<String, String>,
}

pub struct Disk {
    config: PathBuf,
    data: PathBuf,
}

/// A chat on disk is dropped when a later program cannot read it, never half read.
fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, Fault> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| Fault::Failed(format!("{} cannot be read: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Fault::Failed(format!("{} cannot be read: {e}", path.display()))),
    }
}

fn write<T: Serialize>(path: &Path, what: &T) -> Result<(), Fault> {
    write_private(path, &serde_json::to_vec_pretty(what).map_err(Fault::new)?)
}

impl Disk {
    /// `ADAM_HOME` puts everything in one folder.
    pub fn open() -> Result<Self, Fault> {
        let (config, data) = match std::env::var_os("ADAM_HOME").filter(|h| !h.is_empty()) {
            Some(home) => (PathBuf::from(&home), PathBuf::from(home)),
            None => {
                let dirs = directories::ProjectDirs::from("", "", "adam-tui")
                    .ok_or_else(|| Fault::Failed("This computer has no home folder for me. Set ADAM_HOME.".into()))?;
                (dirs.config_dir().into(), dirs.data_local_dir().into())
            }
        };
        private_dir(&config)?;
        private_dir(&data.join("chats"))?;
        Ok(Self { config, data })
    }

    pub fn settings(&self) -> Settings {
        read(&self.config.join("settings.json")).ok().flatten().unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<(), Fault> {
        write(&self.config.join("settings.json"), settings)
    }

    pub fn logins(&self) -> Result<Logins, Fault> {
        Ok(read(&self.config.join("logins.json"))?.unwrap_or_default())
    }

    pub fn save_logins(&self, logins: &Logins) -> Result<(), Fault> {
        write(&self.config.join("logins.json"), logins)
    }

    pub fn vault(&self) -> FileVault {
        FileVault { path: self.config.join("keys.json"), given: Mutex::default() }
    }

    /// Where the saved steps of a folder go, apart for each login.
    pub fn state(&self, folder: &Path, login: &str) -> PathBuf {
        let name: String = Sha256::digest(folder.as_os_str().as_encoded_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
        self.data.join("work").join(name).join(login)
    }

    pub fn chats(&self) -> Vec<Chat> {
        let files = std::fs::read_dir(self.data.join("chats")).into_iter().flatten().flatten();
        let mut chats: Vec<Chat> = files.filter(|f| f.path().extension().is_some_and(|e| e == "json")).filter_map(|f| read(&f.path()).ok().flatten()).collect();
        chats.sort_by_key(|c| std::cmp::Reverse(c.updated));
        chats
    }

    pub fn save_chat(&self, chat: &Chat) -> Result<(), Fault> {
        write(&self.data.join("chats").join(format!("{}.json", chat.id)), chat)
    }

    pub fn forget_chat(&self, id: &str) {
        let _ = std::fs::remove_file(self.data.join("chats").join(format!("{id}.json")));
    }
}

/// Keys in a file that only the person may read.
pub struct FileVault {
    path: PathBuf,
    /// Keys from the environment. They are never written.
    given: Mutex<BTreeMap<String, Tokens>>,
}

impl FileVault {
    pub fn give(&self, login: &str, key: String) {
        if let Ok(mut given) = self.given.lock() {
            given.insert(login.into(), Tokens { access: key, refresh: None, expires: None });
        }
    }

    fn lock(&self) -> Result<std::fs::File, Fault> {
        let file = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(self.path.with_extension("lock")).map_err(Fault::new)?;
        file.lock().map_err(Fault::new)?;
        Ok(file)
    }
}

impl Vault for FileVault {
    fn get(&self, login: &str) -> Result<Option<Tokens>, Fault> {
        if let Some(given) = self.given.lock().ok().and_then(|g| g.get(login).cloned()) {
            return Ok(Some(given));
        }
        Ok(read::<BTreeMap<String, Tokens>>(&self.path)?.unwrap_or_default().remove(login))
    }

    fn put(&self, login: &str, tokens: Option<&Tokens>) -> Result<(), Fault> {
        let mut all = read::<BTreeMap<String, Tokens>>(&self.path)?.unwrap_or_default();
        match tokens {
            Some(tokens) => all.insert(login.into(), tokens.clone()),
            None => all.remove(login),
        };
        write(&self.path, &all)
    }

    fn alone(&self) -> Result<Box<dyn Send>, Fault> {
        Ok(Box::new(self.lock()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_private_and_the_ones_given_are_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let vault = FileVault { path: dir.path().join("keys.json"), given: Mutex::default() };
        let key = |k: &str| Tokens { access: k.into(), refresh: None, expires: None };
        vault.put("a", Some(&key("1"))).unwrap();
        vault.give("b", "2".into());
        assert_eq!(vault.get("a").unwrap(), Some(key("1")));
        assert_eq!(vault.get("b").unwrap(), Some(key("2")));
        assert!(!std::fs::read_to_string(&vault.path).unwrap().contains("\"b\""));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&vault.path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        vault.put("a", None).unwrap();
        assert_eq!(vault.get("a").unwrap(), None);
    }
}
