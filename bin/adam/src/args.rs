//! What the command line and the environment say.
use clap::error::ErrorKind;
use clap::parser::ValueSource;
use clap::{ArgMatches, Args, CommandFactory as _, FromArgMatches as _, Parser, Subcommand};
use std::ffi::OsString;

/// Adam in the terminal: on this computer, or on your servers.
#[derive(Debug, Parser)]
#[command(name = "adam", version, disable_help_subcommand = true, args_conflicts_with_subcommands = true)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
    /// Use this login for now
    #[arg(long, value_name = "NAME", env = "ADAM_LOGIN")]
    pub login: Option<String>,
    /// The token for the login. It is never saved. The variable is safer: other programs can read a command line
    #[arg(long, env = "ADAM_TOKEN", hide_env_values = true)]
    pub token: Option<String>,
    /// Go on with the last chat of this folder
    #[arg(short = 'c', long = "continue")]
    pub last: bool,
    /// The folder for settings, keys and chats
    #[arg(long, value_name = "FOLDER", env = "ADAM_HOME", global = true)]
    pub home: Option<OsString>,
    /// The first message
    #[arg(trailing_var_arg = true)]
    pub message: Vec<String>,
    #[command(flatten)]
    pub own: Own,
}

/// A model of the person's own, with no login.
#[derive(Debug, Default, Args)]
#[command(next_help_heading = "A model of your own, with no login")]
pub struct Own {
    /// The address of its server
    #[arg(long, value_name = "ADDRESS", env = "MODEL_BASE_URL")]
    pub model_base_url: Option<String>,
    /// Its name. Only with an address
    #[arg(long, value_name = "NAME", env = "MODEL")]
    pub model: Option<String>,
    /// Its key. The variable is safer here too
    #[arg(long, value_name = "KEY", env = "MODEL_API_KEY", hide_env_values = true)]
    pub model_api_key: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Your logins
    #[command(subcommand)]
    Auth(Auth),
}

#[derive(Debug, Subcommand)]
pub enum Auth {
    /// Sign in to Another, or to a server of your own
    Login(SignIn),
    /// Show your logins
    #[command(alias = "ls")]
    List,
    /// Make a login the current one
    #[command(alias = "use")]
    Switch { name: String },
    /// Forget a login on this computer
    Logout {
        /// The current login, when you name none
        name: Option<String>,
    },
}

#[derive(Debug, Default, Args)]
pub struct SignIn {
    /// A login you have, the address of an Adam or a model server, or none: your own model, no account [default: Another]
    #[arg(value_name = "NAME|ADDRESS|none")]
    pub to: Option<String>,
    /// What you call the login
    #[arg(long)]
    pub name: Option<String>,
    /// The model that answers
    #[arg(long)]
    pub model: Option<String>,
    /// Read the token or key from standard input
    #[arg(long)]
    pub token_stdin: bool,
    /// The server to sign in at, when the server does not name it
    #[arg(long, value_name = "ADDRESS")]
    pub issuer: Option<String>,
    /// The name this app has there
    #[arg(long, value_name = "ID")]
    pub client_id: Option<String>,
}

impl Cli {
    /// Reads the command line and the environment, or ends the program with what is wrong.
    pub fn read() -> Self {
        Self::checked(Self::command().get_matches()).unwrap_or_else(|e| e.exit())
    }

    fn checked(matches: ArgMatches) -> Result<Self, clap::Error> {
        let cli = Self::from_arg_matches(&matches)?.without_blanks();
        // The variable may be there for other programs. The option is meant for this one.
        if cli.own.model_base_url.is_none() && matches.value_source("model") == Some(ValueSource::CommandLine) {
            return Err(Self::command().error(ErrorKind::MissingRequiredArgument, "--model needs --model-base-url"));
        }
        Ok(cli)
    }

    /// A variable that is there but empty says nothing.
    fn without_blanks(mut self) -> Self {
        for value in [&mut self.login, &mut self.token, &mut self.own.model_base_url, &mut self.own.model, &mut self.own.model_api_key] {
            value.take_if(|v| v.trim().is_empty());
        }
        self.home.take_if(|h| h.is_empty());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(line.split(' '))
    }

    #[test]
    fn the_definition_holds() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_message_needs_no_quotes() {
        for (line, message) in [
            ("adam help me with the tests", "help me with the tests"),
            ("adam -c fix the --login option", "fix the --login option"),
            ("adam explain auth list -c", "explain auth list -c"),
        ] {
            let cli = read(line).unwrap();
            assert_eq!(cli.message.join(" "), message);
            assert!(cli.command.is_none() && cli.last == line.starts_with("adam -c"));
        }
        assert!(read("adam --lgin x").is_err(), "a wrong option is no message");
    }

    #[test]
    fn the_logins_have_their_commands() {
        let cli = read("adam auth login https://a.example --name work --token-stdin --home /x").unwrap();
        assert_eq!(cli.home, Some("/x".into()));
        let Some(Command::Auth(Auth::Login(sign))) = cli.command else { panic!() };
        assert!(sign.to.as_deref() == Some("https://a.example") && sign.name.as_deref() == Some("work") && sign.token_stdin);
        assert!(matches!(read("adam auth use work").unwrap().command, Some(Command::Auth(Auth::Switch { name })) if name == "work"));
        assert!(read("adam auth switch").is_err() && read("adam auth login a b").is_err());
    }

    #[test]
    fn an_empty_value_is_none() {
        let cli = Cli::try_parse_from(["adam", "--login", " ", "--home", "", "--token", "t"]).unwrap().without_blanks();
        assert_eq!((cli.login, cli.home, cli.token.as_deref()), (None, None, Some("t")));
    }

    #[test]
    fn a_model_needs_its_address() {
        let read = |line: &str| Cli::checked(Cli::command().get_matches_from(line.split(' ')));
        assert!(read("adam --model m").is_err());
        assert!(read("adam --model m --model-base-url http://localhost/v1").is_ok());
    }
}
