//! Adam on a server ([`Server`], over A2A), and signing in to one ([`Door`]).
mod agent;
mod door;
mod http;
mod wire;

pub use agent::Server;
pub use door::{Code, Door, Found, SessionKeys, models};
