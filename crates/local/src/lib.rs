//! Adam on this computer: the engine of adam-rs inside this program, over the person's folder.
mod file;
mod rules;

pub use file::{private_dir, write_private};

use adam_engine::adam_a2a::AccessTier;
use adam_engine::adam_assembly::AgentDef;
use adam_engine::adam_core::{DynStore, DynTurnKeys, RunId, Store as _, turn::Ed25519TurnKeys};
use adam_engine::adam_model::{AfterRejection, CredentialHeaders, CredentialRequest, DynModel, ModelCredentials, ModelError, ModelProfiles, Rejection};
use adam_engine::adam_runtime::{RunEvent, StepEvent, StepKind, StepState as Its};
use adam_engine::{ConversationId, Decision, Engine, EngineError, EngineEvent, RunInfo, RunState};
use adam_model_openai::{OpenAiCompatible, OpenAiConfig};
use adam_model_responses::{ResponsesClient, ResponsesConfig};
use adam_store_sqlite::SqliteStore;
use adam_tui_core::{About, Answer, Answers, Approval, Event, Events, Fault, Keys, Mode, Model, Place, Say, Step, StepState, Wire, clean, line};
use async_trait::async_trait;
use futures::StreamExt as _;
use rules::Rules;
use secrecy::SecretString;
use std::collections::{HashMap, hash_map::Entry};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

include!(concat!(env!("OUT_DIR"), "/adam_agent.rs"));

/// What the Adam on this computer needs.
pub struct Setup {
    /// The folder it works in.
    pub folder: PathBuf,
    /// Where its saved steps go: a folder of its own for each folder and login.
    pub state: PathBuf,
    pub base_url: String,
    pub wire: Wire,
    pub models: Vec<Model>,
    /// The model that answers when the person picked none.
    pub model: String,
    pub keys: Arc<dyn Keys>,
}

pub struct Here {
    engine: Engine,
    rules: Arc<Rules>,
    about: About,
}

/// Gives the engine's model client the key of the login, as it is at each call.
struct Key(Arc<dyn Keys>, std::sync::Mutex<String>);

#[async_trait]
impl ModelCredentials for Key {
    async fn headers(&self, _call: CredentialRequest<'_>) -> Result<CredentialHeaders, ModelError> {
        let key = self.0.key().await.map_err(|e| match e {
            Fault::SignIn(text) => ModelError::Auth(text),
            Fault::Failed(text) => ModelError::transient(text),
        })?;
        let Some(key) = key else { return Ok(CredentialHeaders::none()) };
        if let Ok(mut last) = self.1.lock() {
            last.clone_from(&key);
        }
        Ok(CredentialHeaders::bearer(&SecretString::from(key)))
    }

    async fn rejected(&self, _call: CredentialRequest<'_>, _why: &Rejection) -> AfterRejection {
        let sent = self.1.lock().map(|k| k.clone()).unwrap_or_default();
        if self.0.refused(&sent).await { AfterRejection::Retry } else { AfterRejection::GiveUp }
    }
}

fn fault(e: EngineError) -> Fault {
    Fault::new(e)
}

/// The key this folder's history is signed with. It has to outlive the program, else no saved work is trusted again.
fn turn_keys(state: &Path) -> Result<DynTurnKeys, Fault> {
    let path = state.join("turn-key.pem");
    if !path.exists() {
        use base64::Engine as _;
        let mut der = vec![0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).map_err(Fault::new)?;
        der.extend_from_slice(&seed);
        let body = base64::engine::general_purpose::STANDARD.encode(&der);
        write_private(&path, format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n").as_bytes())?;
    }
    Ok(Arc::new(Ed25519TurnKeys::from_files(&path, None, None).map_err(Fault::new)?))
}

fn profiles(models: &[Model]) -> Option<ModelProfiles> {
    let all: serde_json::Map<String, serde_json::Value> =
        models.iter().filter_map(|m| Some((m.id.clone(), serde_json::json!({ "contextWindow": m.window? })))).collect();
    ModelProfiles::parse_json(&serde_json::json!({ "profiles": all }).to_string()).ok()
}

fn stream(mut from: mpsc::Receiver<Event>) -> Events {
    futures::stream::poll_fn(move |cx| from.poll_recv(cx)).boxed()
}

impl Here {
    pub async fn start(setup: Setup) -> Result<Self, Fault> {
        private_dir(&setup.state)?;
        let store = SqliteStore::open(setup.state.join("adam.db")).map_err(|e| {
            let text = e.to_string();
            if text.contains("lock") {
                Fault::Failed("Adam is already open in this folder, in another window. Close it there first.".into())
            } else {
                Fault::new(text)
            }
        })?;
        store.migrate().await.map_err(Fault::new)?;
        let store: DynStore = Arc::new(store);
        let key = Arc::new(Key(setup.keys, std::sync::Mutex::default()));
        let none = SecretString::from(String::new());
        let profiles = profiles(&setup.models).unwrap_or_default();
        let model: DynModel = match setup.wire {
            Wire::Responses => Arc::new(
                ResponsesClient::new(ResponsesConfig::new(setup.base_url, none)).map_err(Fault::new)?.with_profiles(profiles.clone()).with_credentials(key),
            ),
            Wire::Chat => Arc::new(
                OpenAiCompatible::new(OpenAiConfig::new(setup.base_url, none)).map_err(Fault::new)?.with_profiles(profiles.clone()).with_credentials(key),
            ),
        };
        let agent = AgentDef::from_manifest(AGENT).map_err(Fault::new)?;
        let rules = Arc::new(Rules::default());
        let engine = Engine::builder(store, agent, model, setup.model.clone())
            .local_agent(setup.folder)
            .local_agent_command_time(Duration::from_secs(120), Duration::from_secs(1800))
            .local_agent_overview(true)
            .brief_questions(true)
            .models(profiles)
            .turn_keys(turn_keys(&setup.state)?)
            .plugin(rules::Host(rules.clone()))
            .start()
            .await
            .map_err(fault)?;
        let about = About { agent: "Adam".into(), models: setup.models, model: Some(setup.model), modes: true };
        Ok(Self { engine, rules, about })
    }

    async fn listen(&self, run: RunId) -> Result<Events, Fault> {
        let mut from = self.engine.events(run).await.map_err(fault)?;
        let (to, events) = mpsc::channel(256);
        let rules = self.rules.clone();
        let engine = self.engine.clone();
        tokio::spawn(async move {
            // The helpers at work. Their own runs say what they do.
            let mut helpers = HashMap::<String, (Step, JoinHandle<()>)>::new();
            while let Some(said) = from.next().await {
                let said = match said {
                    Ok(said) => translate(said, &rules),
                    Err(e) => vec![Event::Failed(line(&e.to_string()))],
                };
                for mut event in said {
                    if let Event::Step(step) = &mut event
                        && let Some(session) = helper_session(step)
                    {
                        // The call is done once the helper started; for the person it is done when the helper is.
                        if let Entry::Vacant(free) = helpers.entry(step.id.clone()) {
                            let work = tokio::spawn(watch(engine.clone(), run, session, step.clone(), to.clone()));
                            free.insert((step.clone(), work));
                        } else {
                            continue;
                        }
                        step.state = StepState::Running;
                        step.output = None;
                    }
                    let last = event.is_last();
                    if last && !matches!(event, Event::Asked(_) | Event::Question(_) | Event::Asks(_)) {
                        for (_, (mut step, work)) in helpers.drain() {
                            if !work.is_finished() {
                                work.abort();
                                step.state = if matches!(event, Event::Done(_)) { StepState::Done } else { StepState::Stopped };
                                let _ = to.send(Event::Step(step)).await;
                            }
                        }
                    }
                    if to.send(event).await.is_err() || last {
                        return;
                    }
                }
            }
            let _ = to.send(Event::Failed("Adam stopped in the middle. Open the chat again to go on.".into())).await;
        });
        Ok(stream(events))
    }

    fn run(run: &str) -> Result<RunId, Fault> {
        serde_json::from_value(serde_json::json!(run)).map_err(|_| Fault::Failed("This chat cannot be found any more.".into()))
    }
}

/// The session a step started, when it started a helper.
fn helper_session(step: &Step) -> Option<String> {
    let said = step.output.as_ref().filter(|_| step.helper && step.state == StepState::Done)?;
    serde_json::from_str::<serde_json::Value>(said).ok()?.get("session")?.as_str().map(str::to_owned)
}

/// Says each step of a helper under the step that started it, and when the helper is done.
async fn watch(engine: Engine, parent: RunId, session: String, mut step: Step, to: mpsc::Sender<Event>) {
    let mut state = StepState::Done;
    if let Some(run) = helper_run(&engine, parent, &session).await
        && let Ok(mut events) = engine.events(run).await
    {
        while let Some(Ok(said)) = events.next().await {
            match said {
                EngineEvent::Live(RunEvent::Step(own)) => {
                    let mut own = self::step(own);
                    own.id = format!("{session}:{}", own.id);
                    own.parent = Some(own.parent.map_or_else(|| step.id.clone(), |p| format!("{session}:{p}")));
                    if to.send(Event::Step(own)).await.is_err() {
                        return;
                    }
                }
                EngineEvent::Ended(info) => {
                    match info.state {
                        RunState::Failed => state = StepState::Failed,
                        RunState::Cancelled => state = StepState::Stopped,
                        _ => {}
                    }
                    break;
                }
                _ => {}
            }
        }
    }
    step.state = state;
    step.output = None;
    let _ = to.send(Event::Step(step)).await;
}

async fn helper_run(engine: &Engine, parent: RunId, session: &str) -> Option<RunId> {
    let chat = engine.get(parent).await.ok()??.conversation;
    for _ in 0..20 {
        let all = engine.sessions(&chat).await.unwrap_or_default();
        if let Some(run) = all.into_iter().find(|s| s.session == session).and_then(|s| s.latest) {
            return Some(run);
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    None
}

/// How a run that rests ended, or what it waits for.
fn rest(info: RunInfo, rules: &Rules) -> Option<Event> {
    Some(match info.state {
        RunState::Done => Event::Done(info.output.unwrap_or_default()),
        RunState::Failed => Event::Failed(info.error.unwrap_or_default()),
        RunState::Cancelled => Event::Stopped,
        RunState::Waiting => match info.questions {
            Some(set) => Event::asks(set),
            None => Event::Question(info.question.unwrap_or_default()),
        },
        RunState::AwaitingApproval => Event::Asked(approval(info.approval?, rules)),
        _ => return None,
    })
}

fn approval(ask: adam_engine::ApprovalRequest, rules: &Rules) -> Approval {
    // The engine shows arguments cut. The person sees all of them, or is told that they are cut.
    let (arguments, cut) = match ask.arguments {
        Some(shown) => match rules.whole(&ask.tool, &shown) {
            Some(whole) => (Some(whole), false),
            None => {
                let cut = rules::is_cut(&shown);
                (Some(shown), cut)
            }
        },
        None => (None, true),
    };
    Approval { call: ask.call_id, tool: ask.tool, question: line(&ask.question), arguments, cut }
}

fn step(step: StepEvent) -> Step {
    Step {
        id: step.id,
        parent: step.parent,
        helper: step.kind == StepKind::Subagent,
        label: line(&step.label),
        state: match step.state {
            Its::Waiting => StepState::Waiting,
            Its::Completed => StepState::Done,
            Its::Failed => StepState::Failed,
            Its::Canceled => StepState::Stopped,
            _ => StepState::Running,
        },
        icon: step.icon.map(|i| i.as_str().to_owned()),
        detail: step.detail.map(|d| clean(&d)),
        input: step.input,
        output: step.output.map(|o| clean(&o.text)),
    }
}

fn translate(said: EngineEvent, rules: &Rules) -> Vec<Event> {
    let at = |offset: u64| usize::try_from(offset).unwrap_or(usize::MAX);
    match said {
        EngineEvent::Live(live) => match live {
            RunEvent::Step(s) => vec![Event::Step(step(s))],
            RunEvent::TextDelta { stream, offset, text, .. } => vec![Event::Text { stream, offset: at(offset), text }],
            RunEvent::ReasoningDelta { stream, offset, text, .. } => vec![Event::Thought { stream, offset: at(offset), text }],
            RunEvent::Usage(u) => vec![Event::Usage { call: u.call, input: u.usage.input_tokens, output: u.usage.output_tokens, window: u.context_window }],
            _ => vec![],
        },
        EngineEvent::Snapshot(info) | EngineEvent::Ended(info) => rest(info, rules).into_iter().collect(),
        EngineEvent::ApprovalAsked(ask) => vec![Event::Asked(approval(ask, rules))],
        EngineEvent::QuestionsAsked(set) => vec![Event::asks(set)],
        _ => vec![],
    }
}

#[async_trait]
impl Place for Here {
    fn about(&self) -> &About {
        &self.about
    }

    async fn say(&self, say: Say) -> Result<Events, Fault> {
        let tier = if say.how.mode == Mode::Plan { AccessTier::Plan } else { AccessTier::Auto };
        let mut words = adam_engine::Say::new(say.text).with_tier(tier);
        if let Some(model) = say.how.model.or_else(|| self.about.model.clone()) {
            words = words.with_model(model);
        }
        let chat = say.after.map(|(chat, _)| ConversationId::new(chat));
        let turn = self.engine.send(chat.as_ref(), words).await.map_err(fault)?;
        self.rules.started(&turn.run.to_string(), say.how.mode);
        let mut from = self.listen(turn.run).await?;
        let (to, events) = mpsc::channel(256);
        let started = Event::Started { run: turn.run.to_string(), chat: turn.conversation.as_str().into() };
        tokio::spawn(async move {
            if to.send(started).await.is_err() {
                return;
            }
            while let Some(event) = from.next().await {
                if to.send(event).await.is_err() {
                    return;
                }
            }
        });
        Ok(stream(events))
    }

    async fn follow(&self, _chat: &str, run: &str) -> Result<Events, Fault> {
        self.listen(Self::run(run)?).await
    }

    async fn steer(&self, _chat: &str, run: &str, text: &str) -> Result<(), Fault> {
        self.engine.steer(Self::run(run)?, adam_engine::Say::new(text)).await.map(|_| ()).map_err(fault)
    }

    async fn answer(&self, _chat: &str, run: &str, call: &str, answer: Answer) -> Result<Events, Fault> {
        let decision = match answer {
            Answer::Yes => Decision::Approve,
            Answer::No(why) => Decision::Refuse(why),
        };
        let run = Self::run(run)?;
        self.engine.approve(run, call, decision).await.map_err(fault)?;
        self.listen(run).await
    }

    async fn reply(&self, _chat: &str, run: &str, text: &str) -> Result<Events, Fault> {
        let run = Self::run(run)?;
        self.engine.answer(run, adam_engine::Say::new(text)).await.map_err(fault)?;
        self.listen(run).await
    }

    async fn choose(&self, _chat: &str, run: &str, answers: Answers) -> Result<Events, Fault> {
        let run = Self::run(run)?;
        let ask = answers.ask_id.clone();
        self.engine.answer_questions(run, &ask, answers).await.map_err(fault)?;
        self.listen(run).await
    }

    async fn stop(&self, run: &str) -> Result<(), Fault> {
        self.engine.cancel(Self::run(run)?).await.map(|_| ()).map_err(fault)
    }

    async fn close(&self) {
        let _ = tokio::time::timeout(Duration::from_secs(5), self.engine.shutdown()).await;
    }
}
