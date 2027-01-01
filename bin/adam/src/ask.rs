//! The card of a question set: one question at a time, and the answers so far. No screen here, only what a key changes.
use adam_tui_core::{Answers, Given, Question, QuestionSet, Spec, clean, line, validate_answers};
use crossterm::event::KeyCode as K;
use std::collections::BTreeSet;

/// What a person has put down for one question.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    /// The marked row.
    pub row: usize,
    pub ticked: BTreeSet<usize>,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Card {
    pub ask: String,
    /// The question that is shown.
    pub at: usize,
    pub drafts: Vec<Draft>,
    pub wrong: Option<String>,
}

/// A row that can be picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Option(usize),
    /// The person's own words.
    Own,
    Skip,
}

pub fn rows(q: &Question) -> Vec<Row> {
    let mut out: Vec<Row> = (0..q.options().len()).map(Row::Option).collect();
    out.push(Row::Own);
    if !q.required && !q.options().is_empty() {
        out.push(Row::Skip);
    }
    out
}

impl Card {
    pub fn new(set: &QuestionSet) -> Self {
        let draft = |q: &Question| {
            let liked = q.options().iter().enumerate().filter(|(_, o)| o.recommended).map(|(i, _)| i);
            let several = matches!(q.spec, Spec::Multiple { .. });
            let liked: BTreeSet<usize> = liked.collect();
            Draft { row: liked.first().copied().unwrap_or(0), ticked: if several { liked } else { BTreeSet::new() }, text: String::new() }
        };
        Self { ask: set.ask_id.clone(), at: 0, drafts: set.questions.iter().map(draft).collect(), wrong: None }
    }

    /// The row that takes the letters.
    pub fn writes(&self, set: &QuestionSet) -> bool {
        rows(&set.questions[self.at]).get(self.drafts[self.at].row) == Some(&Row::Own)
    }

    pub fn paste(&mut self, set: &QuestionSet, text: &str) {
        let own = set.questions[self.at].options().len();
        let several = matches!(set.questions[self.at].spec, Spec::Text { multiline: true, .. });
        let draft = &mut self.drafts[self.at];
        draft.row = own;
        draft.text.push_str(&if several { clean(text) } else { line(text) });
        self.wrong = None;
    }

    /// Takes a key. What comes back is the whole answer, once the last question has one.
    pub fn key(&mut self, set: &QuestionSet, key: K, ctrl: bool) -> Option<Answers> {
        let q = &set.questions[self.at];
        let rows = rows(q);
        let several = matches!(q.spec, Spec::Multiple { .. });
        let writes = self.writes(set);
        let options = q.options().len();
        let draft = &mut self.drafts[self.at];
        self.wrong = None;
        match key {
            K::Char('u') if ctrl => draft.text.clear(),
            K::Char('w') if ctrl => {
                let end = draft.text.trim_end().rfind(char::is_whitespace).map_or(0, |i| i + 1);
                draft.text.truncate(end);
            }
            _ if ctrl => {}
            K::Up => draft.row = (draft.row + rows.len() - 1) % rows.len(),
            K::Down => draft.row = (draft.row + 1) % rows.len(),
            K::Left | K::BackTab => self.at = self.at.saturating_sub(1),
            K::Esc => return Some(Answers { ask_id: set.ask_id.clone(), skipped: Some(true), ..Answers::default() }),
            K::Backspace if writes => {
                draft.text.pop();
            }
            K::Char(' ') if several && !writes => {
                if let Row::Option(i) = rows[draft.row]
                    && !draft.ticked.remove(&i)
                {
                    draft.ticked.insert(i);
                }
            }
            K::Char(c @ '1'..='9') if !writes && (c as usize - '1' as usize) < options => {
                let i = c as usize - '1' as usize;
                draft.row = i;
                if !several {
                    return self.next(set);
                }
                if !draft.ticked.remove(&i) {
                    draft.ticked.insert(i);
                }
            }
            // Any other letter starts the person's own words.
            K::Char(c) if writes || !(c.is_ascii_digit() || c == ' ') => {
                draft.row = options;
                draft.text.push(c);
            }
            K::Enter | K::Tab => return self.next(set),
            _ => {}
        }
        None
    }

    fn next(&mut self, set: &QuestionSet) -> Option<Answers> {
        let q = &set.questions[self.at];
        let given = self.given(q, &self.drafts[self.at]);
        let answers = Answers { ask_id: set.ask_id.clone(), answers: vec![given], ..Answers::default() };
        let only = QuestionSet { questions: vec![q.clone()], ..set.clone() };
        if let Err(why) = validate_answers(&only, &answers, |_| false) {
            self.wrong =
                Some(if self.writes(set) && self.drafts[self.at].text.trim().is_empty() { "Type your answer first".into() } else { line(&why.detail) });
            return None;
        }
        if self.at + 1 < set.questions.len() {
            self.at += 1;
            return None;
        }
        let all = set.questions.iter().zip(&self.drafts).map(|(q, d)| self.given(q, d)).collect();
        Some(Answers { ask_id: set.ask_id.clone(), answers: all, ..Answers::default() })
    }

    fn given(&self, q: &Question, draft: &Draft) -> Given {
        let text = Some(draft.text.trim().to_owned()).filter(|t| !t.is_empty());
        let id = q.id.clone();
        let skipped = Given { id: id.clone(), skipped: Some(true), ..Given::default() };
        let name = |i: &usize| q.options()[*i].id.clone();
        match (&q.spec, rows(q)[draft.row]) {
            (_, Row::Skip) => skipped,
            (Spec::Single { .. }, Row::Option(i)) => Given { id, choices: Some(vec![name(&i)]), ..Given::default() },
            (Spec::Single { .. }, Row::Own) => Given { id, other: text, ..Given::default() },
            (Spec::Multiple { .. }, row) => {
                let mut picked: Vec<String> = draft.ticked.iter().map(name).collect();
                // Enter on a row, with nothing ticked, means that row.
                if let Row::Option(i) = row
                    && picked.is_empty()
                    && text.is_none()
                {
                    picked.push(name(&i));
                }
                Given { id, choices: (!picked.is_empty()).then_some(picked), other: text, ..Given::default() }
            }
            (_, _) if text.is_none() && !q.required => skipped,
            _ => Given { id, value: text, ..Given::default() },
        }
    }
}

/// Every question with its answer in words, for the chat.
pub fn told(set: &QuestionSet, answers: &Answers) -> Vec<(String, String)> {
    if answers.skipped == Some(true) {
        let what = set.title.clone().unwrap_or_else(|| set.questions[0].prompt.clone());
        return vec![(what, "Not now".into())];
    }
    let given = |q: &Question| {
        let a = answers.answers.iter().find(|a| a.id == q.id)?;
        let picked = q.options().iter().filter(|o| a.choices.as_ref().is_some_and(|c| c.contains(&o.id))).map(|o| o.label.clone());
        let words: Vec<String> = picked.chain(a.other.clone()).chain(a.value.clone()).collect();
        (!words.is_empty()).then(|| words.join(", "))
    };
    set.questions.iter().map(|q| (q.prompt.clone(), given(q).unwrap_or_else(|| "Skipped".into()))).collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    pub fn set() -> QuestionSet {
        serde_json::from_value(json!({"v": 1, "askId": "a", "title": "Storage", "questions": [
            {"id": "db", "prompt": "Which database?", "kind": "single", "options": [
                {"id": "pg", "label": "Postgres", "description": "A server of its own"}, {"id": "lite", "label": "SQLite", "recommended": true}]},
            {"id": "for", "prompt": "What is it for?", "kind": "multiple", "max": 2, "options": [
                {"id": "a", "label": "Chats"}, {"id": "b", "label": "Files"}, {"id": "c", "label": "Logs"}]},
            {"id": "n", "prompt": "How many people?", "kind": "number", "min": "1", "required": false}]}))
        .unwrap()
    }
    fn press(card: &mut Card, set: &QuestionSet, keys: &str) -> Option<Answers> {
        let mut out = None;
        for c in keys.chars() {
            let key = match c {
                '\n' => K::Enter,
                '^' => K::Up,
                'v' => K::Down,
                '<' => K::Left,
                c => K::Char(c),
            };
            out = card.key(set, key, false);
        }
        out
    }

    #[test]
    fn every_question_gets_its_answer() {
        let set = set();
        let mut card = Card::new(&set);
        // The recommended one is marked; two of three are ticked; a number is typed.
        let out = press(&mut card, &set, "\n13\n25\n").unwrap();
        validate_answers(&set, &out, |_| false).unwrap();
        let rows = told(&set, &out);
        assert_eq!(rows.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(), ["SQLite", "Chats, Logs", "25"]);
    }

    #[test]
    fn what_is_wrong_is_said_and_the_card_stays() {
        let set = set();
        let mut card = Card::new(&set);
        assert!(press(&mut card, &set, "1123\n").is_none());
        assert!(card.at == 1 && card.wrong.is_some(), "three ticks, two allowed");
        assert!(press(&mut card, &set, "3\n0\n").is_none());
        assert!(card.at == 2 && card.wrong.is_some(), "0 is less than 1");
        card.key(&set, K::Backspace, false);
        let out = press(&mut card, &set, "\n").unwrap();
        assert_eq!(told(&set, &out)[2].1, "Skipped");
        press(&mut card, &set, "<<");
        assert_eq!(card.at, 0);
    }

    #[test]
    fn own_words_and_not_now() {
        let set = set();
        let mut card = Card::new(&set);
        press(&mut card, &set, "Redis 7\n\n");
        let out = press(&mut card, &set, "\n").unwrap();
        assert_eq!(out.answers[0].other.as_deref(), Some("Redis 7"));
        assert_eq!(told(&set, &out)[1].1, "Chats", "enter takes the marked row");
        let out = card.key(&set, K::Esc, false).unwrap();
        validate_answers(&set, &out, |_| false).unwrap();
        assert_eq!(told(&set, &out), [("Storage".to_owned(), "Not now".to_owned())]);
    }
}
