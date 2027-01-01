//! What happened in a chat, built from events. The same event twice changes nothing, so a place may repeat itself after a
//! broken line.
use crate::{Approval, Event, Mode, Step, StepState, clean};
use adam_questions::QuestionSet;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Entry {
    You(String),
    Said {
        stream: String,
        text: String,
    },
    Thought {
        stream: String,
        text: String,
    },
    Step(Step),
    /// What Adam asked with choices, and what the person answered.
    Asked(Vec<(String, String)>),
    /// A line about the work itself; `bad` when something went wrong.
    Note {
        text: String,
        bad: bool,
    },
}

/// What the chat waits for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Waits {
    /// The person's next message.
    #[default]
    You,
    /// Adam works.
    Adam,
    Yes(Approval),
    Words,
    Asks(QuestionSet),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Log {
    pub entries: Vec<Entry>,
    pub waits: Waits,
    pub lost: bool,
    /// The last answer ended well (`Some(true)`), badly, or not yet.
    pub ended: Option<bool>,
    calls: BTreeSet<String>,
    /// Tokens of every call, and what the last call held, of how much.
    pub tokens: u64,
    pub held: Option<(u64, Option<u64>)>,
}

impl Log {
    pub fn you(&mut self, text: &str) {
        self.entries.push(Entry::You(clean(text)));
        self.waits = Waits::Adam;
        self.ended = None;
    }

    /// The person answered a question set: Adam goes on.
    pub fn chose(&mut self, rows: Vec<(String, String)>) {
        self.entries.push(Entry::Asked(rows.into_iter().map(|(q, a)| (clean(&q), clean(&a))).collect()));
        self.waits = Waits::Adam;
    }

    /// The answer did not arrive: it is asked again.
    pub fn not_chosen(&mut self) {
        if let Some(Entry::Asked(_)) = self.entries.last() {
            self.entries.pop();
        }
    }

    pub fn note(&mut self, text: impl Into<String>, bad: bool) {
        self.entries.push(Entry::Note { text: clean(&text.into()), bad });
    }

    /// The person answered: Adam goes on.
    pub fn answered(&mut self, yes: bool) {
        if let Waits::Yes(ask) = std::mem::take(&mut self.waits) {
            let id = format!("tool:{}", ask.call);
            if let Some(step) = self.step_mut(&id) {
                step.state = if yes { StepState::Running } else { StepState::Stopped };
                if !yes {
                    step.detail = Some("you said no".into());
                }
            }
        }
        self.waits = Waits::Adam;
    }

    pub fn steps(&self) -> impl Iterator<Item = &Step> {
        self.entries.iter().filter_map(|e| if let Entry::Step(s) = e { Some(s) } else { None })
    }

    fn step_mut(&mut self, id: &str) -> Option<&mut Step> {
        self.entries.iter_mut().rev().find_map(|e| match e {
            Entry::Step(s) if s.id == id => Some(s),
            _ => None,
        })
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Started { .. } => self.waits = Waits::Adam,
            Event::Step(new) => self.step(new),
            Event::Text { stream, offset, text } => self.piece(stream, offset, &text, false),
            Event::Thought { stream, offset, text } => self.piece(stream, offset, &text, true),
            Event::Said { stream, text } => self.said(stream, &text),
            Event::Usage { call, input, output, window } => {
                if self.calls.insert(call) {
                    self.tokens += input + output;
                    self.held = Some((input + output, window));
                }
            }
            Event::Lost => self.lost = true,
            Event::Back => self.lost = false,
            Event::Asked(ask) => {
                self.lost = false;
                let id = format!("tool:{}", ask.call);
                match self.step_mut(&id) {
                    Some(step) => {
                        step.state = StepState::Waiting;
                        if ask.arguments.is_some() {
                            step.input.clone_from(&ask.arguments);
                        }
                    }
                    None => self.entries.push(Entry::Step(Step {
                        id,
                        parent: None,
                        helper: false,
                        label: ask.tool.clone(),
                        state: StepState::Waiting,
                        icon: None,
                        detail: None,
                        input: ask.arguments.clone(),
                        output: None,
                    })),
                }
                self.waits = Waits::Yes(ask);
            }
            Event::Question(text) => {
                self.said(None, &text);
                self.rest(Waits::Words, None);
            }
            Event::Asks(set) => self.rest(Waits::Asks(set), None),
            Event::Done(text) => {
                self.said(None, &text);
                self.rest(Waits::You, Some(true));
            }
            Event::Failed(text) => {
                self.note(if text.is_empty() { "It failed, and did not say why.".into() } else { text }, true);
                self.rest(Waits::You, Some(false));
            }
            Event::Stopped => {
                self.note("Stopped.", false);
                self.rest(Waits::You, None);
            }
        }
    }

    fn rest(&mut self, waits: Waits, ended: Option<bool>) {
        self.lost = false;
        self.ended = ended;
        // Nothing runs on once the run rests, whatever report was missed.
        if waits == Waits::You {
            for e in &mut self.entries {
                if let Entry::Step(s) = e
                    && matches!(s.state, StepState::Running | StepState::Waiting)
                {
                    s.state = if ended == Some(true) { StepState::Done } else { StepState::Stopped };
                }
            }
        }
        self.waits = waits;
    }

    fn step(&mut self, new: Step) {
        let Some(old) = self.step_mut(&new.id) else {
            self.entries.push(Entry::Step(new));
            return;
        };
        // A repeated report never takes an ended step back.
        let ended = |s: StepState| matches!(s, StepState::Done | StepState::Failed | StepState::Stopped);
        if ended(old.state) && !ended(new.state) {
            return;
        }
        old.state = new.state;
        old.label = new.label;
        old.detail = new.detail.or(old.detail.take());
        // The approval showed the whole input; a report may hold it cut.
        old.input = old.input.take().or(new.input);
        old.output = new.output.or(old.output.take());
        old.icon = new.icon.or(old.icon.take());
    }

    /// A turn that broke off is written again under a new name that differs only in its last part. The first try goes.
    fn written_again(&mut self, id: &str) {
        let Some((turn, _)) = id.rsplit_once('-').filter(|(turn, _)| turn.contains('-')) else { return };
        self.entries.retain(|e| match e {
            Entry::Said { stream, .. } | Entry::Thought { stream, .. } => stream == id || stream.rsplit_once('-').is_none_or(|(t, _)| t != turn),
            _ => true,
        });
    }

    fn piece(&mut self, id: String, offset: usize, text: &str, thought: bool) {
        self.written_again(&id);
        // Pieces are kept as they came: an offset counts their bytes. They are cleaned when shown.
        let found = self.entries.iter_mut().rev().find_map(|e| match e {
            Entry::Said { stream, text } if !thought && *stream == id => Some(text),
            Entry::Thought { stream, text } if thought && *stream == id => Some(text),
            _ => None,
        });
        match found {
            Some(have) if offset <= have.len() => {
                let known = have.len() - offset;
                if let Some(new) = text.get(known..) {
                    have.push_str(new);
                }
            }
            // A gap: the whole text comes with the turn.
            Some(_) => {}
            None if text.is_empty() => {}
            None if thought => self.entries.push(Entry::Thought { stream: id, text: text.into() }),
            None => self.entries.push(Entry::Said { stream: id, text: text.into() }),
        }
    }

    /// The whole of a text: it takes the place of its pieces.
    fn said(&mut self, stream: Option<String>, whole: &str) {
        if whole.trim().is_empty() {
            return;
        }
        if let Some(id) = &stream {
            self.written_again(id);
        }
        let last_you = self.entries.iter().rposition(|e| matches!(e, Entry::You(_))).unwrap_or(0);
        let pieces = self.entries[last_you..].iter_mut().rev().find_map(|e| match e {
            Entry::Said { stream: s, text } if stream.as_ref().map_or_else(|| whole.starts_with(text.trim()), |id| id == s) => Some(text),
            _ => None,
        });
        match pieces {
            Some(text) => *text = whole.into(),
            None => self.entries.push(Entry::Said { stream: stream.unwrap_or_default(), text: whole.into() }),
        }
    }
}

/// The kind of work a tool does, as the person allows it: one yes "for this chat" covers the kind.
pub fn scope(tool: &str) -> &str {
    match tool {
        "write_file" | "edit_file" | "apply_patch" => "file changes",
        "run_command" | "run" => "commands",
        other => other,
    }
}

/// Whether the person has to say yes. Arguments that were cut are always looked at.
pub fn needs_yes(mode: Mode, allowed: &BTreeSet<String>, ask: &Approval) -> bool {
    let kind = scope(&ask.tool);
    ask.cut || !(allowed.contains(kind) || (mode == Mode::Auto && kind == "file changes"))
}

/// A row of a change: `+`, `-` or a blank, and its words.
pub type Diff = Vec<(char, String)>;

/// What a call would change, from its arguments.
pub fn diff(input: &Map<String, Value>) -> Diff {
    let words = |name: &str| input.get(name).and_then(Value::as_str);
    let rows = |sign: char, text: &str| text.lines().map(|l| (sign, clean(l))).collect::<Vec<_>>();
    if let Some(patch) = words("patch") {
        // Every line stays: a removed line that starts with two dashes looks like a header.
        return patch
            .lines()
            .map(|l| match l.chars().next() {
                Some(c @ ('+' | '-')) => (c, clean(&l[1..])),
                _ => (' ', clean(l)),
            })
            .collect();
    }
    if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        return edits.iter().filter_map(Value::as_object).flat_map(diff).collect();
    }
    let old = words("old_string").or_else(|| words("old_text")).or_else(|| words("old"));
    let new = words("new_string").or_else(|| words("new_text")).or_else(|| words("new")).or_else(|| words("content"));
    if old.is_none() && new.is_none() {
        return Vec::new();
    }
    let (old, new) = (old.unwrap_or_default(), new.unwrap_or_default());
    // The lines both share at the ends are context.
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let mut out = rows(' ', &a[..head].join("\n"));
    out.extend(rows('-', &a[head..a.len() - tail].join("\n")));
    out.extend(rows('+', &b[head..b.len() - tail].join("\n")));
    out.extend(rows(' ', &a[a.len() - tail..].join("\n")));
    out
}

const OLD_AND_NEW: [&str; 7] = ["old", "old_string", "old_text", "new", "new_string", "new_text", "content"];

/// The arguments that [`diff`] shows whole. The person has to see every other one before they say yes.
pub fn shown_by_diff(input: &Map<String, Value>) -> Vec<&str> {
    if input.get("patch").is_some_and(Value::is_string) {
        return vec!["patch"];
    }
    if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        let plain = |e: &Value| e.as_object().is_some_and(|e| shown_by_diff(e).len() == e.len());
        return if edits.iter().all(plain) { vec!["edits"] } else { vec![] };
    }
    let first = |names: &[&'static str]| names.iter().copied().find(|n| input.get(*n).is_some_and(Value::is_string));
    first(&OLD_AND_NEW[..3]).into_iter().chain(first(&["new_string", "new_text", "new", "content"])).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn nothing_of_a_change_stays_hidden() {
        let of = |v: Value| shown_by_diff(v.as_object().unwrap()).into_iter().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(of(serde_json::json!({"old": "a", "new": "b", "new_path": "c"})), ["old", "new"]);
        assert_eq!(of(serde_json::json!({"edits": [{"old": "a", "new": "b"}]})), ["edits"]);
        assert!(of(serde_json::json!({"edits": [{"old": "a", "new": "b", "all": true}]})).is_empty());
        let sql = serde_json::json!({"patch": "--- a\n--- keep\n+x"});
        assert_eq!(diff(sql.as_object().unwrap()).len(), 3);
    }

    use super::*;

    fn text(offset: usize, text: &str) -> Event {
        Event::Text { stream: "s".into(), offset, text: text.into() }
    }
    fn step(state: StepState) -> Step {
        Step { id: "tool:1".into(), parent: None, helper: false, label: "edit_file".into(), state, icon: None, detail: None, input: None, output: None }
    }
    fn ask(tool: &str, cut: bool) -> Approval {
        let arguments = serde_json::json!({"path": "a", "old_string": "x\ny\nz", "new_string": "x\nY\nz"});
        Approval { call: "1".into(), tool: tool.into(), question: "?".into(), arguments: arguments.as_object().cloned(), cut }
    }

    #[test]
    fn a_turn_that_broke_off_is_shown_once() {
        let mut log = Log::default();
        log.you("hi");
        let piece = |stream: &str, text: &str| Event::Text { stream: stream.into(), offset: 0, text: text.into() };
        log.apply(piece("run-m0-aaaa", "Hel"));
        log.apply(piece("run-m0-bbbb", "Hello"));
        log.apply(piece("run-m1-cccc", "More"));
        let said: Vec<_> = log.entries.iter().filter_map(|e| if let Entry::Said { text, .. } = e { Some(text.as_str()) } else { None }).collect();
        assert_eq!(said, ["Hello", "More"]);
    }

    #[test]
    fn repeated_events_change_nothing() {
        let mut log = Log::default();
        log.you("hi");
        for _ in 0..2 {
            log.apply(text(0, "Hel"));
            log.apply(text(3, "lo"));
            log.apply(Event::Step(step(StepState::Running)));
            log.apply(Event::Step(step(StepState::Done)));
            log.apply(Event::Usage { call: "c".into(), input: 5, output: 2, window: Some(10) });
        }
        log.apply(Event::Done("Hello".into()));
        assert_eq!(log.entries.len(), 3, "{:?}", log.entries);
        assert_eq!(log.entries[1], Entry::Said { stream: "s".into(), text: "Hello".into() });
        assert_eq!((log.tokens, log.held), (7, Some((7, Some(10)))));
        assert_eq!((log.waits.clone(), log.ended), (Waits::You, Some(true)));
    }

    #[test]
    fn a_lost_piece_is_filled_by_the_whole() {
        let mut log = Log::default();
        log.you("hi");
        log.apply(text(0, "Hel"));
        log.apply(text(9, "!"));
        log.apply(Event::Said { stream: Some("s".into()), text: "Hello you!".into() });
        assert_eq!(log.entries[1], Entry::Said { stream: "s".into(), text: "Hello you!".into() });
    }

    #[test]
    fn the_same_answer_to_two_questions_shows_twice() {
        let mut log = Log::default();
        for _ in 0..2 {
            log.you("hi");
            log.apply(Event::Done("Hello".into()));
        }
        assert_eq!(log.entries.len(), 4);
    }

    #[test]
    fn a_no_marks_the_step() {
        let mut log = Log::default();
        log.apply(Event::Asked(ask("edit_file", false)));
        assert!(matches!(log.waits, Waits::Yes(_)));
        log.answered(false);
        assert_eq!(log.steps().next().map(|s| s.state), Some(StepState::Stopped));
        assert_eq!(log.waits, Waits::Adam);
    }

    #[test]
    fn it_asks_unless_the_person_said_otherwise() {
        let none = BTreeSet::new();
        let commands = BTreeSet::from(["commands".to_owned()]);
        let yes = |mode, allowed: &BTreeSet<String>, tool, cut| needs_yes(mode, allowed, &ask(tool, cut));
        assert!(yes(Mode::Build, &none, "edit_file", false));
        assert!(!yes(Mode::Auto, &none, "edit_file", false));
        assert!(yes(Mode::Auto, &none, "edit_file", true), "cut arguments are looked at");
        assert!(yes(Mode::Auto, &none, "run_command", false));
        assert!(!yes(Mode::Build, &commands, "run_command", false));
        assert!(yes(Mode::Build, &commands, "run_command", true));
        assert!(yes(Mode::Build, &commands, "edit_file", false));
    }

    #[test]
    fn a_change_shows_what_is_around_it() {
        let rows = diff(&ask("edit_file", false).arguments.unwrap());
        let signs: String = rows.iter().map(|r| r.0).collect();
        assert_eq!(signs, " -+ ");
    }
}
