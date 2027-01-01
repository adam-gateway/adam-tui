//! Adam in the terminal: on this computer, or on your servers.
mod app;
mod ask;
mod auth;
mod disk;
mod pip;
mod run;
mod theme;
mod ui;

use adam_tui_core::{Fault, Login, Logins, Target};
use std::process::ExitCode;

const USAGE: &str = "\
Adam in the terminal: on this computer, or on your servers.

Usage: adam [options] [message]
       adam auth <command>     Your logins: login, list, switch, logout

Options:
  --login <name>   Use this login for now
  -c, --continue   Go on with the last chat of this folder
  -h, --help       Show this
  -V, --version    Show the version

Variables:
  ADAM_LOGIN       The login to use
  ADAM_TOKEN       The token for it. It is never saved
  ADAM_HOME        The folder for settings, keys and chats
  MODEL_BASE_URL, MODEL, MODEL_API_KEY
                   A model of your own, with no login
";

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    match start(&args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(fault) => {
            eprintln!("  × {fault}");
            ExitCode::FAILURE
        }
    }
}

async fn start(args: &[String]) -> Result<(), Fault> {
    if args.first().is_some_and(|a| a == "auth") {
        return auth::run(&args[1..]).await;
    }
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    let (mut login, mut last, mut words) = (env("ADAM_LOGIN"), false, vec![]);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "-h" | "--help" if words.is_empty() => {
                print!("{USAGE}");
                return Ok(());
            }
            "-V" | "--version" if words.is_empty() => {
                println!("adam {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "-c" | "--continue" if words.is_empty() => last = true,
            "--login" if words.is_empty() => login = Some(rest.next().cloned().ok_or_else(|| Fault::Failed("--login needs a name.".into()))?),
            other if words.is_empty() && other.starts_with('-') => return Err(Fault::Failed(format!("There is no option {other}. See adam --help."))),
            word => words.push(word.to_owned()),
        }
    }
    if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        return Err(Fault::Failed("This needs a terminal.".into()));
    }
    let disk = disk::Disk::open()?;
    let vault = disk.vault();
    let mut logins = disk.logins()?;
    // For one start: what the environment or `--login` names is not written.
    let mut keep = true;
    match login {
        Some(name) => {
            match logins.target(Some(&name))? {
                Target::Saved(found) => logins.current = Some(found.name),
                // Needs no sign-in first when ADAM_TOKEN is set.
                Target::Another => logins.save(Login::another()),
                _ => return Err(Fault::Failed(format!("There is no login with the name {name}. See adam auth list."))),
            }
            keep = false;
        }
        None => {
            if let Some(own) = run::from_env(&vault)? {
                logins = Logins::default();
                logins.save(own);
                keep = false;
            }
        }
    }
    if let (Some(token), Some(name)) = (env("ADAM_TOKEN"), &logins.current) {
        vault.give(name, token);
    }
    let folder = std::env::current_dir().and_then(|f| f.canonicalize()).map_err(Fault::new)?;
    let branch = run::branch(&folder);
    let mut app = app::App::new(folder.clone(), branch, disk.settings(), logins, disk.chats());
    if last {
        app.open = app.shown_chats().first().map(|c| c.id.clone());
        if let Some(name) = app.chat().map(|c| c.login.clone()) {
            app.logins.switch(&name)?;
            keep = false;
        }
    }
    let first = (!words.is_empty()).then(|| words.join(" "));
    run::Outside::new(disk, vault, folder, keep).screen(app, first).await
}
