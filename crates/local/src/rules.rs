//! What the host knows that the engine does not: the whole arguments of a call, and the mode of each run.
use adam_plugin::{Decision, HelperAsk, HookResult, HookedCall, Plugin};
use adam_tui_core::{Mode, scope};
use futures::future::BoxFuture;
use serde_json::{Map, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

/// How many calls are kept. Only the ones that wait are looked up.
const KEPT: usize = 64;

#[derive(Default)]
pub struct Rules {
    calls: Mutex<VecDeque<(String, Map<String, Value>)>>,
    modes: Mutex<HashMap<String, Mode>>,
}

impl Rules {
    pub fn started(&self, run: &str, mode: Mode) {
        if let Ok(mut modes) = self.modes.lock() {
            modes.insert(run.into(), mode);
        }
    }

    fn seen(&self, tool: &str, arguments: &Value) {
        if let (Ok(mut calls), Some(arguments)) = (self.calls.lock(), arguments.as_object()) {
            if calls.len() == KEPT {
                calls.pop_front();
            }
            calls.push_back((tool.into(), arguments.clone()));
        }
    }

    /// The whole arguments of the call that `shown` is a cut of. `None` when no call, or more than one, fits.
    pub fn whole(&self, tool: &str, shown: &Map<String, Value>) -> Option<Map<String, Value>> {
        let calls = self.calls.lock().ok()?;
        let mut fits: Vec<_> = calls
            .iter()
            .filter(|(t, a)| t == tool && a.len() == shown.len() && a.iter().all(|(k, v)| shown.get(k).is_some_and(|s| fits(s, v))))
            .map(|(_, a)| a)
            .collect();
        fits.dedup();
        match fits[..] {
            [one] => Some(one.clone()),
            _ => None,
        }
    }
}

/// Whether `shown` is `whole`, or the start of it.
fn fits(shown: &Value, whole: &Value) -> bool {
    match (shown, whole) {
        (Value::String(s), Value::String(w)) => s == w || s.strip_suffix('…').is_some_and(|start| !start.is_empty() && w.starts_with(start)),
        _ => shown == whole,
    }
}

/// Whether something in `shown` was left out.
pub fn is_cut(shown: &Map<String, Value>) -> bool {
    fn cut(v: &Value) -> bool {
        match v {
            Value::String(s) => s.ends_with('…'),
            Value::Array(all) => all.iter().any(cut),
            Value::Object(all) => all.values().any(cut),
            _ => false,
        }
    }
    shown.values().any(cut)
}

/// The rules as a plugin of the engine.
pub struct Host(pub Arc<Rules>);

impl Plugin for Host {
    fn name(&self) -> &str {
        "terminal"
    }

    fn before_tool(&self, call: &mut HookedCall<'_>) -> HookResult {
        self.0.seen(call.tool, call.arguments);
        Ok(Decision::Continue)
    }

    /// Nobody can be asked for a helper. In the mode that changes files by itself, a helper may too.
    fn approves_for_helper<'a>(&'a self, ask: &'a HelperAsk<'a>) -> BoxFuture<'a, bool> {
        let mode = self.0.modes.lock().ok().and_then(|m| m.get(ask.root_run).copied());
        Box::pin(std::future::ready(mode == Some(Mode::Auto) && scope(ask.tool) == "file changes"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_cut_call_is_shown_whole_only_when_it_is_certain() {
        let rules = Rules::default();
        let long = json!({"path": "a", "content": "one two three"});
        rules.seen("write_file", &long);
        rules.seen("write_file", &long);
        let shown = json!({"path": "a", "content": "one t…"});
        let shown = shown.as_object().unwrap();
        assert_eq!(rules.whole("write_file", shown).as_ref(), long.as_object());
        assert!(rules.whole("edit_file", shown).is_none());
        rules.seen("write_file", &json!({"path": "a", "content": "one two four"}));
        assert!(rules.whole("write_file", shown).is_none(), "two calls fit");
        assert!(is_cut(shown) && !is_cut(long.as_object().unwrap()));
    }
}
