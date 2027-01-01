//! What the terminal app knows, with no input or output: what a place where Adam works can do ([`Place`]), what happened
//! in a chat ([`Log`]), when it asks ([`needs_yes`]), and the logins ([`Logins`]).
mod log;
mod login;
mod place;
mod text;

pub use log::{Diff, Entry, Log, Waits, diff, needs_yes, scope, shown_by_diff};
pub use login::{ANOTHER, Account, Login, LoginKind, Logins, Target, Tokens, Vault, Wire, checked_url};
pub use place::{About, Answer, Approval, Event, Events, Fault, How, Keys, Mode, Model, Place, Say, Step, StepState};
pub use text::{clean, line};
