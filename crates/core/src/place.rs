//! A place where Adam works: this computer, or a server.
use adam_questions::{Answers, QuestionSet, Spec};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// How freely Adam works.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// Asks before it changes a file or runs a command.
    #[default]
    Build,
    /// Changes nothing.
    Plan,
    /// Changes files by itself, and still asks before a command.
    Auto,
}

/// What a message asks for besides its words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct How {
    pub mode: Mode,
    /// A model of [`About::models`]; `None` is the place's own.
    pub model: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Say {
    pub text: String,
    /// The chat it goes on with, and its last run. `None` starts a chat.
    pub after: Option<(String, String)>,
    pub how: How,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    /// How many tokens it can hold, when known.
    pub window: Option<u64>,
}

/// What a place says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    pub agent: String,
    pub models: Vec<Model>,
    pub model: Option<String>,
    /// It takes a [`Mode`].
    pub modes: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepState {
    Running,
    Waiting,
    Done,
    Failed,
    Stopped,
}

/// One step of the work. A later report with the same id replaces what it says.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    pub parent: Option<String>,
    /// An agent that works for this one.
    pub helper: bool,
    pub label: String,
    pub state: StepState,
    /// `read`, `edit`, `search`, `execute`…
    pub icon: Option<String>,
    pub detail: Option<String>,
    pub input: Option<Map<String, Value>>,
    pub output: Option<String>,
}

/// A call that waits for the person's yes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Approval {
    pub call: String,
    pub tool: String,
    pub question: String,
    pub arguments: Option<Map<String, Value>>,
    /// Something of the arguments is not shown, so nobody can say yes without a look.
    pub cut: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    /// With what the person would rather have.
    No(Option<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The place took the message: the run, and the chat it belongs to.
    Started {
        run: String,
        chat: String,
    },
    Step(Step),
    /// A piece of what Adam writes. `offset` counts bytes from the start of `stream`.
    Text {
        stream: String,
        offset: usize,
        text: String,
    },
    /// A piece of what it thinks.
    Thought {
        stream: String,
        offset: usize,
        text: String,
    },
    /// The whole of what it wrote in `stream`.
    Said {
        stream: Option<String>,
        text: String,
    },
    /// One model call: its id, and its tokens.
    Usage {
        call: String,
        input: u64,
        output: u64,
        window: Option<u64>,
    },
    /// The line broke. Adam goes on; the place looks for it.
    Lost,
    Back,
    /// It waits for a yes. The last event.
    Asked(Approval),
    /// It asks something in words. The last event.
    Question(String),
    /// It asks with choices. The last event.
    Asks(QuestionSet),
    /// The last event.
    Done(String),
    /// The last event.
    Failed(String),
    /// The last event.
    Stopped,
}

impl Event {
    /// A question set as the person can answer it here: with the card, or in words when it wants a file.
    pub fn asks(set: QuestionSet) -> Self {
        if !set.questions.is_empty() && !set.questions.iter().any(|q| matches!(q.spec, Spec::File { .. })) {
            return Self::Asks(set);
        }
        let mut text = set.intro.unwrap_or_default();
        for (i, q) in set.questions.iter().enumerate() {
            text += &format!("\n{}. {}", i + 1, q.prompt);
            for o in q.options() {
                text += &format!("\n   - {}", o.label);
            }
        }
        Self::Question(text.trim().into())
    }

    pub fn is_last(&self) -> bool {
        matches!(self, Self::Asked(_) | Self::Question(_) | Self::Asks(_) | Self::Done(_) | Self::Failed(_) | Self::Stopped)
    }
}

/// What happens from here on, up to the first event that [is the last](Event::is_last).
pub type Events = futures_core::stream::BoxStream<'static, Event>;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Fault {
    #[error("{0}")]
    Failed(String),
    /// The person has to sign in again.
    #[error("{0}")]
    SignIn(String),
}

impl Fault {
    pub fn new(e: impl std::fmt::Display) -> Self {
        Self::Failed(crate::line(&e.to_string()))
    }
}

/// A place where Adam works.
#[async_trait]
pub trait Place: Send + Sync {
    fn about(&self) -> &About;
    async fn say(&self, say: Say) -> Result<Events, Fault>;
    /// Looks at a run again, after this program was closed.
    async fn follow(&self, chat: &str, run: &str) -> Result<Events, Fault>;
    /// Says something to a run while it works. Its events go on where they were.
    async fn steer(&self, chat: &str, run: &str, text: &str) -> Result<(), Fault>;
    /// Answers an approval. The run goes on.
    async fn answer(&self, chat: &str, run: &str, call: &str, answer: Answer) -> Result<Events, Fault>;
    /// Answers a question in words. The run goes on.
    async fn reply(&self, chat: &str, run: &str, text: &str) -> Result<Events, Fault>;
    /// Answers a question set. The run goes on.
    async fn choose(&self, chat: &str, run: &str, answers: Answers) -> Result<Events, Fault>;
    async fn stop(&self, run: &str) -> Result<(), Fault>;
    async fn close(&self);
}

/// The key of a server: a fixed one, or one that is renewed.
#[async_trait]
pub trait Keys: Send + Sync {
    /// The key to send now. `None` for a server that wants none.
    async fn key(&self) -> Result<Option<String>, Fault>;
    /// The server refused `key`. Whether another one may work.
    async fn refused(&self, key: &str) -> bool;
}
