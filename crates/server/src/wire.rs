//! What an A2A server says, as [`Event`]s; and what we say, as A2A messages.
use a2a::{Message, Part, PartContent, Role, StreamResponse, Task, TaskState, TaskStatus};
use adam_tui_core::{Answer, Answers, Approval, Event, Fault, Mode, QuestionSet, Say, Step, StepState, line};
use serde_json::{Value, json};
use std::collections::HashMap;

pub const STEPS: &str = "https://agents.vymalo.com/a2a/extensions/steps/v1";
pub const TEXT: &str = "https://agents.vymalo.com/a2a/extensions/text-stream/v1";
pub const USAGE: &str = "https://agents.vymalo.com/a2a/extensions/usage/v1";
pub const APPROVALS: &str = "https://agents.vymalo.com/a2a/extensions/approvals/v1";
pub const TIER: &str = "https://agents.vymalo.com/a2a/extensions/access-tier/v1";
pub const MODEL: &str = "https://agents.vymalo.com/a2a/extensions/model-pick/v1";
pub const STEER: &str = "https://agents.vymalo.com/a2a/extensions/steer/v1";
pub const QUESTIONS: &str = "https://agents.vymalo.com/a2a/extensions/questions/v1";
/// What this client understands.
pub const KNOWN: [&str; 8] = [STEPS, TEXT, USAGE, APPROVALS, TIER, MODEL, STEER, QUESTIONS];

const ASK: &str = "application/vnd.vymalo.approval+json";
const SET: &str = "application/vnd.vymalo.questions+json";
const CHOSEN: &str = "application/vnd.vymalo.questions-answer+json";
const ANSWER: &str = "application/vnd.vymalo.approval-answer+json";

/// Whether an extension is about one message: naming it without a value there is an error.
pub fn per_message(uri: &str) -> bool {
    uri == TIER || uri == MODEL
}

fn message(parts: Vec<Part>, active: &[String]) -> Message {
    let mut message = Message::new(Role::User, parts);
    let active: Vec<String> = active.iter().filter(|uri| !per_message(uri)).cloned().collect();
    message.extensions = (!active.is_empty()).then_some(active);
    message
}

pub fn said(say: &Say, active: &[String]) -> Message {
    let mut out = message(vec![Part::text(say.text.clone())], active);
    if let Some((chat, run)) = &say.after {
        out.context_id = Some(chat.clone());
        out.reference_task_ids = Some(vec![run.clone()]);
    }
    let on = |uri: &str| active.iter().any(|a| a == uri);
    let mut extra = HashMap::new();
    if on(TIER) {
        let tier = if say.how.mode == Mode::Plan { "plan" } else { "auto" };
        extra.insert(TIER.to_owned(), json!({ "tier": tier }));
    }
    if let Some(model) = say.how.model.as_ref().filter(|_| on(MODEL)) {
        extra.insert(MODEL.to_owned(), json!({ "model": model }));
    }
    if !extra.is_empty() {
        out.extensions.get_or_insert_default().extend(extra.keys().cloned());
        out.metadata = Some(extra);
    }
    out
}

/// Words to a run that is there.
pub fn words_to(chat: &str, run: &str, text: &str, active: &[String]) -> Message {
    let mut out = message(vec![Part::text(text)], active);
    out.context_id = Some(chat.into());
    out.task_id = Some(run.into());
    out
}

pub fn answer(chat: &str, run: &str, call: &str, answer: &Answer, active: &[String]) -> Message {
    if !active.iter().any(|a| a == APPROVALS) {
        let words = match answer {
            Answer::Yes => "yes".to_owned(),
            Answer::No(None) => "no".to_owned(),
            Answer::No(Some(why)) => format!("no: {why}"),
        };
        return words_to(chat, run, &words, active);
    }
    let decision = match answer {
        Answer::Yes => json!({"type": "allow"}),
        Answer::No(None) => json!({"type": "refuse"}),
        Answer::No(Some(why)) => json!({"type": "refuse", "reason": why.chars().take(500).collect::<String>()}),
    };
    let mut part = Part::text("");
    part.content = PartContent::Data(json!({"callId": call, "decision": decision}));
    part.media_type = Some(ANSWER.into());
    let mut out = words_to(chat, run, "", active);
    out.parts = vec![part];
    out
}

/// The answer of a question set.
pub fn chosen(chat: &str, run: &str, answers: &Answers, active: &[String]) -> Result<Message, Fault> {
    let mut part = Part::data(serde_json::to_value(answers).map_err(Fault::new)?);
    part.media_type = Some(CHOSEN.into());
    let mut out = words_to(chat, run, "", active);
    out.parts = vec![part];
    Ok(out)
}

pub fn words(message: Option<&Message>) -> String {
    let parts = message.into_iter().flat_map(|m| &m.parts);
    parts.filter_map(|p| if let PartContent::Text(t) = &p.content { Some(t.as_str()) } else { None }).collect::<Vec<_>>().join("\n")
}

pub fn events(from: StreamResponse) -> Vec<Event> {
    match from {
        StreamResponse::Task(task) => task_events(task),
        StreamResponse::Message(message) => vec![Event::Done(words(Some(&message)))],
        StreamResponse::StatusUpdate(update) => {
            let mut out = vec![];
            out.extend(update.metadata.as_ref().and_then(|m| usage(m.get(USAGE)?)));
            out.extend(status(&update.status));
            out
        }
        StreamResponse::ArtifactUpdate(update) => {
            let artifact = update.artifact;
            let Some(about) = artifact.metadata.as_ref().and_then(|m| m.get(TEXT)) else { return vec![] };
            let offset = number(&about["offset"]).and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
            let text = artifact.parts.into_iter().filter_map(|p| if let PartContent::Text(t) = p.content { Some(t) } else { None }).collect();
            let stream = artifact.artifact_id;
            match about["kind"].as_str() {
                None => vec![Event::Text { stream, offset, text }],
                Some("reasoning") => vec![Event::Thought { stream, offset, text }],
                Some(_) => vec![],
            }
        }
    }
}

pub fn task_events(task: Task) -> Vec<Event> {
    let mut out = vec![Event::Started { run: task.id, chat: task.context_id }];
    out.extend(status(&task.status));
    out
}

fn status(status: &TaskStatus) -> Vec<Event> {
    let message = status.message.as_ref();
    let about = |uri: &str| message.and_then(|m| m.metadata.as_ref()).and_then(|m| m.get(uri));
    let text = words(message);
    let stream = about(TEXT).and_then(|t| t["streamId"].as_str()).map(str::to_owned);
    match status.state {
        TaskState::Completed => {
            let whole = stream.map(|s| Event::Said { stream: Some(s), text: text.clone() });
            whole.into_iter().chain([Event::Done(text)]).collect()
        }
        TaskState::Failed | TaskState::Rejected => vec![Event::Failed(text)],
        TaskState::Canceled => vec![Event::Stopped],
        TaskState::InputRequired | TaskState::AuthRequired => match message.and_then(approval) {
            Some(ask) => vec![Event::Asked(ask)],
            // A set that this app does not understand is still there in words.
            None => vec![message.and_then(questions).map_or(Event::Question(text), Event::asks)],
        },
        _ => {
            let step = about(STEPS).and_then(step).map(Event::Step);
            step.or_else(|| stream.map(|s| Event::Said { stream: Some(s), text })).into_iter().collect()
        }
    }
}

fn questions(message: &Message) -> Option<QuestionSet> {
    let data = message.parts.iter().find_map(|p| match &p.content {
        PartContent::Data(data) if p.media_type.as_deref() == Some(SET) => Some(data.clone()),
        _ => None,
    })?;
    let set: QuestionSet = serde_json::from_value(whole(data)).ok()?;
    set.validate().ok().map(|()| set)
}

/// The same value with 6 where it says 6.0.
fn whole(value: Value) -> Value {
    match value {
        Value::Array(all) => all.into_iter().map(whole).collect(),
        Value::Object(all) => Value::Object(all.into_iter().map(|(k, v)| (k, whole(v))).collect()),
        value => number(&value).map_or(value, Value::from),
    }
}

fn approval(message: &Message) -> Option<Approval> {
    let data = message.parts.iter().find_map(|p| match &p.content {
        PartContent::Data(data) if p.media_type.as_deref() == Some(ASK) => Some(data),
        _ => None,
    })?;
    let arguments = data["arguments"].as_object().cloned();
    Some(Approval {
        call: data["callId"].as_str()?.into(),
        tool: line(data["tool"].as_str()?),
        question: data["question"].as_str().map(line).unwrap_or_default(),
        cut: data["argumentsCut"] == true || arguments.is_none(),
        arguments,
    })
}

fn step(report: &Value) -> Option<Step> {
    let word = |name: &str| report[name].as_str().map(str::to_owned);
    Some(Step {
        id: word("id")?,
        parent: word("parentId"),
        helper: report["kind"] == "subagent",
        label: word("label").unwrap_or_default(),
        state: match report["state"].as_str()? {
            "waiting" => StepState::Waiting,
            "completed" => StepState::Done,
            "failed" => StepState::Failed,
            "canceled" => StepState::Stopped,
            _ => StepState::Running,
        },
        icon: word("icon"),
        detail: word("detail"),
        input: report["input"].as_object().cloned(),
        output: report["output"]["text"].as_str().map(str::to_owned),
    })
}

fn usage(report: &Value) -> Option<Event> {
    Some(Event::Usage {
        call: report["call"].as_str()?.into(),
        input: number(&report["inputTokens"])?,
        output: number(&report["outputTokens"])?,
        window: number(&report["contextWindow"]),
    })
}

/// A whole number. The metadata of A2A travels as JSON numbers, where 6 may be written 6.0.
fn number(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_f64().filter(|n| n.fract() == 0.0 && (0.0..9e15).contains(n)).map(|n| n as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_set_comes_as_a_card_and_its_answer_goes_back() {
        let set = json!({"v": 1.0, "askId": "a", "questions": [{"id": "q", "prompt": "Which?", "kind": "multiple", "max": 2.0,
            "options": [{"id": "x", "label": "X"}, {"id": "y", "label": "Y"}]}]});
        let asked = |data: Value| {
            let mut part = Part::data(data);
            part.media_type = Some(SET.into());
            let message = Message::new(Role::Agent, vec![Part::text("1. Which?"), part]);
            super::status(&TaskStatus { state: TaskState::InputRequired, message: Some(message), timestamp: None })
        };
        assert!(matches!(&asked(set)[..], [Event::Asks(set)] if set.ask_id == "a" && set.questions[0].multiple_bounds() == Some((1, 2))));
        assert_eq!(asked(json!({"v": 2, "new": true})), [Event::Question("1. Which?".into())]);
        let answers = Answers { ask_id: "a".into(), skipped: Some(true), ..Answers::default() };
        let sent = serde_json::to_value(chosen("c", "t", &answers, &[]).unwrap()).unwrap();
        assert_eq!(sent["parts"][0]["data"], json!({"askId": "a", "skipped": true}));
    }

    #[test]
    fn a_yes_goes_by_the_id_of_its_call_and_alone() {
        let all: Vec<String> = KNOWN.iter().map(|s| (*s).to_owned()).collect();
        let sent = serde_json::to_value(answer("c", "t", "call", &Answer::No(Some("use b".into())), &all)).unwrap();
        assert_eq!(sent["parts"].as_array().map(Vec::len), Some(1));
        assert_eq!(sent["parts"][0]["data"], json!({"callId": "call", "decision": {"type": "refuse", "reason": "use b"}}));
        assert!(!sent["extensions"].to_string().contains(TIER), "only a message with a tier may name that extension");
        let plain = answer("c", "t", "call", &Answer::Yes, &[]);
        assert_eq!(words(Some(&plain)), "yes");
    }

    #[test]
    fn only_what_the_server_lists_is_sent() {
        let say = Say { text: "hi".into(), after: None, how: adam_tui_core::How { mode: Mode::Plan, model: Some("m".into()) } };
        assert_eq!(said(&say, &[]).metadata, None);
        let sent = said(&say, &[TIER.into(), MODEL.into()]);
        assert_eq!(sent.extensions.map(|e| e.len()), Some(2));
        let sent = sent.metadata.unwrap();
        assert_eq!((&sent[TIER]["tier"], &sent[MODEL]["model"]), (&json!("plan"), &json!("m")));
    }
}
