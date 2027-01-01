//! `adam auth …`: the logins, from the command line.
use crate::disk::Disk;
use adam_tui_core::{Account, Fault, Login, LoginKind, Logins, Target, Tokens, Vault as _, Wire, checked_url, line};
use adam_tui_server::{Door, Found};
use crossterm::event::{self, Event, KeyCode, KeyModifiers};
use std::io::{IsTerminal as _, Write as _};

pub const USAGE: &str = "\
Usage: adam auth <command>

  login                 Sign in to Another
  login <name>          Sign in again to a login you have
  login <address>       Add a server: an Adam, or a model server
  login none            Use no account: your own model, on this computer
  list                  Show your logins
  switch <name>         Make a login the current one
  logout [name]         Forget a login on this computer

Options of login:
  --name <name>         What you call the login
  --model <model>       The model that answers
  --token-stdin         Read the token or key from standard input
  --issuer <address>    The server to sign in at, when the server does not name it
  --client-id <id>      The name this app has there
";

#[derive(Default)]
struct Options {
    words: Vec<String>,
    name: Option<String>,
    model: Option<String>,
    issuer: Option<String>,
    client: Option<String>,
    stdin: bool,
}

fn parse(args: &[String]) -> Result<Options, Fault> {
    let mut out = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().cloned().ok_or_else(|| Fault::Failed(format!("{arg} needs a value.")));
        match arg.as_str() {
            "--name" => out.name = Some(value()?),
            "--model" => out.model = Some(value()?),
            "--issuer" => out.issuer = Some(value()?),
            "--client-id" => out.client = Some(value()?),
            "--token-stdin" => out.stdin = true,
            other if other.starts_with('-') => return Err(Fault::Failed(format!("There is no option {other}."))),
            word => out.words.push(word.into()),
        }
    }
    Ok(out)
}

pub async fn run(args: &[String]) -> Result<(), Fault> {
    let Some((command, rest)) = args.split_first() else {
        print!("{USAGE}");
        return Ok(());
    };
    let options = parse(rest)?;
    let disk = Disk::open()?;
    let mut logins = disk.logins()?;
    let word = options.words.first().map(String::as_str);
    if options.words.len() > 1 {
        return Err(Fault::Failed("That is one word too many. See adam auth --help.".into()));
    }
    match command.as_str() {
        "login" => login(&disk, &mut logins, word, &options).await,
        "list" | "ls" => list(&disk, &logins),
        "switch" | "use" => {
            let name = word.ok_or_else(|| Fault::Failed("Say which: adam auth switch <name>".into()))?;
            logins.switch(name)?;
            disk.save_logins(&logins)?;
            println!("● {name} is now your current login.");
            Ok(())
        }
        "logout" => {
            let name = word.map(str::to_owned).or_else(|| logins.current.clone()).ok_or_else(|| Fault::Failed("You are not signed in.".into()))?;
            logins.remove(&name).ok_or_else(|| Fault::Failed(format!("There is no login with the name {name}.")))?;
            disk.vault().put(&name, None)?;
            disk.save_logins(&logins)?;
            println!("○ {name} is forgotten on this computer.");
            match &logins.current {
                Some(next) => println!("● {next} is now your current login."),
                None => println!("  You have no login left. Sign in again with adam auth login."),
            }
            Ok(())
        }
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            Ok(())
        }
        other => Err(Fault::Failed(format!("There is no command {other}. See adam auth --help."))),
    }
}

/// What a login opens, in a word or two.
pub fn opens(login: &Login) -> &'static str {
    match login.kind {
        LoginKind::Agent => "its own Adam",
        LoginKind::Models { .. } if login.name == "none" => "your own model",
        LoginKind::Models { .. } => "models for the Adam here",
    }
}

fn list(disk: &Disk, logins: &Logins) -> Result<(), Fault> {
    if logins.all.is_empty() {
        println!("You have no login yet. Sign in to Another with: adam auth login");
        return Ok(());
    }
    let vault = disk.vault();
    for login in &logins.all {
        let open = login.account == Account::Open || vault.get(&login.name)?.is_some();
        let current = if logins.current.as_deref() == Some(&login.name) { "current" } else { "" };
        let note = if open { current } else { "signed out" };
        println!("{} {:<14} {:<32} {:<26} {note}", if open { "●" } else { "○" }, login.name, login.host(), opens(login));
    }
    Ok(())
}

async fn login(disk: &Disk, logins: &mut Logins, word: Option<&str>, options: &Options) -> Result<(), Fault> {
    if let Some(name) = &options.name {
        Logins::check_name(name)?;
    }
    let target = logins.target(word)?;
    let mut login = match target {
        Target::Another => Login::another(),
        Target::Saved(login) => login,
        Target::None => own_model(options).await?,
        Target::New(url) => {
            println!("  Looking at {}…", url.host_str().unwrap_or("the server"));
            let found = Door::look(&url, options.issuer.as_deref(), options.client.as_deref()).await?;
            let name = logins.name_for(&url);
            as_login(found, name)
        }
    };
    if let Some(name) = &options.name {
        login.name.clone_from(name);
    }
    if let (Some(pick), LoginKind::Models { model, .. }) = (&options.model, &mut login.kind) {
        *model = Some(pick.clone());
    }
    let tokens = match (&login.account, options.stdin) {
        (_, true) => Some(key(read_stdin()?)),
        (Account::Open, _) => None,
        (Account::Token, _) => {
            let typed = ask(&format!("  Token or key for {} (hidden): ", login.host()), true)?;
            (!typed.is_empty()).then(|| key(typed))
        }
        (Account::Browser { issuer, client }, _) => {
            let code = Door::code(issuer, client).await?;
            println!("\n  Open {}\n  and check that it shows this code:\n\n      {}\n", code.link, code.code);
            print!("  ◐ Waiting for your yes in the browser");
            let _ = std::io::stdout().flush();
            let tokens = Door::wait(issuer, client, &code).await;
            println!("\r\x1b[2K");
            Some(tokens?)
        }
    };
    if options.stdin {
        login.account = Account::Token;
    }
    if tokens.is_none() {
        login.account = Account::Open;
    }
    Door::check(&found_of(&login), tokens.as_ref().map(|t| t.access.as_str())).await?;
    disk.vault().put(&login.name, tokens.as_ref())?;
    println!("  ● {} is now your current login: {}, {}.", login.name, login.host(), opens(&login));
    logins.save(login);
    disk.save_logins(logins)
}

pub fn key(access: String) -> Tokens {
    Tokens { access, refresh: None, expires: None }
}

pub fn as_login(found: Found, name: String) -> Login {
    Login { name, url: found.url, kind: found.kind, account: found.account }
}

fn found_of(login: &Login) -> Found {
    Found { kind: login.kind.clone(), url: login.url.clone(), account: login.account.clone(), title: None }
}

/// The login `none`: a model address of the person's own.
pub fn own(url: &str, model: Option<String>, key: bool) -> Result<Login, Fault> {
    let url = checked_url(url)?;
    let account = if key { Account::Token } else { Account::Open };
    Ok(Login { name: "none".into(), url: url.as_str().trim_end_matches('/').into(), kind: LoginKind::Models { wire: Wire::Chat, model }, account })
}

async fn own_model(options: &Options) -> Result<Login, Fault> {
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    let address = match env("MODEL_BASE_URL") {
        Some(url) => url,
        None => {
            println!("  Adam runs on this computer, with a model you name. No account, and nothing is sent to us.");
            let typed = ask(&format!("  Address of the model server [{OWN}]: "), false)?;
            if typed.is_empty() { OWN.into() } else { typed }
        }
    };
    let found = Door::look(&checked_url(&address)?, options.issuer.as_deref(), options.client.as_deref()).await?;
    let LoginKind::Models { .. } = found.kind else {
        return Err(Fault::Failed("An Adam answers there, not a model. Use adam auth login <address> for it.".into()));
    };
    let mut login = own(&found.url, env("MODEL"), found.account != Account::Open)?;
    if let Account::Browser { .. } = found.account {
        login.account = found.account;
    }
    Ok(login)
}

/// Where a model of one's own usually answers: Ollama's address.
pub const OWN: &str = "http://localhost:11434/v1";

fn read_stdin() -> Result<String, Fault> {
    let mut text = String::new();
    std::io::stdin().read_line(&mut text).map_err(Fault::new)?;
    let text = text.trim().to_owned();
    if text.is_empty() { Err(Fault::Failed("Standard input holds no token.".into())) } else { Ok(text) }
}

/// Asks for one line. A hidden one is not shown while it is typed.
fn ask(question: &str, hidden: bool) -> Result<String, Fault> {
    if !std::io::stdin().is_terminal() {
        return Err(Fault::Failed("There is nobody to ask here. Use --token-stdin.".into()));
    }
    print!("{question}");
    std::io::stdout().flush().map_err(Fault::new)?;
    if !hidden {
        let mut text = String::new();
        std::io::stdin().read_line(&mut text).map_err(Fault::new)?;
        return Ok(line(&text));
    }
    crossterm::terminal::enable_raw_mode().map_err(Fault::new)?;
    let typed = read_hidden();
    let _ = crossterm::terminal::disable_raw_mode();
    println!();
    typed
}

fn read_hidden() -> Result<String, Fault> {
    let mut text = String::new();
    loop {
        let Event::Key(key) = event::read().map_err(Fault::new)? else { continue };
        if key.kind == event::KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Enter => return Ok(text.trim().to_owned()),
            KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => return Err(Fault::Failed("Nothing was changed.".into())),
            KeyCode::Char(c) => text.push(c),
            KeyCode::Backspace => {
                text.pop();
            }
            _ => {}
        }
    }
}
