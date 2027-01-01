//! The app without a screen and without a network: what it knows, and what a key or a message changes. What has to happen
//! outside comes back as [`Do`].
use crate::ask::{self, Card};
use crate::auth;
use crate::disk::Settings;
use adam_tui_core::{
    About, Account, Answer, Answers, Entry, Event, Fault, How, Log, Login, LoginKind, Logins, Mode, QuestionSet, Say, Waits, checked_url, clean, line,
    needs_yes, scope,
};
use adam_tui_server::{Code, Found};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// One chat, as it is kept on disk.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Chat {
    pub id: String,
    pub title: String,
    /// The login it started with. It never moves to another one.
    pub login: String,
    pub folder: PathBuf,
    /// What the place calls the chat and its last run.
    pub at: Option<String>,
    pub run: Option<String>,
    pub log: Log,
    pub allowed: BTreeSet<String>,
    /// Seconds since 1970.
    pub updated: u64,
    /// Its events arrive in this program.
    #[serde(skip)]
    pub live: bool,
    /// When Adam began to work, and when it asked, on the app's clock.
    #[serde(skip)]
    pub since: u64,
    #[serde(skip)]
    pub asked: u64,
}

/// What has to happen outside.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Connect(Login),
    Say {
        chat: String,
        login: String,
        say: Say,
    },
    Follow {
        chat: String,
        login: String,
        at: String,
        run: String,
    },
    Steer {
        chat: String,
        login: String,
        at: String,
        run: String,
        text: String,
    },
    Answer {
        chat: String,
        login: String,
        at: String,
        run: String,
        call: String,
        answer: Answer,
    },
    Choose {
        chat: String,
        login: String,
        at: String,
        run: String,
        answers: Answers,
    },
    Reply {
        chat: String,
        login: String,
        at: String,
        run: String,
        text: String,
    },
    Stop {
        chat: String,
        login: String,
        run: String,
    },
    Forget(String),
    /// Ask a server what it is.
    Look(String),
    /// Sign in: in the browser, or with the key that is there.
    SignIn {
        login: Login,
        key: Option<String>,
    },
    CancelSignIn,
    SignOut(String),
    SaveLogins,
    SaveSettings,
    Quit,
}

/// What happened outside.
#[derive(Debug)]
pub enum Msg {
    Connected {
        login: String,
        about: Result<About, Fault>,
    },
    Event {
        chat: String,
        event: Event,
    },
    /// A call for the chat failed before it had events.
    Failed {
        chat: String,
        fault: Fault,
    },
    /// An answer did not arrive: the run still waits, so it is looked at again.
    NotAnswered {
        chat: String,
        fault: Fault,
    },
    /// Words to a working Adam did not arrive.
    NotSteered {
        chat: String,
        fault: Fault,
    },
    Looked(Result<Found, Fault>),
    Code(Code),
    SignedIn(Result<Login, Fault>),
    Files(Vec<String>),
    Notice(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum At {
    Connecting,
    Ready(About),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Flow {
    /// The address of a new server; `own` when it is for a model of the person's own.
    Address {
        own: bool,
    },
    Looking {
        own: bool,
    },
    Key(Login),
    Browser {
        login: Login,
        code: Option<Code>,
    },
    Checking,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // There is one, in the app.
pub enum Over {
    None,
    Commands,
    Files,
    Chats,
    Models,
    Logins,
    Flow { flow: Flow, field: String, wrong: Option<String> },
}

/// What can be chosen on the list of logins.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Saved(Login),
    Another,
    Own,
    Server,
}

pub const COMMANDS: [(&str, &str, &str); 9] = [
    ("/new", "Start a new chat", "ctrl+n"),
    ("/chats", "Open another chat", "ctrl+l"),
    ("/model", "Choose who answers", "ctrl+o"),
    ("/login", "Your logins: switch, add, sign out", "ctrl+s"),
    ("/helpers", "See the helpers at work", "ctrl+g"),
    ("/all", "Show all of each step", "ctrl+e"),
    ("/mode", "Ask first, change nothing, or change files", "tab"),
    ("/theme", "Light or dark", "ctrl+t"),
    ("/quit", "Leave. You can go on later", "ctrl+c"),
];

/// How long a question is on the screen before a key answers it: the person may be typing when it comes.
pub const LOOK_FIRST: u64 = 700;

pub struct App {
    /// Milliseconds since the program started.
    pub now: u64,
    pub settings: Settings,
    pub folder: PathBuf,
    pub branch: Option<String>,
    pub logins: Logins,
    pub places: BTreeMap<String, At>,
    pub chats: Vec<Chat>,
    pub open: Option<String>,
    pub mode: Mode,
    pub input: String,
    /// Where the next letter goes, in bytes.
    pub cursor: usize,
    pub over: Over,
    pub sel: usize,
    pub choice: usize,
    /// The person said no and writes what they want instead.
    pub instead: bool,
    /// Lines above the newest one.
    pub scroll: usize,
    pub all: bool,
    pub helpers: bool,
    pub files: Vec<String>,
    pub notice: Option<(String, u64)>,
    /// What waits for a place to be ready.
    waiting: Vec<Do>,
    /// The answers so far, by chat.
    cards: BTreeMap<String, Card>,
    /// Chats to write to disk.
    pub changed: BTreeSet<String>,
}

fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn login_of(todo: &Do) -> Option<&str> {
    match todo {
        Do::Say { login, .. }
        | Do::Follow { login, .. }
        | Do::Steer { login, .. }
        | Do::Answer { login, .. }
        | Do::Choose { login, .. }
        | Do::Reply { login, .. }
        | Do::Stop { login, .. } => Some(login),
        _ => None,
    }
}

fn chat_of(todo: &Do) -> Option<&str> {
    match todo {
        Do::Say { chat, .. }
        | Do::Follow { chat, .. }
        | Do::Steer { chat, .. }
        | Do::Answer { chat, .. }
        | Do::Choose { chat, .. }
        | Do::Reply { chat, .. }
        | Do::Stop { chat, .. } => Some(chat),
        _ => None,
    }
}

impl App {
    pub fn new(folder: PathBuf, branch: Option<String>, settings: Settings, logins: Logins, mut chats: Vec<Chat>) -> Self {
        for chat in &mut chats {
            // The program ended before the place took the message.
            if chat.run.is_none() && chat.log.waits != Waits::You {
                chat.log.waits = Waits::You;
                chat.log.note("This was not sent. Say it again.", true);
            }
        }
        Self {
            now: 0,
            settings,
            folder,
            branch,
            logins,
            places: BTreeMap::new(),
            chats,
            open: None,
            mode: Mode::Build,
            input: String::new(),
            cursor: 0,
            over: Over::None,
            sel: 0,
            choice: 0,
            instead: false,
            scroll: 0,
            all: false,
            helpers: true,
            files: vec![],
            notice: None,
            waiting: vec![],
            cards: BTreeMap::new(),
            changed: BTreeSet::new(),
        }
    }

    /// The first things to do.
    pub fn start(&mut self) -> Vec<Do> {
        match self.logins.current().cloned() {
            Some(login) => self.connect(&login.name),
            None => {
                self.over = Over::Logins;
                vec![]
            }
        }
    }

    pub fn chat(&self) -> Option<&Chat> {
        let id = self.open.as_deref()?;
        self.chats.iter().find(|c| c.id == id)
    }

    fn chat_mut(&mut self, id: &str) -> Option<&mut Chat> {
        self.changed.insert(id.to_owned());
        self.chats.iter_mut().find(|c| c.id == id)
    }

    /// The login the next message goes to: the open chat's own, or the current one.
    pub fn login(&self) -> Option<&Login> {
        match self.chat() {
            Some(chat) => self.logins.get(&chat.login),
            None => self.logins.current(),
        }
    }

    pub fn about(&self) -> Option<&About> {
        match self.places.get(&self.login()?.name)? {
            At::Ready(about) => Some(about),
            _ => None,
        }
    }

    pub fn model(&self) -> Option<String> {
        let login = self.login()?;
        let about = self.about()?;
        let picked = self.settings.models.get(&login.name).filter(|m| about.models.iter().any(|x| x.id == **m));
        picked.cloned().or_else(|| about.model.clone())
    }

    /// Chats of this folder, and those on servers.
    pub fn shown_chats(&self) -> Vec<&Chat> {
        let mut shown: Vec<&Chat> = self.chats.iter().filter(|c| c.folder == self.folder || self.logins.get(&c.login).is_some_and(|l| !l.is_here())).collect();
        shown.sort_by_key(|c| std::cmp::Reverse(c.updated));
        shown
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = self.logins.all.iter().cloned().map(Row::Saved).collect();
        if self.logins.get(adam_tui_core::ANOTHER).is_none() {
            rows.push(Row::Another);
        }
        if self.logins.get("none").is_none() {
            rows.push(Row::Own);
        }
        rows.push(Row::Server);
        rows
    }

    pub fn commands(&self) -> Vec<&'static (&'static str, &'static str, &'static str)> {
        let word = self.input.trim_start_matches('/').to_lowercase();
        COMMANDS.iter().filter(|c| c.0[1..].starts_with(&word) || (!word.is_empty() && c.1.to_lowercase().contains(&word))).collect()
    }

    /// The word after the `@` the cursor is on, and where it starts.
    fn at_word(&self) -> Option<(usize, &str)> {
        let before = &self.input[..self.cursor];
        let start = before.rfind(|c: char| c.is_whitespace()).map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8));
        Some((start, before[start..].strip_prefix('@')?))
    }

    pub fn found_files(&self) -> Vec<&String> {
        let Some((_, word)) = self.at_word() else { return vec![] };
        let word = word.to_lowercase();
        let mut found: Vec<&String> = self.files.iter().filter(|f| f.to_lowercase().contains(&word)).collect();
        // A match in the file's own name first, then the shorter path.
        found.sort_by_key(|f| (!f.rsplit('/').next().unwrap_or(f).to_lowercase().starts_with(&word), f.len()));
        found.truncate(8);
        found
    }

    fn connect(&mut self, name: &str) -> Vec<Do> {
        let Some(login) = self.logins.get(name).cloned() else { return vec![] };
        if matches!(self.places.get(name), Some(At::Connecting | At::Ready(_))) {
            return vec![];
        }
        self.places.insert(name.into(), At::Connecting);
        vec![Do::Connect(login)]
    }

    /// Does `todo` now, or when its place is ready.
    fn at_place(&mut self, todo: Do) -> Vec<Do> {
        let Some(login) = login_of(&todo).map(str::to_owned) else { return vec![todo] };
        if matches!(self.places.get(&login), Some(At::Ready(_))) {
            return vec![todo];
        }
        if self.logins.get(&login).is_none() {
            let text = format!("You are signed out of {login}. Sign in again: adam auth login {login}");
            if let Some(chat) = chat_of(&todo).map(str::to_owned).and_then(|id| self.chat_mut(&id)) {
                chat.log.apply(Event::Failed(text));
            }
            return vec![];
        }
        self.waiting.push(todo);
        self.connect(&login)
    }

    pub fn show(&mut self, id: Option<String>) -> Vec<Do> {
        self.open = id;
        self.over = Over::None;
        self.scroll = 0;
        self.sel = 0;
        self.choice = 0;
        self.instead = false;
        let login = self.chat().map(|c| c.login.clone()).or_else(|| self.logins.current.clone());
        let mut todo = login.map(|l| self.connect(&l)).unwrap_or_default();
        if let Some(login) = self.chat().map(|c| c.login.clone()).filter(|l| matches!(self.places.get(l), Some(At::Ready(_)))) {
            todo.extend(self.follow_all(&login));
        }
        todo
    }

    /// Looks again at every unfinished chat of a place.
    fn follow_all(&mut self, login: &str) -> Vec<Do> {
        let here = self.logins.get(login).is_some_and(Login::is_here);
        let mut todo = vec![];
        for chat in self.chats.iter_mut().filter(|c| c.login == login && !c.live && c.log.waits != Waits::You && (!here || c.folder == self.folder)) {
            if let (Some(at), Some(run)) = (chat.at.clone(), chat.run.clone()) {
                chat.live = true;
                chat.since = self.now;
                todo.push(Do::Follow { chat: chat.id.clone(), login: login.into(), at, run });
            }
        }
        todo
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), self.now + 6000));
    }

    // ---------------------------------------------------------------- messages

    pub fn hear(&mut self, msg: Msg) -> Vec<Do> {
        match msg {
            Msg::Connected { login, about } => match about {
                Ok(about) => {
                    self.places.insert(login.clone(), At::Ready(about));
                    let (now, later) = std::mem::take(&mut self.waiting).into_iter().partition(|d| login_of(d) == Some(&login));
                    self.waiting = later;
                    let mut todo: Vec<Do> = now;
                    todo.extend(self.follow_all(&login));
                    todo
                }
                Err(fault) => {
                    self.places.insert(login.clone(), At::Failed(fault.to_string()));
                    let (now, later): (Vec<Do>, Vec<Do>) = std::mem::take(&mut self.waiting).into_iter().partition(|d| login_of(d) == Some(&login));
                    self.waiting = later;
                    for id in now.iter().filter_map(chat_of).map(str::to_owned).collect::<BTreeSet<_>>() {
                        if let Some(chat) = self.chat_mut(&id) {
                            chat.log.apply(Event::Failed(fault.to_string()));
                            chat.live = false;
                        }
                    }
                    vec![]
                }
            },
            Msg::Event { chat, event } => self.event(&chat, event),
            Msg::Failed { chat, fault } => {
                if let Some(chat) = self.chat_mut(&chat) {
                    chat.live = false;
                    chat.log.apply(Event::Failed(fault.to_string()));
                }
                vec![]
            }
            Msg::NotAnswered { chat, fault } => {
                let Some(found) = self.chat_mut(&chat) else { return vec![] };
                found.log.not_chosen();
                found.log.note(format!("Your answer did not arrive: {fault}"), true);
                // Else a yes that this app gives by itself would be tried again and again.
                found.allowed.clear();
                let (Some(at), Some(run), login) = (found.at.clone(), found.run.clone(), found.login.clone()) else { return vec![] };
                self.at_place(Do::Follow { chat, login, at, run })
            }
            Msg::NotSteered { chat, fault } => {
                if let Some(chat) = self.chat_mut(&chat) {
                    chat.log.note(format!("Adam did not get your last words: {fault}"), true);
                }
                vec![]
            }
            Msg::Looked(found) => self.looked(found),
            Msg::Code(new) => {
                if let Over::Flow { flow: Flow::Browser { code, .. }, .. } = &mut self.over {
                    *code = Some(new);
                }
                vec![]
            }
            Msg::SignedIn(Ok(login)) => {
                let name = login.name.clone();
                self.logins.save(login);
                self.places.remove(&name);
                self.over = Over::None;
                self.notice(format!("You are signed in to {name}."));
                // The open chat stays with its own login; the next one starts at the new one.
                if self.chat().is_some_and(|c| c.login != name) {
                    self.open = None;
                }
                let mut todo = vec![Do::SaveLogins];
                todo.extend(self.connect(&name));
                todo
            }
            Msg::SignedIn(Err(fault)) => {
                if let Over::Flow { flow, wrong, .. } = &mut self.over {
                    if let Flow::Checking | Flow::Browser { .. } = flow {
                        *flow = Flow::Address { own: false };
                    }
                    *wrong = Some(fault.to_string());
                }
                vec![]
            }
            Msg::Files(files) => {
                self.files = files;
                vec![]
            }
            Msg::Notice(text) => {
                self.notice(text);
                vec![]
            }
        }
    }

    fn event(&mut self, id: &str, event: Event) -> Vec<Do> {
        let (now, mode) = (self.now, self.mode);
        let Some(chat) = self.chat_mut(id) else { return vec![] };
        if let Event::Started { run, chat: at } = &event {
            chat.run = Some(run.clone());
            chat.at = Some(at.clone());
        }
        let asked = if let Event::Asked(ask) = &event { Some(ask.clone()) } else { None };
        if event.is_last() {
            chat.live = false;
        }
        chat.asked = now;
        chat.updated = seconds();
        chat.log.apply(event);
        if let Some(ask) = asked {
            if !needs_yes(mode, &chat.allowed, &ask) {
                return self.answer(id, Answer::Yes);
            }
            if self.open.as_deref() == Some(id) {
                self.choice = 0;
                self.instead = false;
                self.scroll = 0;
            }
        }
        vec![]
    }

    fn answer(&mut self, id: &str, answer: Answer) -> Vec<Do> {
        let now = self.now;
        let Some(chat) = self.chat_mut(id) else { return vec![] };
        let (Waits::Yes(ask), Some(at), Some(run)) = (chat.log.waits.clone(), chat.at.clone(), chat.run.clone()) else { return vec![] };
        if let Answer::No(Some(why)) = &answer {
            let why = why.clone();
            chat.log.answered(false);
            chat.log.entries.push(Entry::You(clean(&why)));
        } else {
            chat.log.answered(answer == Answer::Yes);
        }
        chat.live = true;
        chat.since = now;
        let todo = Do::Answer { chat: id.into(), login: chat.login.clone(), at, run, call: ask.call, answer };
        self.at_place(todo)
    }

    fn looked(&mut self, found: Result<Found, Fault>) -> Vec<Do> {
        let Over::Flow { flow, field, wrong } = &mut self.over else { return vec![] };
        let Flow::Looking { own } = *flow else { return vec![] };
        let found = match found {
            Ok(found) => found,
            Err(fault) => {
                *flow = Flow::Address { own };
                *wrong = Some(fault.to_string());
                return vec![];
            }
        };
        if own && found.kind == LoginKind::Agent {
            *flow = Flow::Address { own };
            *wrong = Some("An Adam answers there, not a model.".into());
            return vec![];
        }
        let name = if own { "none".to_owned() } else { checked_url(&found.url).map_or_else(|_| "server".into(), |u| self.logins.name_for(&u)) };
        let login = auth::as_login(found, name);
        field.clear();
        *wrong = None;
        match login.account {
            Account::Token => {
                *flow = Flow::Key(login);
                vec![]
            }
            Account::Open => {
                *flow = Flow::Checking;
                vec![Do::SignIn { login, key: None }]
            }
            Account::Browser { .. } => self.browser(login),
        }
    }

    fn browser(&mut self, login: Login) -> Vec<Do> {
        self.over = Over::Flow { flow: Flow::Browser { login: login.clone(), code: None }, field: String::new(), wrong: None };
        vec![Do::SignIn { login, key: None }]
    }

    // ---------------------------------------------------------------- keys

    fn flow(&mut self, flow: Flow) {
        self.over = Over::Flow { flow, field: String::new(), wrong: None };
    }

    fn command(&mut self, command: &str) -> Vec<Do> {
        self.set_input("");
        self.over = Over::None;
        self.sel = 0;
        match command {
            "/new" => return self.show(None),
            "/chats" => self.over = Over::Chats,
            "/login" => {
                self.over = Over::Logins;
                let current = self.logins.current.clone();
                self.sel = self.logins.all.iter().position(|l| Some(&l.name) == current.as_ref()).unwrap_or(0);
            }
            "/model" => match (self.about().map(|a| a.models.len()), self.model()) {
                (Some(1..), model) => {
                    self.sel = self.about().and_then(|a| a.models.iter().position(|m| Some(&m.id) == model.as_ref())).unwrap_or(0);
                    self.over = Over::Models;
                }
                _ => self.notice("There is no other model here."),
            },
            "/helpers" => self.helpers = !self.helpers,
            "/all" => self.all = !self.all,
            "/mode" => self.next_mode(),
            "/theme" => {
                self.settings.light = !self.settings.light;
                return vec![Do::SaveSettings];
            }
            "/quit" => return vec![Do::Quit],
            _ => {}
        }
        vec![]
    }

    fn next_mode(&mut self) {
        if self.about().is_some_and(|a| !a.modes) {
            self.notice("This server decides by itself what it asks.");
            return;
        }
        self.mode = match self.mode {
            Mode::Build => Mode::Plan,
            Mode::Plan => Mode::Auto,
            Mode::Auto => Mode::Build,
        };
    }

    fn set_input(&mut self, text: &str) {
        self.input = text.into();
        self.cursor = self.input.len();
    }

    pub fn paste(&mut self, text: &str) {
        let text = clean(&text.replace("\r\n", "\n").replace('\r', "\n"));
        if let Over::Flow { field, .. } = &mut self.over {
            field.push_str(&line(&text));
            return;
        }
        if matches!(self.over, Over::Chats | Over::Models | Over::Logins) || self.asking() {
            return;
        }
        if let Some((id, set, mut card)) = self.card() {
            card.paste(&set, &text);
            self.cards.insert(id, card);
            return;
        }
        self.input.insert_str(self.cursor, &text);
        self.cursor += text.len();
        self.look_at_input();
    }

    /// Opens or closes the lists that follow the words.
    fn look_at_input(&mut self) {
        self.sel = 0;
        self.over = if self.input.starts_with('/') && !self.input.contains(char::is_whitespace) && !self.input[1..].contains('/') {
            Over::Commands
        } else if self.login().is_some_and(Login::is_here) && !self.found_files().is_empty() {
            Over::Files
        } else {
            Over::None
        };
    }

    /// The card with a yes and a no is on the screen.
    pub fn asking(&self) -> bool {
        !self.instead && self.chat().is_some_and(|c| matches!(c.log.waits, Waits::Yes(_)))
    }

    /// The questions on the screen, and the answers so far.
    pub fn card(&self) -> Option<(String, QuestionSet, Card)> {
        let chat = self.chat()?;
        let Waits::Asks(set) = &chat.log.waits else { return None };
        let card = self.cards.get(&chat.id).filter(|c| c.ask == set.ask_id).cloned().unwrap_or_else(|| Card::new(set));
        Some((chat.id.clone(), set.clone(), card))
    }

    fn questions_key(&mut self, key: K, ctrl: bool) -> Vec<Do> {
        let Some((id, set, mut card)) = self.card() else { return vec![] };
        if self.chat().is_some_and(|c| self.now < c.asked + LOOK_FIRST) {
            return vec![];
        }
        let Some(answers) = card.key(&set, key, ctrl) else {
            self.cards.insert(id, card);
            return vec![];
        };
        // Kept until Adam has the answer: it is there again when the answer does not arrive.
        self.cards.insert(id.clone(), card);
        let now = self.now;
        let Some(chat) = self.chat_mut(&id) else { return vec![] };
        let (Some(at), Some(run)) = (chat.at.clone(), chat.run.clone()) else { return vec![] };
        chat.log.chose(ask::told(&set, &answers));
        (chat.live, chat.since) = (true, now);
        let todo = Do::Choose { chat: id, login: chat.login.clone(), at, run, answers };
        self.scroll = 0;
        self.at_place(todo)
    }

    /// The answers on the card. Arguments that are not shown whole get no yes for the whole chat.
    pub fn answers(&self) -> Vec<(char, String)> {
        let Some(Waits::Yes(ask)) = self.chat().map(|c| &c.log.waits) else { return vec![] };
        let no = ('n', "No, I'll say what I want".to_owned());
        if ask.cut {
            return vec![('y', "Yes, without seeing all of it".into()), no];
        }
        let all = match scope(&ask.tool) {
            kind @ ("commands" | "file changes") => format!("Yes, to all {kind} in this chat"),
            tool => format!("Yes, always {tool} in this chat"),
        };
        vec![('y', "Yes".into()), ('a', all), no]
    }

    pub fn key(&mut self, key: KeyEvent) -> Vec<Do> {
        let ctrl = key.modifiers.contains(M::CONTROL);
        if ctrl && key.code == K::Char('c') {
            if self.over != Over::None {
                return self.escape();
            }
            if !self.input.is_empty() {
                self.set_input("");
                return vec![];
            }
            return vec![Do::Quit];
        }
        if let Over::Flow { .. } = self.over {
            return self.flow_key(key.code);
        }
        if ctrl && matches!(key.code, K::Char('u' | 'w' | 'j')) && self.over == Over::None && self.card().is_some() {
            return self.questions_key(key.code, true);
        }
        if ctrl && let K::Char(c) = key.code {
            let command = match c {
                'n' => "/new",
                'l' => "/chats",
                'o' => "/model",
                's' => "/login",
                'g' => "/helpers",
                'e' => "/all",
                't' => "/theme",
                'p' => {
                    if !self.asking() && self.card().is_none() {
                        self.set_input("/");
                        self.look_at_input();
                    }
                    return vec![];
                }
                'd' if self.over == Over::Logins || self.over == Over::Chats => return self.drop_row(),
                'r' if self.over == Over::Logins => return self.sign_in_again(),
                'd' if self.input.is_empty() && self.over == Over::None => "/quit",
                'w' => {
                    let end = self.input[..self.cursor].trim_end().rfind(char::is_whitespace).map_or(0, |i| i + 1);
                    self.input.replace_range(end..self.cursor, "");
                    self.cursor = end;
                    self.look_at_input();
                    return vec![];
                }
                'u' => {
                    self.set_input("");
                    self.over = Over::None;
                    return vec![];
                }
                'j' => {
                    self.write('\n');
                    return vec![];
                }
                _ => return vec![],
            };
            // The words the person is writing stay.
            let (input, cursor) = (self.input.clone(), self.cursor);
            let todo = self.command(command);
            (self.input, self.cursor) = (input, cursor);
            return todo;
        }
        match key.code {
            K::PageUp => {
                self.scroll += 10;
                return vec![];
            }
            K::PageDown => {
                self.scroll = self.scroll.saturating_sub(10);
                return vec![];
            }
            _ => {}
        }
        if self.over != Over::None
            && let Some(todo) = self.list_key(key.code)
        {
            return todo;
        }
        if self.asking() {
            return self.card_key(key.code);
        }
        if self.card().is_some() {
            return self.questions_key(key.code, false);
        }
        self.input_key(key)
    }

    fn escape(&mut self) -> Vec<Do> {
        let signing = matches!(self.over, Over::Flow { .. });
        if self.over == Over::Commands {
            self.set_input("");
        }
        self.over = Over::None;
        self.sel = 0;
        if signing { vec![Do::CancelSignIn] } else { vec![] }
    }

    /// A key on one of the lists. `None` lets it through to the words.
    fn list_key(&mut self, key: K) -> Option<Vec<Do>> {
        let many = match self.over {
            Over::Commands => self.commands().len(),
            Over::Files => self.found_files().len(),
            Over::Chats => self.shown_chats().len(),
            Over::Models => self.about().map_or(0, |a| a.models.len()),
            Over::Logins => self.rows().len(),
            Over::None | Over::Flow { .. } => return None,
        };
        let at = self.sel.min(many.saturating_sub(1));
        let words = matches!(self.over, Over::Commands | Over::Files);
        match key {
            K::Esc => return Some(self.escape()),
            K::Up => self.sel = (at + many.max(1) - 1) % many.max(1),
            K::Down => self.sel = (at + 1) % many.max(1),
            K::Enter | K::Tab if many > 0 => {
                return Some(match self.over {
                    Over::Commands => {
                        let command = self.commands()[at].0;
                        self.command(command)
                    }
                    Over::Files => {
                        let file = self.found_files()[at].clone();
                        if let Some((start, _)) = self.at_word() {
                            let word = format!("`{file}` ");
                            self.input.replace_range(start..self.cursor, &word);
                            self.cursor = start + word.len();
                        }
                        self.over = Over::None;
                        vec![]
                    }
                    Over::Chats => {
                        let id = self.shown_chats()[at].id.clone();
                        self.show(Some(id))
                    }
                    Over::Models => {
                        if let (Some(login), Some(model)) = (self.login().map(|l| l.name.clone()), self.about().map(|a| a.models[at].id.clone())) {
                            self.settings.models.insert(login, model);
                        }
                        self.over = Over::None;
                        vec![Do::SaveSettings]
                    }
                    _ => self.choose_login(at),
                });
            }
            _ if words => return None,
            _ => {}
        }
        Some(vec![])
    }

    fn choose_login(&mut self, at: usize) -> Vec<Do> {
        match self.rows().into_iter().nth(at) {
            Some(Row::Saved(login)) => {
                if self.logins.switch(&login.name).is_err() {
                    return vec![];
                }
                if let Some(At::Failed(_)) = self.places.get(&login.name) {
                    self.places.remove(&login.name);
                }
                let mut todo = vec![Do::SaveLogins];
                let stay = self.chat().is_some_and(|c| c.login == login.name);
                todo.extend(self.show(if stay { self.open.clone() } else { None }));
                todo
            }
            Some(Row::Another) => self.browser(Login::another()),
            Some(Row::Own) => {
                self.flow(Flow::Address { own: true });
                vec![]
            }
            Some(Row::Server) => {
                self.flow(Flow::Address { own: false });
                vec![]
            }
            None => vec![],
        }
    }

    fn sign_in_again(&mut self) -> Vec<Do> {
        match self.rows().into_iter().nth(self.sel) {
            Some(Row::Saved(login)) => match login.account {
                Account::Browser { .. } => self.browser(login),
                _ => {
                    self.flow(Flow::Key(login));
                    vec![]
                }
            },
            _ => vec![],
        }
    }

    fn drop_row(&mut self) -> Vec<Do> {
        if self.over == Over::Chats {
            let Some(chat) = self.shown_chats().get(self.sel).map(|c| (*c).clone()) else { return vec![] };
            if chat.log.waits == Waits::Adam {
                self.notice("Adam works in this chat. Stop it first.");
                return vec![];
            }
            self.chats.retain(|c| c.id != chat.id);
            self.changed.remove(&chat.id);
            if self.open.as_deref() == Some(&chat.id) {
                self.open = None;
            }
            self.sel = self.sel.saturating_sub(1);
            return vec![Do::Forget(chat.id)];
        }
        let Some(Row::Saved(login)) = self.rows().into_iter().nth(self.sel) else { return vec![] };
        self.logins.remove(&login.name);
        self.places.remove(&login.name);
        self.sel = 0;
        vec![Do::SignOut(login.name), Do::SaveLogins]
    }

    fn flow_key(&mut self, key: K) -> Vec<Do> {
        let Over::Flow { flow, field, wrong } = &mut self.over else { return vec![] };
        let typed = matches!(flow, Flow::Address { .. } | Flow::Key(_));
        match key {
            K::Esc => {
                self.over = Over::Logins;
                return vec![Do::CancelSignIn];
            }
            K::Char(c) if typed => field.push(c),
            K::Backspace if typed => {
                field.pop();
            }
            K::Enter => match flow.clone() {
                Flow::Address { own } => {
                    let text = if own && field.trim().is_empty() { auth::OWN.to_owned() } else { field.trim().to_owned() };
                    let text = if text.contains("://") { text } else { format!("https://{text}") };
                    match checked_url(&text) {
                        Ok(url) => {
                            *flow = Flow::Looking { own };
                            *wrong = None;
                            return vec![Do::Look(url.into())];
                        }
                        Err(fault) => *wrong = Some(fault.to_string()),
                    }
                }
                Flow::Key(mut login) => {
                    let key = Some(field.trim().to_owned()).filter(|k| !k.is_empty());
                    if key.is_none() {
                        login.account = Account::Open;
                    }
                    field.clear();
                    *flow = Flow::Checking;
                    *wrong = None;
                    return vec![Do::SignIn { login, key }];
                }
                _ => {}
            },
            _ => {}
        }
        vec![]
    }

    fn card_key(&mut self, key: K) -> Vec<Do> {
        let answers = self.answers();
        let Some(chat) = self.chat() else { return vec![] };
        let id = chat.id.clone();
        if self.now < chat.asked + LOOK_FIRST {
            return vec![];
        }
        let many = answers.len();
        let picked = match key {
            K::Left | K::BackTab => {
                self.choice = (self.choice + many - 1) % many;
                return vec![];
            }
            K::Right | K::Tab => {
                self.choice = (self.choice + 1) % many;
                return vec![];
            }
            K::Up => {
                self.scroll += 1;
                return vec![];
            }
            K::Down => {
                self.scroll = self.scroll.saturating_sub(1);
                return vec![];
            }
            K::Esc => 'n',
            K::Enter => answers[self.choice.min(many - 1)].0,
            K::Char(c) if answers.iter().any(|a| a.0 == c) => c,
            _ => return vec![],
        };
        match picked {
            'n' => {
                self.instead = true;
                vec![]
            }
            'a' => {
                if let Some(chat) = self.chat_mut(&id)
                    && let Waits::Yes(ask) = &chat.log.waits
                {
                    let kind = scope(&ask.tool).to_owned();
                    chat.allowed.insert(kind);
                }
                self.answer(&id, Answer::Yes)
            }
            _ => self.answer(&id, Answer::Yes),
        }
    }

    fn write(&mut self, c: char) {
        self.input.insert(self.cursor, c);
        self.cursor += c.len_utf8();
        self.look_at_input();
    }

    fn input_key(&mut self, key: KeyEvent) -> Vec<Do> {
        let before = |s: &Self| s.input[..s.cursor].chars().next_back().map_or(0, char::len_utf8);
        let after = |s: &Self| s.input[s.cursor..].chars().next().map_or(0, char::len_utf8);
        match key.code {
            K::Enter if key.modifiers.intersects(M::ALT | M::SHIFT) => self.write('\n'),
            K::Enter => return self.send(),
            K::Char(c) if !key.modifiers.contains(M::ALT) => self.write(c),
            K::Backspace => {
                let n = before(self);
                self.input.replace_range(self.cursor - n..self.cursor, "");
                self.cursor -= n;
                self.look_at_input();
            }
            K::Delete => {
                let n = after(self);
                self.input.replace_range(self.cursor..self.cursor + n, "");
            }
            K::Left => self.cursor -= before(self),
            K::Right => self.cursor += after(self),
            K::Home => self.cursor = self.input[..self.cursor].rfind('\n').map_or(0, |i| i + 1),
            K::End => self.cursor += self.input[self.cursor..].find('\n').unwrap_or(self.input.len() - self.cursor),
            // Most terminals turn the mouse wheel into these.
            K::Up => self.scroll += 1,
            K::Down => self.scroll = self.scroll.saturating_sub(1),
            K::Tab => self.next_mode(),
            K::Esc if self.instead => self.instead = false,
            K::Esc => return self.stop(),
            _ => {}
        }
        vec![]
    }

    fn stop(&mut self) -> Vec<Do> {
        let Some(chat) = self.chat().filter(|c| c.log.waits == Waits::Adam || c.log.waits == Waits::Words) else { return vec![] };
        match chat.run.clone() {
            Some(run) => {
                let todo = Do::Stop { chat: chat.id.clone(), login: chat.login.clone(), run };
                self.at_place(todo)
            }
            None => vec![],
        }
    }

    fn how(&self) -> How {
        How { mode: self.mode, model: self.model() }
    }

    pub fn send(&mut self) -> Vec<Do> {
        let text = self.input.trim().to_owned();
        if self.instead {
            self.instead = false;
            self.set_input("");
            let Some(id) = self.open.clone() else { return vec![] };
            return self.answer(&id, Answer::No((!text.is_empty()).then_some(text)));
        }
        if text.is_empty() {
            return vec![];
        }
        let Some(login) = self.login().cloned() else {
            self.over = Over::Logins;
            return vec![];
        };
        if let Some(At::Failed(_)) = self.places.get(&login.name) {
            self.places.remove(&login.name);
        }
        self.set_input("");
        self.over = Over::None;
        self.scroll = 0;
        let (now, how) = (self.now, self.how());
        let Some(id) = self.open.clone() else {
            let id = uuid::Uuid::new_v4().to_string();
            let mut log = Log::default();
            log.you(&text);
            let title = line(&text).chars().take(80).collect();
            self.chats.push(Chat {
                id: id.clone(),
                title,
                login: login.name.clone(),
                folder: self.folder.clone(),
                at: None,
                run: None,
                log,
                allowed: BTreeSet::new(),
                updated: seconds(),
                live: true,
                since: now,
                asked: 0,
            });
            self.open = Some(id.clone());
            self.changed.insert(id.clone());
            return self.at_place(Do::Say { chat: id, login: login.name, say: Say { text, after: None, how } });
        };
        let Some(chat) = self.chat_mut(&id) else { return vec![] };
        chat.updated = seconds();
        let place = (chat.at.clone(), chat.run.clone());
        let login = login.name;
        let todo = match (chat.log.waits.clone(), place) {
            (Waits::Adam, (Some(at), Some(run))) => {
                chat.log.entries.push(Entry::You(clean(&text)));
                Do::Steer { chat: id, login, at, run, text }
            }
            (Waits::Adam, _) => {
                self.set_input(&text);
                self.notice("One moment: Adam has not started yet.");
                return vec![];
            }
            (Waits::Words, (Some(at), Some(run))) => {
                chat.log.you(&text);
                (chat.live, chat.since) = (true, now);
                Do::Reply { chat: id, login, at, run, text }
            }
            (_, (at, run)) => {
                chat.log.you(&text);
                (chat.live, chat.since) = (true, now);
                Do::Say { chat: id, login, say: Say { text, after: at.zip(run), how } }
            }
        };
        self.at_place(todo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use adam_tui_core::{Approval, Model};

    fn press(app: &mut App, code: K) -> Vec<Do> {
        app.key(KeyEvent::new(code, M::NONE))
    }
    fn ctrl(app: &mut App, c: char) -> Vec<Do> {
        app.key(KeyEvent::new(K::Char(c), M::CONTROL))
    }
    fn write(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, K::Char(c));
        }
    }
    fn named(name: &str, kind: LoginKind) -> Login {
        Login { name: name.into(), kind, ..Login::another() }
    }
    fn about() -> About {
        About {
            agent: "Adam".into(),
            models: vec![Model { id: "a".into(), window: None }, Model { id: "b".into(), window: None }],
            model: Some("a".into()),
            modes: true,
        }
    }
    fn app() -> App {
        let mut logins = Logins::default();
        logins.save(named("work", LoginKind::Agent));
        logins.save(Login::another());
        let mut app = App::new("/x".into(), None, Settings::default(), logins, vec![]);
        app.start();
        app.hear(Msg::Connected { login: "another".into(), about: Ok(about()) });
        app
    }
    /// An app with a chat in which Adam asks for `tool`.
    fn asked(tool: &str, cut: bool) -> (App, String, Vec<Do>) {
        let mut app = app();
        write(&mut app, "hi");
        press(&mut app, K::Enter);
        let id = app.open.clone().unwrap();
        app.hear(Msg::Event { chat: id.clone(), event: Event::Started { run: "r".into(), chat: "c".into() } });
        let todo = ask(&mut app, &id, tool, cut);
        (app, id, todo)
    }
    fn ask(app: &mut App, id: &str, tool: &str, cut: bool) -> Vec<Do> {
        let approval = Approval { call: "1".into(), tool: tool.into(), question: String::new(), arguments: None, cut };
        app.hear(Msg::Event { chat: id.into(), event: Event::Asked(approval) })
    }
    fn is_yes(todo: &[Do]) -> bool {
        matches!(todo, [Do::Answer { answer: Answer::Yes, .. }])
    }

    #[test]
    fn a_question_set_is_answered_with_the_keys_and_comes_back_when_it_is_lost() {
        let (mut app, id, _) = asked("x", false);
        let set = crate::ask::tests::set();
        app.input = "half a thought".into();
        app.hear(Msg::Event { chat: id.clone(), event: Event::Asks(set.clone()) });
        assert!(press(&mut app, K::Char('1')).is_empty() && app.card().unwrap().2.at == 0, "a key that was already on its way");
        app.now += LOOK_FIRST;
        press(&mut app, K::Char('1'));
        app.paste("Notes");
        press(&mut app, K::Enter);
        let todo = press(&mut app, K::Enter);
        assert!(matches!(&todo[..], [Do::Choose { run, answers, .. }] if run == "r" && answers.answers.len() == 3));
        assert!(app.card().is_none() && matches!(app.chat().unwrap().log.entries.last(), Some(Entry::Asked(rows)) if rows[1].1 == "Notes"));
        assert_eq!(app.input, "half a thought");
        let todo = app.hear(Msg::NotAnswered { chat: id.clone(), fault: Fault::Failed("no line".into()) });
        assert!(matches!(&todo[..], [Do::Follow { .. }]));
        app.hear(Msg::Event { chat: id, event: Event::Asks(set) });
        assert!(app.card().unwrap().2.at == 2 && !app.chat().unwrap().log.entries.iter().any(|e| matches!(e, Entry::Asked(_))));
    }

    #[test]
    fn a_message_starts_a_chat_and_the_next_one_goes_on() {
        let mut app = app();
        write(&mut app, "hi");
        let todo = press(&mut app, K::Enter);
        assert!(matches!(&todo[..], [Do::Say { login, say, .. }] if login == "another" && say.after.is_none() && say.how.model.as_deref() == Some("a")));
        let id = app.open.clone().unwrap();
        app.hear(Msg::Event { chat: id.clone(), event: Event::Started { run: "r".into(), chat: "c".into() } });
        write(&mut app, "also");
        assert!(matches!(&press(&mut app, K::Enter)[..], [Do::Steer { run, .. }] if run == "r"));
        app.hear(Msg::Event { chat: id, event: Event::Done("ok".into()) });
        write(&mut app, "more");
        assert!(matches!(&press(&mut app, K::Enter)[..], [Do::Say { say, .. }] if say.after == Some(("c".into(), "r".into()))));
    }

    #[test]
    fn a_key_pressed_while_the_question_appears_is_no_yes() {
        let (mut app, _, todo) = asked("run_command", false);
        assert!(todo.is_empty());
        assert!(press(&mut app, K::Char('y')).is_empty());
        assert!(press(&mut app, K::Enter).is_empty());
        app.now += LOOK_FIRST;
        assert!(is_yes(&press(&mut app, K::Char('y'))));
    }

    #[test]
    fn a_yes_for_the_chat_covers_one_kind_of_work() {
        let (mut app, id, _) = asked("run_command", false);
        app.now += LOOK_FIRST;
        assert!(is_yes(&press(&mut app, K::Char('a'))));
        assert!(is_yes(&ask(&mut app, &id, "run_command", false)));
        assert!(ask(&mut app, &id, "write_file", false).is_empty());
    }

    #[test]
    fn what_is_not_shown_whole_gets_no_yes_for_the_chat() {
        let (mut app, _, _) = asked("run_command", true);
        app.now += LOOK_FIRST;
        assert!(!app.answers().iter().any(|a| a.0 == 'a'));
        assert!(press(&mut app, K::Char('a')).is_empty());
    }

    #[test]
    fn a_no_can_say_what_to_do_instead() {
        let (mut app, _, _) = asked("write_file", false);
        app.now += LOOK_FIRST;
        press(&mut app, K::Char('n'));
        write(&mut app, "use b");
        assert!(matches!(&press(&mut app, K::Enter)[..], [Do::Answer { answer: Answer::No(Some(why)), .. }] if why == "use b"));
    }

    #[test]
    fn a_chat_keeps_its_login_when_another_one_becomes_current() {
        let mut app = app();
        write(&mut app, "hi");
        press(&mut app, K::Enter);
        let id = app.open.clone().unwrap();
        ctrl(&mut app, 's');
        press(&mut app, K::Up);
        let todo = press(&mut app, K::Enter);
        assert!(matches!(&todo[..], [Do::SaveLogins, Do::Connect(l)] if l.name == "work"), "{todo:?}");
        assert_eq!((app.open.as_ref(), app.login().map(|l| l.name.as_str())), (None, Some("work")));
        app.show(Some(id));
        assert_eq!(app.login().map(|l| l.name.as_str()), Some("another"));
    }

    #[test]
    fn a_message_waits_for_its_place_and_says_why_it_failed() {
        let mut app = app();
        app.logins.switch("work").unwrap();
        write(&mut app, "hi");
        assert!(matches!(&press(&mut app, K::Enter)[..], [Do::Connect(_)]));
        app.hear(Msg::Connected { login: "work".into(), about: Err(Fault::Failed("no answer".into())) });
        let chat = app.chat().unwrap();
        assert_eq!(chat.log.waits, Waits::You);
        assert!(matches!(chat.log.entries.last(), Some(Entry::Note { text, bad: true }) if text == "no answer"));
        write(&mut app, "again");
        assert!(matches!(&press(&mut app, K::Enter)[..], [Do::Connect(_)]));
        let todo = app.hear(Msg::Connected { login: "work".into(), about: Ok(about()) });
        assert!(matches!(&todo[..], [Do::Say { .. }]), "{todo:?}");
    }

    #[test]
    fn an_unfinished_chat_is_followed_when_its_place_is_back() {
        let (app, _, _) = asked("write_file", false);
        let saved = serde_json::to_string(&app.chats[0]).unwrap();
        let chat: Chat = serde_json::from_str(&saved).unwrap();
        let mut again = App::new("/x".into(), None, Settings::default(), app.logins.clone(), vec![chat]);
        again.start();
        let todo = again.hear(Msg::Connected { login: "another".into(), about: Ok(about()) });
        assert!(matches!(&todo[..], [Do::Follow { run, .. }] if run == "r"));
        let mut elsewhere = App::new("/y".into(), None, Settings::default(), app.logins.clone(), again.chats.clone());
        elsewhere.chats[0].live = false;
        elsewhere.start();
        assert!(elsewhere.hear(Msg::Connected { login: "another".into(), about: Ok(about()) }).is_empty(), "another folder's work is not touched");
    }

    #[test]
    fn a_first_start_offers_another_first() {
        let mut app = App::new("/x".into(), None, Settings::default(), Logins::default(), vec![]);
        assert!(app.start().is_empty());
        assert_eq!(app.over, Over::Logins);
        assert_eq!(app.rows(), [Row::Another, Row::Own, Row::Server]);
        let todo = press(&mut app, K::Enter);
        assert!(matches!(&todo[..], [Do::SignIn { login, key: None }] if *login == Login::another()));
        press(&mut app, K::Esc);
        press(&mut app, K::Down);
        press(&mut app, K::Enter);
        assert!(matches!(&press(&mut app, K::Enter)[..], [Do::Look(url)] if url == auth::OWN));
    }

    #[test]
    fn a_file_is_named_with_an_at() {
        let mut app = app();
        app.files = vec!["src/cart.rs".into(), "docs/cartoon.md".into(), "é.txt".into()];
        write(&mut app, "see @cart.");
        assert_eq!(app.over, Over::Files);
        press(&mut app, K::Enter);
        assert_eq!(app.input, "see `src/cart.rs` ");
        write(&mut app, "é\u{3000}x");
        press(&mut app, K::Left);
        press(&mut app, K::Backspace);
        press(&mut app, K::Backspace);
        assert_eq!(app.input, "see `src/cart.rs` x");
    }
}
