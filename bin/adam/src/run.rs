//! The outside of the app: the screen, the keys, the places, the disk. It does what the app says and tells it what happened.
use crate::app::{App, Do, Msg};
use crate::disk::{Disk, FileVault};
use crate::ui;
use adam_tui_core::{Account, Events, Fault, Login, LoginKind, Model, Place, Vault as _, checked_url};
use adam_tui_local::{Here, Setup};
use adam_tui_server::{Door, Found, Server, SessionKeys};
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste, Event, EventStream, KeyEventKind};
use futures::StreamExt as _;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// A login, and the place behind it.
type Made = (String, Result<Arc<dyn Place>, Fault>);

pub struct Outside {
    pub disk: Arc<Disk>,
    pub vault: Arc<FileVault>,
    folder: PathBuf,
    places: BTreeMap<String, Arc<dyn Place>>,
    to: mpsc::UnboundedSender<Msg>,
    from: mpsc::UnboundedReceiver<Msg>,
    made: mpsc::UnboundedReceiver<Made>,
    make: mpsc::UnboundedSender<Made>,
    signing: Option<JoinHandle<()>>,
    /// Logins that come from the environment are never written.
    pub keep_logins: bool,
}

impl Outside {
    pub fn new(disk: Disk, vault: FileVault, folder: PathBuf, keep_logins: bool) -> Self {
        let (to, from) = mpsc::unbounded_channel();
        let (make, made) = mpsc::unbounded_channel();
        Self { disk: Arc::new(disk), vault: Arc::new(vault), folder, places: BTreeMap::new(), to, from, made, make, signing: None, keep_logins }
    }

    fn tell(&self, msg: Msg) {
        let _ = self.to.send(msg);
    }

    /// Passes the events of a call to the app.
    fn events(&self, chat: String, late: fn(String, Fault) -> Msg, call: impl Future<Output = Result<Events, Fault>> + Send + 'static) {
        let to = self.to.clone();
        tokio::spawn(async move {
            match call.await {
                Ok(mut events) => {
                    while let Some(event) = events.next().await {
                        if to.send(Msg::Event { chat: chat.clone(), event }).is_err() {
                            return;
                        }
                    }
                }
                Err(fault) => {
                    let _ = to.send(late(chat, fault));
                }
            }
        });
    }

    fn all(&mut self, app: &App, todo: Vec<Do>) -> bool {
        let mut quit = false;
        for one in todo {
            quit |= self.one(app, one);
        }
        quit
    }

    /// Returns true to leave.
    fn one(&mut self, app: &App, todo: Do) -> bool {
        let failed = |chat, fault| Msg::Failed { chat, fault };
        let unanswered = |chat, fault| Msg::NotAnswered { chat, fault };
        macro_rules! place {
            ($login:expr, $chat:expr) => {
                match self.places.get(&$login).cloned() {
                    Some(place) => place,
                    None => {
                        self.tell(Msg::Failed { chat: $chat, fault: Fault::Failed("This server is not connected.".into()) });
                        return false;
                    }
                }
            };
        }
        match todo {
            Do::Quit => return true,
            Do::Connect(login) => {
                let (make, vault, folder) = (self.make.clone(), self.vault.clone(), self.folder.clone());
                let state = self.disk.state(&folder, &login.name);
                let old = self.places.remove(&login.name);
                let picked = app.settings.models.get(&login.name).cloned();
                tokio::spawn(async move {
                    if let Some(old) = old {
                        old.close().await;
                    }
                    let name = login.name.clone();
                    let _ = make.send((name, connect(login, vault, folder, state, picked).await));
                });
            }
            Do::Say { chat, login, say } => {
                let place = place!(login, chat);
                self.events(chat, failed, async move { place.say(say).await });
            }
            Do::Follow { chat, login, at, run } => {
                let place = place!(login, chat);
                self.events(chat, failed, async move { place.follow(&at, &run).await });
            }
            Do::Answer { chat, login, at, run, call, answer } => {
                let place = place!(login, chat);
                self.events(chat, unanswered, async move { place.answer(&at, &run, &call, answer).await });
            }
            Do::Reply { chat, login, at, run, text } => {
                let place = place!(login, chat);
                self.events(chat, unanswered, async move { place.reply(&at, &run, &text).await });
            }
            Do::Choose { chat, login, at, run, answers } => {
                let place = place!(login, chat);
                self.events(chat, unanswered, async move { place.choose(&at, &run, answers).await });
            }
            Do::Steer { chat, login, at, run, text } => {
                let place = place!(login, chat);
                let to = self.to.clone();
                tokio::spawn(async move {
                    if let Err(fault) = place.steer(&at, &run, &text).await {
                        let _ = to.send(Msg::NotSteered { chat, fault });
                    }
                });
            }
            Do::Stop { chat, login, run } => {
                let place = place!(login, chat);
                let to = self.to.clone();
                tokio::spawn(async move {
                    if let Err(fault) = place.stop(&run).await {
                        let _ = to.send(Msg::Notice(format!("It could not be stopped: {fault}")));
                    }
                });
            }
            Do::Forget(chat) => self.disk.forget_chat(&chat),
            Do::Look(url) => {
                let to = self.to.clone();
                self.sign(async move {
                    let found = match checked_url(&url) {
                        Ok(url) => Door::look(&url, None, None).await,
                        Err(fault) => Err(fault),
                    };
                    let _ = to.send(Msg::Looked(found));
                });
            }
            Do::SignIn { login, key } => {
                let (to, vault) = (self.to.clone(), self.vault.clone());
                self.sign(async move {
                    let done = sign_in(login, key, &vault, &to).await;
                    let _ = to.send(Msg::SignedIn(done));
                });
            }
            Do::CancelSignIn => {
                if let Some(task) = self.signing.take() {
                    task.abort();
                }
            }
            Do::SignOut(login) => {
                if let Err(fault) = self.vault.put(&login, None) {
                    self.tell(Msg::Notice(fault.to_string()));
                }
                if let Some(place) = self.places.remove(&login) {
                    tokio::spawn(async move { place.close().await });
                }
            }
            Do::SaveLogins => {
                if self.keep_logins
                    && let Err(fault) = self.disk.save_logins(&app.logins)
                {
                    self.tell(Msg::Notice(fault.to_string()));
                }
            }
            Do::SaveSettings => {
                if let Err(fault) = self.disk.save_settings(&app.settings) {
                    self.tell(Msg::Notice(fault.to_string()));
                }
            }
        }
        false
    }

    fn sign(&mut self, work: impl Future<Output = ()> + Send + 'static) {
        if let Some(task) = self.signing.replace(tokio::spawn(work)) {
            task.abort();
        }
    }

    fn save(&self, app: &mut App) {
        for id in std::mem::take(&mut app.changed) {
            if let Some(chat) = app.chats.iter().find(|c| c.id == id)
                && let Err(fault) = self.disk.save_chat(chat)
            {
                app.notice(fault.to_string());
            }
        }
    }

    fn take(&mut self, name: String, place: Result<Arc<dyn Place>, Fault>) -> Msg {
        let about = place.map(|place| {
            let about = place.about().clone();
            self.places.insert(name.clone(), place);
            about
        });
        Msg::Connected { login: name, about }
    }

    /// Runs the app on the screen until the person leaves.
    pub async fn screen(mut self, mut app: App, first: Option<String>) -> Result<(), Fault> {
        let folder = self.folder.clone();
        let to = self.to.clone();
        tokio::task::spawn_blocking(move || {
            let _ = to.send(Msg::Files(files(&folder)));
        });
        let mut todo = app.start();
        if let Some(text) = first {
            app.input = text;
            todo.extend(app.send());
        }
        let mut screen = ratatui::try_init().map_err(Fault::new)?;
        let _ = crossterm::execute!(std::io::stdout(), EnableBracketedPaste);
        let colours = std::env::var("COLORTERM").is_ok_and(|c| c == "truecolor" || c == "24bit");
        let began = Instant::now();
        let mut keys = EventStream::new();
        let mut quit = self.all(&app, todo);
        let mut saved = Instant::now();
        let result = loop {
            if quit {
                break Ok(());
            }
            app.now = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
            if let Err(e) = screen.draw(|f| ui::draw(f.buffer_mut(), &app, colours)) {
                break Err(Fault::new(e));
            }
            let busy = app.chats.iter().any(|c| c.live);
            let pause = Duration::from_millis(if busy { 90 } else { 140 });
            let todo = tokio::select! {
                key = keys.next() => match key {
                    Some(Ok(Event::Key(key))) if key.kind != KeyEventKind::Release => app.key(key),
                    Some(Ok(Event::Paste(text))) => { app.paste(&text); vec![] }
                    Some(Ok(_)) => vec![],
                    Some(Err(e)) => break Err(Fault::new(e)),
                    None => break Ok(()),
                },
                Some((name, place)) = self.made.recv() => { let msg = self.take(name, place); app.hear(msg) }
                Some(msg) = self.from.recv() => {
                    let mut todo = app.hear(msg);
                    // A burst of pieces is drawn once.
                    while let Ok(msg) = self.from.try_recv() {
                        todo.extend(app.hear(msg));
                    }
                    todo
                }
                () = tokio::time::sleep(pause) => vec![],
            };
            quit = self.all(&app, todo);
            // Pieces come fast; the chat is written once a second, and when it rests.
            if saved.elapsed() > Duration::from_secs(1) || !busy {
                self.save(&mut app);
                saved = Instant::now();
            }
        };
        self.save(&mut app);
        let _ = crossterm::execute!(std::io::stdout(), DisableBracketedPaste);
        ratatui::restore();
        for place in self.places.values() {
            place.close().await;
        }
        result
    }
}

async fn sign_in(login: Login, key: Option<String>, vault: &FileVault, to: &mpsc::UnboundedSender<Msg>) -> Result<Login, Fault> {
    let tokens = match (&login.account, key) {
        (_, Some(key)) => Some(crate::auth::key(key)),
        (Account::Browser { issuer, client }, None) => {
            let code = Door::code(issuer, client).await?;
            open_page(&code.link);
            let _ = to.send(Msg::Code(code.clone()));
            Some(Door::wait(issuer, client, &code).await?)
        }
        (_, None) => None,
    };
    let found = Found { kind: login.kind.clone(), url: login.url.clone(), account: login.account.clone(), title: None };
    Door::check(&found, tokens.as_ref().map(|t| t.access.as_str())).await?;
    vault.put(&login.name, tokens.as_ref())?;
    Ok(login)
}

/// Opens the sign-in page. Where there is no browser, the person reads the address on the screen.
fn open_page(link: &str) {
    let (program, before): (&str, &[&str]) = match std::env::consts::OS {
        "macos" => ("open", &[]),
        "windows" => ("rundll32", &["url.dll,FileProtocolHandler"]),
        _ => ("xdg-open", &[]),
    };
    let null = std::process::Stdio::null;
    if let Ok(mut child) = std::process::Command::new(program).args(before).arg(link).stdin(null()).stdout(null()).stderr(null()).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

async fn connect(login: Login, vault: Arc<FileVault>, folder: PathBuf, state: PathBuf, picked: Option<String>) -> Result<Arc<dyn Place>, Fault> {
    let keys = Arc::new(SessionKeys::new(login.clone(), vault));
    let LoginKind::Models { wire, model } = login.kind.clone() else {
        return Ok(Arc::new(Server::connect(&login.url, keys).await?));
    };
    use adam_tui_core::Keys as _;
    let key = keys.key().await?;
    let mut models = adam_tui_server::models(&login.url, key.as_deref()).await?;
    if let Some(model) = &model
        && !models.iter().any(|m| m.id == *model)
    {
        models.insert(0, Model { id: model.clone(), window: None });
    }
    let offered = |id: &String| models.iter().any(|m| m.id == *id);
    let first = picked.filter(offered).or(model).or_else(|| models.first().map(|m| m.id.clone()));
    let model = first.ok_or_else(|| Fault::Failed(format!("{} has no model that can do this work.", login.host())))?;
    Ok(Arc::new(Here::start(Setup { folder, state, base_url: login.url, wire, models, model, keys }).await?))
}

/// The files of the folder that are not ignored, for `@`.
fn files(folder: &Path) -> Vec<String> {
    let found = ignore::WalkBuilder::new(folder).max_depth(Some(12)).build().flatten();
    let plain = found.filter(|f| f.file_type().is_some_and(|t| t.is_file()));
    plain
        .filter_map(|f| Some(f.path().strip_prefix(folder).ok()?.to_str()?.replace('\\', "/")))
        .filter(|f| !f.chars().any(char::is_control))
        .take(20_000)
        .collect()
}

/// The branch of the folder, read from its `.git` without running git.
pub fn branch(folder: &Path) -> Option<String> {
    let git = folder.ancestors().map(|f| f.join(".git")).find(|g| g.exists())?;
    let git = if git.is_file() {
        let link = std::fs::read_to_string(&git).ok()?;
        git.parent()?.join(link.strip_prefix("gitdir:")?.trim())
    } else {
        git
    };
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    Some(adam_tui_core::line(head.strip_prefix("ref: refs/heads/").unwrap_or(head.get(..7)?)))
}

/// The login the environment names, for scripts.
pub fn from_env(vault: &FileVault) -> Result<Option<Login>, Fault> {
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    let Some(url) = env("MODEL_BASE_URL") else { return Ok(None) };
    let key = env("MODEL_API_KEY");
    let login = crate::auth::own(&url, env("MODEL"), key.is_some())?;
    if let Some(key) = key {
        vault.give(&login.name, key);
    }
    Ok(Some(login))
}
