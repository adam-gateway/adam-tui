//! Adam in the terminal: on this computer, or on your servers.
mod app;
mod args;
mod ask;
mod auth;
mod disk;
mod pip;
mod run;
mod theme;
mod ui;

use crate::args::{Cli, Command};
use adam_tui_core::{Fault, Login, Logins, Target};
use std::path::PathBuf;
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    match start(Cli::read()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(fault) => {
            eprintln!("  × {fault}");
            ExitCode::FAILURE
        }
    }
}

async fn start(cli: Cli) -> Result<(), Fault> {
    let Cli { command, login, token, last, home, own, message } = cli;
    if let Some(Command::Auth(what)) = command {
        return auth::run(what, home, own).await;
    }
    if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        return Err(Fault::Failed("This needs a terminal.".into()));
    }
    let disk = disk::Disk::open(home)?;
    let vault = disk.vault();
    let mut logins = disk.logins()?;
    // For one start: what the command line or the environment names is not written.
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
            if let Some(own) = run::own_login(own, &vault)? {
                logins = Logins::default();
                logins.save(own);
                keep = false;
            }
        }
    }
    if let (Some(token), Some(name)) = (token, &logins.current) {
        vault.give(name, token);
    }
    let folder = plain(std::env::current_dir().and_then(|f| f.canonicalize()).map_err(Fault::new)?);
    let branch = run::branch(&folder);
    let mut app = app::App::new(folder.clone(), branch, disk.settings(), logins, disk.chats());
    if last {
        app.open = app.shown_chats().first().map(|c| c.id.clone());
        if let Some(name) = app.chat().map(|c| c.login.clone()) {
            app.logins.switch(&name)?;
            keep = false;
        }
    }
    let first = (!message.is_empty()).then(|| message.join(" "));
    run::Outside::new(disk, vault, folder, keep).screen(app, first).await
}

/// Windows writes a full path as `\\?\C:\x`. Many programs there only take `C:\x`.
fn plain(path: PathBuf) -> PathBuf {
    let short = path.to_str().and_then(|p| p.strip_prefix(r"\\?\")).filter(|p| p.as_bytes().get(1) == Some(&b':'));
    short.map(PathBuf::from).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_of_windows_is_shown_as_people_write_it() {
        for (given, shown) in [(r"\\?\C:\me\x", r"C:\me\x"), (r"\\?\UNC\box\x", r"\\?\UNC\box\x"), ("/home/me", "/home/me")] {
            assert_eq!(plain(given.into()), PathBuf::from(shown));
        }
    }
}
