//! Every screen is a function of the app and the clock, so a test can draw it and read it.
use crate::app::{App, At, Chat, Flow, Over, Row};
use crate::ask::{self, Card};
use crate::auth::opens;
use crate::pip::{self, Kind, Mood};
use crate::theme::Theme;
use adam_tui_core::{Account, Entry, Login, Mode, QuestionSet, Spec, Step, StepState, Waits, clean, diff, line, shown_by_diff};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

const SPIN: [&str; 4] = ["◐", "◓", "◑", "◒"];
const PIP_W: i32 = 9;
/// Rows of a change, and lines of an answer, that are shown until the person asks for all.
const DIFF_ROWS: usize = 16;
const OUT_ROWS: usize = 6;

fn w(s: &str) -> u16 {
    u16::try_from(s.width()).unwrap_or(u16::MAX)
}

/// `s`, cut to `room` columns with an ellipsis.
fn cut(s: &str, room: usize) -> String {
    if s.width() <= room {
        return s.into();
    }
    let mut out = String::new();
    let mut used = 1;
    for c in s.chars() {
        used += c.width().unwrap_or(0);
        if used > room {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// `s` in lines of at most `n` columns. Marks of the writing (a backtick, two stars) take no room.
fn wrap(s: &str, n: usize) -> Vec<String> {
    let n = n.max(4);
    let size = |s: &str| s.replace('`', "").replace("**", "").width();
    let mut out = vec![];
    for row in s.split('\n') {
        let mut now = String::new();
        for word in row.split(' ') {
            if !now.is_empty() && size(&now) + 1 + size(word) > n {
                out.push(std::mem::take(&mut now));
            } else if !now.is_empty() {
                now.push(' ');
            }
            // A word that is longer than the line is broken.
            for c in word.chars() {
                if size(&now) + c.width().unwrap_or(0) > n {
                    out.push(std::mem::take(&mut now));
                }
                now.push(c);
            }
        }
        out.push(now);
    }
    out
}

fn many(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..1_000_000 => format!("{:.1}k", n as f64 / 1000.0),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

fn ago(then: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    match now.saturating_sub(then) {
        0..60 => "now".into(),
        s @ 60..3600 => format!("{} min", s / 60),
        s @ 3600..86400 => format!("{} h", s / 3600),
        s => format!("{} d", s / 86400),
    }
}

struct Ui<'a> {
    b: &'a mut Buffer,
    app: &'a App,
    t: &'a Theme,
    w: u16,
    h: u16,
}

impl Ui<'_> {
    fn put(&mut self, x: u16, y: u16, s: &str, st: Style) -> u16 {
        if y >= self.h || x >= self.w {
            return x;
        }
        self.b.set_stringn(x, y, s, (self.w - x) as usize, st).0
    }
    fn fg(&self, c: Color) -> Style {
        Style::new().fg(c)
    }
    fn ink(&self) -> Style {
        self.fg(self.t.ink)
    }
    fn dim(&self) -> Style {
        self.fg(self.t.ink2)
    }
    fn acc(&self) -> Style {
        self.fg(self.t.accent)
    }
    fn bold(&self) -> Style {
        self.ink().add_modifier(Modifier::BOLD)
    }
    fn fill(&mut self, r: Rect, c: Color) {
        let r = r.intersection(self.b.area);
        for y in r.top()..r.bottom() {
            for x in r.left()..r.right() {
                let cell = &mut self.b[(x, y)];
                cell.reset();
                cell.set_bg(c).set_fg(self.t.ink);
            }
        }
    }
    fn frame(&mut self, r: Rect, c: Color) {
        if r.width < 2 || r.height < 2 {
            return;
        }
        let st = self.fg(c);
        let (right, bottom) = (r.right() - 1, r.bottom() - 1);
        let bar = "─".repeat(r.width as usize - 2);
        self.put(r.x, r.y, &format!("╭{bar}╮"), st);
        self.put(r.x, bottom, &format!("╰{bar}╯"), st);
        for y in r.y + 1..bottom {
            self.put(r.x, y, "│", st);
            self.put(right, y, "│", st);
        }
    }
    /// Keys on the left of their meaning: the key bright, the meaning quiet.
    fn keys(&mut self, mut x: u16, y: u16, end: u16, keys: &[(&str, &str)]) -> u16 {
        for (key, means) in keys {
            if x + w(key) + 1 + w(means) > end {
                break;
            }
            x = self.put(x, y, key, self.ink());
            x = self.put(x + 1, y, means, self.dim()) + 3;
        }
        x
    }

    /// The rows the words take, and the row and column of the cursor.
    fn typed(&self, room: usize) -> (Vec<String>, usize, usize) {
        let mut rows = vec![String::new()];
        let mut at = (0, 0);
        for (i, c) in self.app.input.char_indices() {
            if i == self.app.cursor {
                at = (rows.len() - 1, rows[rows.len() - 1].width());
            }
            if c == '\n' {
                rows.push(String::new());
                continue;
            }
            if rows[rows.len() - 1].width() + c.width().unwrap_or(0) > room {
                rows.push(String::new());
                if i == self.app.cursor {
                    at = (rows.len() - 1, 0);
                }
            }
            if let Some(row) = rows.last_mut() {
                row.push(c);
            }
        }
        if self.app.cursor == self.app.input.len() {
            at = (rows.len() - 1, rows[rows.len() - 1].width());
        }
        (rows, at.0, at.1)
    }

    fn input(&mut self, r: Rect, hint: &str) {
        self.frame(r, self.t.line2);
        let (x, y) = (r.x + 2, r.y + 1);
        self.put(x, y, "›", self.acc().add_modifier(Modifier::BOLD));
        let on = (self.app.now / 530).is_multiple_of(2);
        let cursor = Style::new().bg(self.t.accent).fg(self.t.on_accent);
        let (rows, row, col) = self.typed(r.width as usize - 7);
        let fits = r.height as usize - 4;
        let skip = (row + 1).saturating_sub(fits);
        if self.app.input.is_empty() {
            self.put(x + 2, y, &cut(hint, r.width as usize - 6), self.dim());
        }
        for (i, text) in rows.iter().skip(skip).take(fits).enumerate() {
            self.put(x + 2, y + i as u16, text, self.ink());
        }
        if on && let Some(cell) = self.b.cell_mut((x + 2 + col as u16, y + (row - skip) as u16)) {
            cell.set_style(cursor);
        }
        let y = r.bottom() - 2;
        let end = r.right() - 2;
        let (mode, means) = match self.app.mode {
            _ if self.app.about().is_some_and(|a| !a.modes) => ("Adam", "asks when it has to"),
            Mode::Build => ("Build", "asks first"),
            Mode::Plan => ("Plan", "changes nothing"),
            Mode::Auto => ("Auto", "changes files, asks before commands"),
        };
        let wide = r.width > 60;
        let mut x = self.put(x, y, mode, self.acc());
        let place = match self.app.login() {
            None => "no login yet".into(),
            Some(l) if l.is_here() => {
                if wide {
                    format!("this computer, {}", name_of(l))
                } else {
                    name_of(l)
                }
            }
            Some(l) => name_of(l),
        };
        // The place and the model matter more than what the mode means.
        let model = self.app.model().map_or(0, |m| w(&m).min(24));
        if wide && x + w(means) + w(&place) + model + 6 <= end {
            x = self.put(x + 1, y, means, self.dim());
        }
        x = self.put(x + 2, y, &cut(&place, (end.saturating_sub(x + 3)) as usize), self.ink());
        let model = match self.app.login().and_then(|l| self.app.places.get(&l.name)) {
            Some(At::Connecting) => "connecting…".into(),
            Some(At::Failed(_)) => "not connected".into(),
            _ => self.app.model().unwrap_or_default(),
        };
        let room = end.saturating_sub(x + 2) as usize;
        if room > 5 {
            let model = cut(&model, room);
            self.put(end - w(&model), y, &model, self.dim());
        }
    }

    fn foot(&mut self, chat: Option<&Chat>) {
        let y = self.h - 1;
        let home = std::env::home_dir().unwrap_or_default().display().to_string();
        let folder = chat.map_or(&self.app.folder, |c| &c.folder).display().to_string();
        let folder = match folder.strip_prefix(&home) {
            Some(rest) if !home.is_empty() => format!("~{rest}"),
            _ => folder,
        };
        if let Some((text, _)) = self.app.notice.as_ref().filter(|n| n.1 > self.app.now) {
            self.put(2, y, &cut(text, self.w as usize - 4), self.acc());
            return;
        }
        let mut end = self.w - 2;
        if self.w >= 80 {
            self.put(end - 15, y, "ctrl+p", self.ink());
            self.put(end - 8, y, "commands", self.dim());
            end -= 18;
        }
        if let Some(log) = chat.map(|c| &c.log).filter(|l| l.tokens > 0) {
            let text = format!("{} tokens", many(log.tokens));
            self.put(end - w(&text), y, &text, self.dim());
            end -= w(&text) + 3;
            if let Some((held, Some(window))) = log.held.filter(|h| h.1.is_some_and(|w| w > 0)) {
                let part = (held * 100 / window).min(100);
                let text = format!("{part}%");
                end -= w(&text);
                self.put(end, y, &text, self.dim());
                let on = (part as u16).div_ceil(10);
                self.put(end - 11, y, &"━".repeat(on as usize), self.ink());
                self.put(end - 11 + on, y, &"━".repeat(10 - on as usize), self.fg(self.t.line));
                end -= 13;
            }
        }
        let here = self.app.login().is_none_or(Login::is_here);
        if !here {
            return;
        }
        let branch = self.app.branch.clone().unwrap_or_default();
        let x = self.put(2, y, &cut(&folder, end.saturating_sub(4) as usize), self.dim());
        if x + 2 + w(&branch) < end {
            self.put(x + 2, y, &branch, self.dim());
        }
    }

    fn lines(&mut self, area: Rect, lines: Vec<L>) {
        // The newest line stays in view; a short chat starts at the top.
        let most = lines.len().saturating_sub(area.height as usize);
        let up = self.app.scroll.min(most);
        for (i, l) in lines.into_iter().skip(most - up).take(area.height as usize).enumerate() {
            let y = area.y + i as u16;
            if let Some(c) = l.bg {
                self.fill(Rect::new(area.x + l.inset, y, area.width.saturating_sub(l.inset), 1), c);
            }
            self.b.set_line(area.x, y, &l.line, area.width);
        }
        if up > 0 {
            let text = format!(" ↓ {up} ");
            self.put(area.right() - w(&text), area.bottom() - 1, &text, Style::new().bg(self.t.surf).fg(self.t.ink2));
        }
    }
}

fn name_of(login: &Login) -> String {
    match login.name.as_str() {
        "none" => "your own model".into(),
        "another" => "Another".into(),
        name => name.into(),
    }
}

struct L {
    line: Line<'static>,
    bg: Option<Color>,
    inset: u16,
}

/// The list of what happened. The rail on its left holds one dot for each saved step.
struct List<'a> {
    t: &'a Theme,
    v: Vec<L>,
    now: u64,
    w: usize,
    all: bool,
}

/// What a step does, in a word, and what it does it to.
fn verb(step: &Step) -> (String, String) {
    let words = |names: &[&str]| names.iter().find_map(|n| step.input.as_ref()?.get(*n)?.as_str().map(line));
    let tool = step.label.split([' ', ':', '(']).next().unwrap_or_default();
    let path = || words(&["path", "file", "file_path"]);
    let rest = match step.icon.as_deref() {
        _ if step.helper => return ("Helper".into(), words(&["description", "task", "prompt"]).unwrap_or_else(|| step.label.clone())),
        Some("read" | "file") => ("Read", path()),
        Some("edit") => ("Change", path()),
        Some("delete") => ("Delete", path()),
        Some("move") => ("Move", path()),
        Some("search") => ("Search", words(&["pattern", "query", "glob", "path"])),
        Some("execute" | "test") => ("Run", words(&["command"])),
        Some("fetch" | "web") => ("Fetch", words(&["url", "query"])),
        Some("git") => ("Git", words(&["command"])),
        Some("think") if step.label == "Ask you" => ("Ask", None),
        Some("think") => ("Plan", None),
        _ => match tool {
            "read_file" | "read_files" => ("Read", path()),
            "write_file" => ("Write", path()),
            "edit_file" | "apply_patch" => ("Change", path()),
            "list_files" | "find_files" | "search_files" => ("Search", words(&["pattern", "query", "glob", "path"])),
            "run_command" | "run" => ("Run", words(&["command"])),
            _ => ("Use", None),
        },
    };
    (rest.0.into(), rest.1.unwrap_or_else(|| step.label.clone()))
}

impl List<'_> {
    fn s(&self, c: Color, x: impl Into<String>) -> Span<'static> {
        Span::styled(x.into(), Style::new().fg(c))
    }
    fn strong(&self, x: impl Into<String>) -> Span<'static> {
        Span::styled(x.into(), Style::new().fg(self.t.ink).add_modifier(Modifier::BOLD))
    }
    fn push(&mut self, v: Vec<Span<'static>>) {
        self.v.push(L { line: Line::from(v), bg: None, inset: 0 });
    }
    fn gap(&mut self) {
        if self.v.last().is_some_and(|l| !l.line.spans.is_empty()) {
            self.push(vec![]);
        }
    }
    fn you(&mut self, text: &str) {
        self.gap();
        for (i, row) in wrap(text, self.w.saturating_sub(6)).into_iter().enumerate() {
            let mark = self.s(self.t.accent, if i == 0 { " › " } else { "   " });
            let words = self.strong(row);
            self.push(vec![mark, words]);
            if let Some(l) = self.v.last_mut() {
                l.bg = Some(self.t.surf);
            }
        }
        self.gap();
    }
    fn say(&mut self, text: &str) {
        self.gap();
        let room = self.w.saturating_sub(5);
        let mut code = false;
        for row in clean(text).trim().split('\n') {
            if row.trim_start().starts_with("```") {
                code = !code;
                continue;
            }
            if code {
                for part in wrap_code(row, room.saturating_sub(2)) {
                    let words = self.s(self.t.ink, format!(" {part}"));
                    self.push(vec![Span::raw("   "), words]);
                    if let Some(l) = self.v.last_mut() {
                        (l.bg, l.inset) = (Some(self.t.surf), 3);
                    }
                }
                continue;
            }
            let head = row.trim_start_matches('#');
            let title = head.len() < row.len() && head.starts_with(' ');
            let (mut tick, mut bold) = (false, title);
            for part in wrap(if title { head.trim() } else { row }, room.min(88)) {
                let mut spans = vec![Span::raw("   ")];
                for (i, piece) in part.split('`').enumerate() {
                    if i > 0 {
                        tick = !tick;
                    }
                    if tick {
                        spans.push(self.s(self.t.accent, piece));
                        continue;
                    }
                    for (j, words) in piece.split("**").enumerate() {
                        if j > 0 {
                            bold = !bold;
                        }
                        spans.push(if bold { self.strong(words) } else { self.s(self.t.ink, words) });
                    }
                }
                self.push(spans);
            }
        }
        self.gap();
    }
    fn rail(&mut self, c: Color, text: String) {
        let (rail, words) = (self.s(self.t.line, " │ "), self.s(c, text));
        self.push(vec![rail, words]);
    }
    fn step(&mut self, step: &Step, inside: usize) {
        let (dot, c) = match step.state {
            StepState::Done => ("●", self.t.accent),
            StepState::Running => (SPIN[(self.now / 120) as usize % 4], self.t.ink),
            StepState::Waiting => ("?", self.t.warn),
            StepState::Failed => ("×", self.t.warn),
            StepState::Stopped => ("○", self.t.line2),
        };
        let (verb, rest) = verb(step);
        let note = match (&step.detail, step.state) {
            (Some(d), StepState::Stopped) => format!("  {}", line(d)),
            _ if inside > 0 => format!("  {inside} step{}", if inside == 1 { "" } else { "s" }),
            _ => String::new(),
        };
        let told = rest.clone();
        let rest = cut(&rest, self.w.saturating_sub(13 + note.width()));
        let told = (told == rest).then_some(told);
        let spans = vec![self.s(c, format!(" {dot} ")), self.strong(format!("{verb:<8} ")), self.s(self.t.ink2, rest), self.s(self.t.line2, note)];
        self.push(spans);
        let waits = step.state == StepState::Waiting;
        let empty = serde_json::Map::new();
        let input = step.input.as_ref().unwrap_or(&empty);
        if step.state != StepState::Stopped || self.all {
            self.change(input, waits);
        }
        if waits {
            self.whole(input, told.as_deref());
        }
        let shown = self.all || matches!(verb.as_str(), "Run") || step.state == StepState::Failed;
        if let Some(out) = step.output.as_ref().filter(|o| shown && !o.trim().is_empty()) {
            let c = if step.state == StepState::Failed { self.t.warn } else { self.t.ink2 };
            let out = clean(out);
            let rows: Vec<String> = answered(&out).trim_end().split('\n').map(str::to_owned).collect();
            let skip = if self.all { 0 } else { rows.len().saturating_sub(OUT_ROWS) };
            // A line that says one line is missing takes the place of that line.
            let skip = if skip == 1 { 0 } else { skip };
            if skip > 0 {
                self.rail(self.t.line2, format!("         … {skip} more lines, ctrl+e shows all"));
            }
            for row in &rows[skip..] {
                self.rail(c, format!("         {}", cut(row, self.w.saturating_sub(13))));
            }
        }
    }
    fn change(&mut self, input: &serde_json::Map<String, serde_json::Value>, waits: bool) {
        let rows = diff(input);
        // The person says yes to all of it, so all of it is there to scroll through.
        let most = if self.all || waits || rows.len() == DIFF_ROWS + 1 { rows.len() } else { DIFF_ROWS };
        for (sign, text) in rows.iter().take(most) {
            let (bg, c, shown) = match sign {
                '+' => (Some(self.t.add), self.t.accent, "+"),
                '-' => (Some(self.t.del), self.t.del_ink, "−"),
                _ => (None, self.t.ink2, " "),
            };
            for (i, part) in wrap_code(text, self.w.saturating_sub(8)).into_iter().enumerate() {
                let spans = vec![
                    self.s(self.t.line, " │ "),
                    self.s(c, format!(" {} ", if i == 0 { shown } else { " " })),
                    self.s(if bg.is_some() { self.t.ink } else { self.t.ink2 }, part),
                ];
                self.v.push(L { line: Line::from(spans), bg, inset: 3 });
            }
        }
        if rows.len() > most {
            self.rail(self.t.line2, format!("   … {} more lines, ctrl+e shows all", rows.len() - most));
        }
    }
    /// Everything a call would run with that the change above does not show.
    fn whole(&mut self, input: &serde_json::Map<String, serde_json::Value>, told: Option<&str>) {
        let shown = shown_by_diff(input);
        for (name, value) in input {
            if shown.contains(&name.as_str()) {
                continue;
            }
            let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
            if told == Some(&text) {
                continue;
            }
            let room = self.w.saturating_sub(16);
            for (i, row) in clean(&text).split('\n').flat_map(|r| wrap_code(r, room)).enumerate() {
                let name = if i == 0 { cut(name, 9) } else { String::new() };
                let spans = vec![self.s(self.t.line, " │ "), self.s(self.t.line2, format!("{name:<9} ")), self.s(self.t.ink, row)];
                self.push(spans);
            }
        }
    }
    fn thought(&mut self, text: &str, now: bool) {
        let text = clean(text);
        let room = self.w.saturating_sub(6);
        let rows = if self.all || now { wrap(text.trim(), room) } else { vec![cut(&line(&text), room)] };
        let skip = if now && !self.all { rows.len().saturating_sub(3) } else { 0 };
        for row in &rows[skip..] {
            self.push(vec![Span::raw("   "), Span::styled(row.clone(), Style::new().fg(self.t.line2).add_modifier(Modifier::ITALIC))]);
        }
    }
    fn chat(&mut self, chat: &Chat) {
        let log = &chat.log;
        let steps: Vec<&Step> = log.steps().collect();
        let inside = |id: &str| steps.iter().filter(|s| under(&steps, s, id)).count();
        for (i, entry) in log.entries.iter().enumerate() {
            match entry {
                Entry::You(text) => self.you(text),
                Entry::Said { text, .. } => self.say(text),
                Entry::Thought { text, .. } => self.thought(text, i + 1 == log.entries.len() && log.waits == Waits::Adam),
                // How the engine talks to itself. It only matters when it fails.
                Entry::Step(step) if step.state != StepState::Failed && ["Load a group of tools", "Read subagent report"].contains(&step.label.as_str()) => {}
                // The card shows the questions. A set that Adam got wrong is its own business: it asks again.
                Entry::Step(step) if step.label == "Ask you" && !self.all => {}
                Entry::Asked(rows) => {
                    for (q, a) in rows {
                        let (mark, q) = (self.s(self.t.accent, " ? "), cut(&line(q), self.w.saturating_sub(6)));
                        let q = self.s(self.t.ink2, q);
                        self.push(vec![mark, q]);
                        for (i, row) in wrap(a, self.w.saturating_sub(8)).into_iter().enumerate() {
                            let mark = self.s(self.t.accent, if i == 0 { "   › " } else { "     " });
                            let row = self.strong(row);
                            self.push(vec![mark, row]);
                        }
                    }
                }
                Entry::Step(step) if step.parent.is_none() || step.state == StepState::Waiting => {
                    self.step(step, if step.helper { inside(&step.id) } else { 0 })
                }
                Entry::Step(_) => {}
                Entry::Note { text, bad } => {
                    self.gap();
                    let c = if *bad { self.t.warn } else { self.t.line2 };
                    for (i, row) in wrap(text, self.w.saturating_sub(6)).into_iter().enumerate() {
                        let mark = self.s(
                            c,
                            match (i, bad) {
                                (0, true) => " × ",
                                (0, false) => " ○ ",
                                _ => "   ",
                            },
                        );
                        let words = self.s(self.t.ink2, row);
                        self.push(vec![mark, words]);
                    }
                }
            }
        }
    }
}

/// Whether `step` belongs to the work of the helper `id`, at any depth.
fn under(steps: &[&Step], step: &Step, id: &str) -> bool {
    let mut at = step.parent.as_deref();
    for _ in 0..8 {
        match at {
            Some(parent) if parent == id => return true,
            Some(parent) => at = steps.iter().find(|s| s.id == parent).and_then(|s| s.parent.as_deref()),
            None => return false,
        }
    }
    false
}

/// `s` in pieces of at most `n` columns, its spaces kept.
fn wrap_code(s: &str, n: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut used = 0;
    for c in s.chars() {
        let size = c.width().unwrap_or(0);
        if used + size > n.max(4) {
            out.push(String::new());
            used = 0;
        }
        if let Some(row) = out.last_mut() {
            row.push(c);
        }
        used += size;
    }
    out
}

/// What a command wrote, without the frame the engine puts around it for the model. A code other than 0 stays.
fn answered(out: &str) -> String {
    let Some((head, rest)) = out.split_once("--- output ---\n").filter(|(head, _)| head.starts_with("$ ")) else { return out.into() };
    let code = head.lines().find(|l| l.starts_with("exit code ") && *l != "exit code 0");
    let rest = rest.trim_end().strip_suffix("(the command changed files here, and this workspace does not undo them: they stay)").unwrap_or(rest);
    code.map_or_else(|| rest.into(), |code| format!("{code}\n{rest}"))
}

/// What Adam does right now, and the face that goes with it.
fn phase(app: &App, chat: &Chat) -> (String, Mood) {
    let side = if (app.now / 420).is_multiple_of(2) { Mood::Left } else { Mood::Right };
    if chat.log.lost {
        let at = app.logins.get(&chat.login).map_or_else(|| chat.login.clone(), name_of);
        return (format!("The line to {at} broke. Adam goes on there. Trying again…"), Mood::Oops);
    }
    match &chat.log.waits {
        Waits::Yes(_) => (String::new(), Mood::Ask),
        Waits::Asks(_) => (String::new(), Mood::Ask),
        Waits::Words => ("Adam asks you something.".into(), Mood::Ask),
        Waits::You => match chat.log.ended {
            Some(true) => {
                let n = chat.log.steps().filter(|s| s.state == StepState::Done).count();
                (
                    match n {
                        0 => "Done.".into(),
                        1 => "Done. 1 step saved.".into(),
                        n => format!("Done. {n} steps saved."),
                    },
                    Mood::Happy,
                )
            }
            Some(false) => ("That did not work.".into(), Mood::Oops),
            None => (String::new(), Mood::Idle),
        },
        Waits::Adam => {
            if matches!(app.places.get(&chat.login), Some(At::Connecting)) {
                return ("Connecting".into(), Mood::Up);
            }
            let helpers = chat.log.steps().filter(|s| s.helper && s.state == StepState::Running).count();
            if helpers > 0 {
                return (format!("{helpers} helper{} at work. You can keep typing.", if helpers == 1 { "" } else { "s" }), side);
            }
            match chat.log.entries.last() {
                Some(Entry::Said { .. }) => ("Writing".into(), Mood::Right),
                Some(Entry::Step(s)) if s.state == StepState::Running => {
                    let (verb, rest) = verb(s);
                    let doing = match verb.as_str() {
                        "Read" => "Reading",
                        "Change" => "Changing",
                        "Write" => "Writing",
                        "Search" => "Searching",
                        "Run" => "Running",
                        "Fetch" => "Fetching",
                        _ => "Working on",
                    };
                    (format!("{doing} {rest}"), side)
                }
                _ => ("Thinking".into(), Mood::Up),
            }
        }
    }
}

const NAMES: [(Kind, &str); 3] = [(Kind::Gala, "Gala"), (Kind::Fuji, "Fuji"), (Kind::Russet, "Russet")];
const CARDS: u16 = 12;

/// Helpers at work, each an apple of its own.
fn cards(u: &mut Ui, y: u16, chat: &Chat) {
    let steps: Vec<&Step> = chat.log.steps().collect();
    let helpers: Vec<(usize, &&Step)> = steps.iter().filter(|s| s.helper).enumerate().filter(|(_, s)| s.state == StepState::Running).take(3).collect();
    let wide = (u.w - 8) / 3;
    for (i, (n, helper)) in helpers.iter().enumerate() {
        let x = 2 + i as u16 * (wide + 2);
        let room = wide as usize - 5;
        u.frame(Rect::new(x, y + 2, wide, 9), u.t.line);
        let mood = [Mood::Left, Mood::Right, Mood::Blink, Mood::Right][((u.app.now / 900) as usize + i * 2) % 4];
        let hop = i32::from((u.app.now / 260 + i as u64).is_multiple_of(4));
        let (kind, name) = NAMES[n % 3];
        pip::small(u.b, i32::from(x) + 2, (i32::from(y) - 1) * 2 + 1 - hop, mood, kind, u.t);
        let end = u.put(x + 2, y + 3, name, u.bold());
        u.put(end + 1, y + 3, &cut(&verb(helper).1, (x + wide).saturating_sub(end + 3) as usize), u.dim());
        let inner: Vec<&&Step> = steps.iter().filter(|s| under(&steps, s, &helper.id)).collect();
        for (j, step) in inner.iter().skip(inner.len().saturating_sub(3)).enumerate() {
            let (dot, c) = if step.state == StepState::Running { (SPIN[(u.app.now / 120) as usize % 4], u.t.ink) } else { ("●", u.t.accent) };
            let (verb, rest) = verb(step);
            u.put(x + 2, y + 5 + j as u16, dot, u.fg(c));
            u.put(x + 4, y + 5 + j as u16, &cut(&format!("{verb:<7} {rest}"), room), u.dim());
        }
        let saved = inner.iter().filter(|s| s.state == StepState::Done).count();
        let end = u.put(x + 2, y + 9, &"●".repeat(saved.min(room.saturating_sub(12))), u.acc());
        u.put(end + 1, y + 9, &format!("{saved} saved"), u.dim());
    }
}

fn card(u: &mut Ui, r: Rect, chat: &Chat) {
    let Waits::Yes(ask) = &chat.log.waits else { return };
    u.frame(r, u.t.warn);
    let input = ask.arguments.as_ref();
    let path = input.and_then(|i| i.get("path")?.as_str()).map(line);
    let question = match (adam_tui_core::scope(&ask.tool), path) {
        ("commands", _) => "May I run this command?".to_owned(),
        ("file changes", Some(path)) => format!("May I change {path}?"),
        // What a server says here is often the same for every tool.
        _ => format!("May I use {}?", line(&ask.tool)),
    };
    let end = u.put(r.x + 2, r.y + 1, &cut(&question, r.width as usize - 4), u.bold());
    if ask.cut {
        u.put(end + 2, r.y + 1, &cut("Not all of it is shown.", r.right().saturating_sub(end + 4) as usize), u.fg(u.t.warn));
    }
    let answers = u.app.answers();
    let flat = is_flat(u.w, &answers);
    let (mut x, y) = (r.x + 2, r.y + 3);
    for (i, (key, text)) in answers.iter().enumerate() {
        let st =
            if i == u.app.choice { Style::new().bg(u.t.accent).fg(u.t.on_accent).add_modifier(Modifier::BOLD) } else { Style::new().bg(u.t.surf).fg(u.t.ink) };
        let (px, py) = if flat { (x, y) } else { (r.x + 2, y + i as u16) };
        x = u.put(px, py, &cut(&format!(" {key}  {text} "), r.width as usize - 4), st) + 2;
    }
}

/// The rows of a question, and the one that is marked.
fn question(u: &Ui, set: &QuestionSet, card: &Card, room: usize) -> (Vec<Line<'static>>, usize) {
    let (q, draft) = (&set.questions[card.at], &card.drafts[card.at]);
    let (ink, dim, mark) = (u.ink(), u.dim(), Style::new().bg(u.t.accent).fg(u.t.on_accent).add_modifier(Modifier::BOLD));
    let mut out: Vec<Line> = vec![];
    let words = |out: &mut Vec<Line>, text: &str, pad: usize, st: Style| {
        for row in wrap(clean(text).trim(), room.saturating_sub(pad).min(88)) {
            out.push(Line::styled(format!("{:pad$}{}", "", row.replace("**", "").replace('`', "")), st));
        }
    };
    if card.at == 0
        && let Some(intro) = &set.intro
    {
        words(&mut out, intro, 0, dim);
    }
    words(&mut out, &q.prompt, 0, u.bold());
    if let Some(about) = &q.description {
        words(&mut out, about, 0, dim);
    }
    out.push(Line::default());
    let several = matches!(q.spec, Spec::Multiple { .. });
    let mut marked = 0;
    for (i, row) in ask::rows(q).into_iter().enumerate() {
        let on = i == draft.row;
        if on {
            marked = out.len();
        }
        match row {
            ask::Row::Option(n) => {
                let o = &q.options()[n];
                let sign = match (several, draft.ticked.contains(&n)) {
                    (true, true) => "☑ ",
                    (true, false) => "☐ ",
                    _ => "",
                };
                let key = if n < 9 { (n + 1).to_string() } else { " ".into() };
                let liked = if o.recommended { " ★" } else { "" };
                for (j, part) in wrap(&line(&o.label), room.saturating_sub(9)).into_iter().enumerate() {
                    let text = if j == 0 { format!(" {key}  {sign}{part}{liked} ") } else { format!("    {part} ") };
                    out.push(Line::from(Span::styled(text, if on { mark } else { ink })));
                }
                if let Some(about) = &o.description {
                    words(&mut out, about, 4, dim);
                }
                for row in o.code.iter().flat_map(|c| c.lines()) {
                    out.push(Line::styled(format!("    {}", cut(&clean(row).replace('\t', "  "), room - 4)), u.acc()));
                }
            }
            ask::Row::Skip => out.push(Line::from(Span::styled(" –  Skip this one ", if on { mark } else { dim }))),
            ask::Row::Own => {
                let hint = match &q.spec {
                    Spec::Number { unit, .. } => unit.as_ref().map_or("A number".into(), |u| format!("A number, in {}", line(u))),
                    Spec::Date { .. } => "A day, such as 2027-01-31".into(),
                    Spec::Text { .. } => "Your answer".into(),
                    _ => "Something else".into(),
                };
                let optional = if q.options().is_empty() && !q.required { ", or nothing to skip" } else { "" };
                let pen = if on { u.acc().add_modifier(Modifier::BOLD) } else { dim };
                if draft.text.is_empty() {
                    out.push(Line::from(vec![Span::styled(" ›  ", pen), Span::styled(format!("{hint}{optional}"), dim)]));
                    continue;
                }
                let rows = wrap_code_lines(&draft.text, room.saturating_sub(6));
                let last = rows.len() - 1;
                for (j, part) in rows.into_iter().enumerate() {
                    let mut spans = vec![Span::styled(if j == 0 { " ›  " } else { "    " }, pen), Span::styled(part, ink)];
                    if on && j == last {
                        spans.push(Span::styled(" ", mark));
                        marked = out.len();
                    }
                    out.push(Line::from(spans));
                }
            }
        }
    }
    (out, marked)
}

fn wrap_code_lines(text: &str, room: usize) -> Vec<String> {
    text.split('\n').flat_map(|row| wrap_code(row, room)).collect()
}

fn questions(u: &mut Ui, r: Rect, set: &QuestionSet, card: &Card) {
    u.frame(r, u.t.warn);
    let mut head = set.title.as_deref().map(line).unwrap_or_default();
    if set.questions.len() > 1 {
        head += &format!("{}{}/{}", if head.is_empty() { "" } else { "  " }, card.at + 1, set.questions.len());
    }
    if !head.is_empty() {
        u.put(r.x + 2, r.y, &cut(&format!(" {head} "), r.width as usize - 4), u.fg(u.t.warn));
    }
    let (rows, marked) = question(u, set, card, r.width as usize - 4);
    let fits = r.height as usize - 2;
    // The marked row stays in sight, with what belongs to it.
    let skip = (marked + 3).saturating_sub(fits).min(rows.len().saturating_sub(fits));
    let more = rows.len() > skip + fits;
    u.lines(Rect::new(r.x + 2, r.y + 1, r.width - 4, fits as u16), rows.into_iter().skip(skip).take(fits).map(|line| L { line, bg: None, inset: 0 }).collect());
    if skip > 0 {
        u.put(r.right() - 3, r.y, "↑", u.dim());
    }
    if more {
        u.put(r.right() - 3, r.bottom() - 1, "↓", u.dim());
    }
    if let Some(wrong) = &card.wrong {
        u.put(r.x + 2, r.bottom() - 1, &cut(&format!(" {wrong} "), r.width as usize - 6), u.fg(u.t.warn).add_modifier(Modifier::BOLD));
    }
}

fn is_flat(width: u16, answers: &[(char, String)]) -> bool {
    answers.iter().map(|a| w(&a.1) + 7).sum::<u16>() + 6 < width
}

/// Makes what is behind a list quiet.
fn quiet(u: &mut Ui) {
    for y in 0..u.h {
        for x in 0..u.w {
            let cell = &mut u.b[(x, y)];
            if !["▀", "▄", "█"].contains(&cell.symbol()) {
                cell.set_fg(u.t.line2);
                cell.set_bg(u.t.bg);
            }
        }
    }
}

/// Lists that grow up from the words the person types.
fn above(u: &mut Ui, anchor: u16, home: bool) {
    let rows: Vec<(String, String, String)> = match u.app.over {
        Over::Commands => u.app.commands().iter().map(|c| (c.0.into(), c.1.into(), c.2.into())).collect(),
        _ => u.app.found_files().into_iter().map(|f| (f.clone(), String::new(), String::new())).collect(),
    };
    let n = (rows.len().max(1) as u16).min(anchor.saturating_sub(2));
    let wide = (u.w - 4).min(if home { 72 } else { u.w });
    let (x, y) = ((u.w - wide) / 2, anchor.saturating_sub(n + 2));
    u.fill(Rect::new(x, y, wide, n + 2), u.t.bg);
    u.frame(Rect::new(x, y, wide, n + 2), u.t.line2);
    if rows.is_empty() {
        u.put(x + 2, y + 1, "No command with that name", u.dim());
    }
    for (i, (name, means, key)) in rows.iter().take(n as usize).enumerate() {
        let y = y + 1 + i as u16;
        let on = i == u.app.sel.min(rows.len() - 1);
        if on {
            u.fill(Rect::new(x + 1, y, wide - 2, 1), u.t.accent);
        }
        let (a, b) = if on { (u.fg(u.t.on_accent).add_modifier(Modifier::BOLD), u.fg(u.t.on_accent)) } else { (u.ink(), u.dim()) };
        u.put(x + 2, y, &cut(name, wide as usize - 4), a);
        if !means.is_empty() {
            u.put(x + 13, y, &cut(means, (wide as usize).saturating_sub(17 + key.width())), b);
            u.put(x + wide - 2 - w(key), y, key, b);
        }
    }
}

type Shown = (&'static str, String, String, String);

fn rows(u: &Ui) -> (&'static str, Vec<Shown>) {
    let app = u.app;
    match app.over {
        Over::Chats => {
            let row = |c: &&Chat| {
                let (mark, state) = match (&c.log.waits, c.log.ended) {
                    (Waits::Yes(_) | Waits::Words | Waits::Asks(_), _) => ("?", "waits for you"),
                    (Waits::Adam, _) if c.live => (SPIN[(app.now / 120) as usize % 4], "at work"),
                    (Waits::Adam, _) => ("z", "asleep, its steps are saved"),
                    (_, Some(false)) => ("×", "did not work"),
                    _ => ("●", "done"),
                };
                let at = app.logins.get(&c.login).map_or_else(|| c.login.clone(), name_of);
                (mark, c.title.clone(), format!("{state}, {at}"), ago(c.updated))
            };
            ("Your chats", app.shown_chats().iter().map(row).collect())
        }
        Over::Models => {
            let now = app.model();
            let row = |m: &adam_tui_core::Model| {
                (if Some(&m.id) == now.as_ref() { "●" } else { " " }, m.id.clone(), String::new(), m.window.map(many).unwrap_or_default())
            };
            ("Who answers", app.about().map(|a| a.models.iter().map(row).collect()).unwrap_or_default())
        }
        _ => {
            let row = |r: Row| match r {
                Row::Saved(l) => {
                    let on = app.logins.current.as_deref() == Some(&l.name);
                    let state = match app.places.get(&l.name) {
                        Some(At::Failed(why)) => cut(why, 30),
                        Some(At::Connecting) => "connecting…".into(),
                        Some(At::Ready(_)) => "ready".into(),
                        None => String::new(),
                    };
                    (if on { "●" } else { " " }, name_of(&l), format!("{}, {}", opens(&l), l.host()), state)
                }
                Row::Another => ("+", "Another".into(), "sign in with your browser".into(), String::new()),
                Row::Own => ("+", "Your own model".into(), "no account, on this computer".into(), String::new()),
                Row::Server => ("+", "Another server".into(), "an Adam or a model server".into(), String::new()),
            };
            ("Your logins", app.rows().into_iter().map(row).collect())
        }
    }
}

/// Lists in the middle of the screen.
fn middle(u: &mut Ui) {
    let (title, rows) = rows(u);
    let wide = 92.min(u.w - 4);
    let n = (rows.len().max(1) as u16).min(u.h.saturating_sub(8));
    let high = n + 6;
    let (x, y) = ((u.w - wide) / 2, (u.h.saturating_sub(high)) / 2);
    quiet(u);
    u.fill(Rect::new(x, y, wide, high), u.t.bg);
    u.frame(Rect::new(x, y, wide, high), u.t.line2);
    u.put(x + 2, y + 1, title, u.bold());
    if rows.is_empty() {
        u.put(x + 2, y + 3, "Nothing here yet.", u.dim());
    }
    let sel = u.app.sel.min(rows.len().saturating_sub(1));
    let skip = (sel + 1).saturating_sub(n as usize);
    let (first, last) = if wide >= 70 {
        (
            match u.app.over {
                Over::Chats => 40,
                Over::Models => 50,
                _ => 18,
            },
            8,
        )
    } else {
        (wide as usize - 8, 0)
    };
    for (i, (mark, name, about, end)) in rows.iter().enumerate().skip(skip).take(n as usize) {
        let y = y + 3 + (i - skip) as u16;
        let on = i == sel;
        if on {
            u.fill(Rect::new(x + 1, y, wide - 2, 1), u.t.accent);
        }
        let ink = |c: Style| if on { c.fg(u.t.on_accent) } else { c };
        let dot = match *mark {
            "?" | "×" => u.fg(u.t.warn),
            "●" | "+" => u.acc(),
            _ => u.dim(),
        };
        let (dot, strong, soft) = (ink(dot), ink(u.ink()), ink(u.dim()));
        u.put(x + 2, y, mark, dot);
        u.put(x + 4, y, &cut(name, first), strong);
        if last > 0 {
            let right = w(end);
            u.put(x + 6 + first as u16, y, &cut(about, (wide as usize).saturating_sub(first + 10 + right as usize)), soft);
            u.put(x + wide - 2 - right, y, end, soft);
        }
    }
    let keys: &[(&str, &str)] = match u.app.over {
        Over::Chats => &[("enter", "open"), ("ctrl+d", "delete"), ("esc", "back")],
        Over::Models => &[("enter", "choose"), ("esc", "back")],
        _ => &[("enter", "use"), ("ctrl+r", "sign in again"), ("ctrl+d", "sign out"), ("esc", "back")],
    };
    u.keys(x + 2, y + high - 2, x + wide - 1, keys);
}

/// Signing in, step by step.
fn flow(u: &mut Ui, flow: &Flow, field: &str, wrong: Option<&str>) {
    let wide = 76.min(u.w - 4);
    let high = 11;
    let (x, y) = ((u.w - wide) / 2, (u.h.saturating_sub(high)) / 2);
    let room = wide as usize - 4;
    quiet(u);
    u.fill(Rect::new(x, y, wide, high), u.t.bg);
    u.frame(Rect::new(x, y, wide, high), u.t.line2);
    let spin = SPIN[(u.app.now / 120) as usize % 4];
    let mut typing = None;
    let title = match flow {
        Flow::Address { own: true } => {
            typing = Some((field.to_owned(), crate::auth::OWN));
            "Where does your model answer?".to_owned()
        }
        Flow::Address { own: false } => {
            typing = Some((field.to_owned(), "https://adam.example.com"));
            "What is the address of the server?".into()
        }
        Flow::Key(login) => {
            typing = Some(("•".repeat(field.chars().count().min(room - 6)), "Nothing, if it wants none"));
            format!("The token or key for {}", login.host())
        }
        Flow::Looking { .. } => format!("{spin} Asking the server what it is"),
        Flow::Checking => format!("{spin} Trying the key"),
        Flow::Browser { login, .. } => format!("Sign in to {}", name_of(login)),
    };
    u.put(x + 2, y + 1, &cut(&title, room), u.bold());
    if let Some((shown, hint)) = typing {
        let end = u.put(x + 2, y + 3, "› ", u.acc());
        if shown.is_empty() {
            u.put(end, y + 3, hint, u.dim());
        }
        // The end of a long address stays in view.
        let skip = shown.chars().count().saturating_sub(room - 5);
        let end = u.put(end, y + 3, &shown.chars().skip(skip).collect::<String>(), u.ink());
        if (u.app.now / 530).is_multiple_of(2)
            && let Some(cell) = u.b.cell_mut((end, y + 3))
        {
            cell.set_style(Style::new().bg(u.t.accent).fg(u.t.on_accent));
        }
    }
    if let Flow::Browser { login, code } = flow {
        match code {
            Some(code) => {
                u.put(x + 2, y + 2, "Your browser opens this page. Check that it shows the same code.", u.dim());
                u.put(x + 2, y + 3, &cut(&code.page, room), u.ink());
                u.put(x + 2, y + 5, &code.code, u.acc().add_modifier(Modifier::BOLD));
                u.put(x + 2, y + 7, &format!("{spin} Waiting for your yes"), u.dim());
            }
            None if wrong.is_none() => {
                let at = if let Account::Browser { issuer, .. } = &login.account { issuer.trim_start_matches("https://") } else { "" };
                u.put(x + 2, y + 3, &cut(&format!("{spin} Asking {at} for a code"), room), u.dim());
            }
            None => {}
        }
    }
    if let Some(wrong) = wrong {
        for (i, row) in wrap(wrong, room).into_iter().take(3).enumerate() {
            u.put(x + 2, y + 5 + i as u16, &row, u.fg(u.t.warn));
        }
    }
    let keys = [("enter", "go on"), ("esc", "back")];
    let typing = matches!(flow, Flow::Address { .. } | Flow::Key(_)) || wrong.is_some();
    u.keys(x + 2, y + high - 2, x + wide - 1, if typing { &keys } else { &keys[1..] });
}

fn overlays(u: &mut Ui, anchor: u16, home: bool) {
    match &u.app.over {
        Over::None => {}
        Over::Commands | Over::Files => above(u, anchor, home),
        Over::Flow { flow: step, field, wrong } => flow(u, step, field, wrong.as_deref()),
        _ => middle(u),
    }
}

fn home(u: &mut Ui) {
    let app = u.app;
    let wide = 72.min(u.w - 4);
    let x = (u.w - wide) / 2;
    let roomy = u.w >= 64 && u.h >= 24;
    let apple = u.h >= 20;
    let (rows, ..) = u.typed(wide as usize - 7);
    let high = (rows.len() as u16).clamp(1, 8) + 4;
    let mut y = if roomy { u.h.saturating_sub(20) / 2 } else { 1 };
    let mood = match app.now % 5200 {
        _ if !app.input.is_empty() => Mood::Up,
        0..160 | 3700..3860 => Mood::Blink,
        2600..3100 => Mood::Left,
        3100..3700 => Mood::Right,
        _ => Mood::Idle,
    };
    if roomy {
        let gx = (u.w - (19 + pip::WORD_W)) / 2;
        let hop = i32::from((4500..4700).contains(&(app.now % 5200)));
        pip::big(u.b, i32::from(gx), i32::from(y) * 2 - hop, mood, Kind::Lime, u.t);
        pip::word(u.b, gx + 19, y + 2, u.t);
        y += 8;
    } else if apple {
        pip::big(u.b, (i32::from(u.w) - 16) / 2, i32::from(y) * 2, mood, Kind::Lime, u.t);
        y += 8;
    }
    let failed = app.login().and_then(|l| app.places.get(&l.name)).and_then(|p| if let At::Failed(why) = p { Some(why.clone()) } else { None });
    let (text, st) = match (&failed, app.login()) {
        (Some(why), _) => (why.clone(), u.fg(u.t.warn)),
        (None, Some(l)) if !l.is_here() => (format!("Adam works on {}. Close this, and it goes on.", name_of(l)), u.dim()),
        _ => ("Every step is saved. Close the lid, come back, carry on.".into(), u.dim()),
    };
    if app.over != Over::Commands {
        let text = cut(&text, u.w as usize - 4);
        u.put((u.w - w(&text)) / 2, y, &text, st);
    }
    y += 2;
    let high = high.min(u.h.saturating_sub(y + 2)).max(5);
    u.input(Rect::new(x, y, wide, high), "What shall we build?");
    u.keys(x + 2, y + high + 1, x + wide, &[("/", "commands"), ("@", "files"), ("tab", "mode"), ("ctrl+s", "logins")]);
    u.foot(None);
    overlays(u, y, true);
}

fn chat(u: &mut Ui, chat: &Chat) {
    let app = u.app;
    let asking = app.asking();
    let set = app.card();
    let (typed, ..) = u.typed(u.w as usize - 11);
    let high = if asking {
        if is_flat(u.w, &app.answers()) { 5 } else { 4 + app.answers().len() as u16 }
    } else if let Some((_, set, card)) = &set {
        let rows = question(u, set, card, u.w as usize - 8).0.len() as u16;
        (rows + 2).min((u.h * 2 / 3).max(6))
    } else {
        (typed.len() as u16).clamp(1, (u.h / 3).max(1)) + 4
    };
    let roomy = u.h >= 24;
    let band = if roomy { 3 } else { 1 };
    let iy = u.h.saturating_sub(2 + high);
    let busy = app.helpers && u.w >= 84 && u.h >= 34 && chat.log.steps().any(|s| s.helper && s.state == StepState::Running);
    let below = if busy { CARDS } else { 0 };
    let mut list = List { t: u.t, v: vec![], now: app.now, w: u.w as usize - 2, all: app.all };
    list.chat(chat);
    let room = iy.saturating_sub(band + 1 + below);
    u.lines(Rect::new(1, 1, u.w - 2, room), list.v);
    if busy {
        cards(u, room + 1, chat);
    }
    let (text, mood) = phase(app, chat);
    let r = Rect::new(2, iy, u.w - 4, high);
    if asking {
        card(u, r, chat);
    } else if let Some((_, set, card)) = &set {
        questions(u, r, set, card);
    } else {
        let hint = match chat.log.waits {
            _ if app.instead => "What would you rather have? Enter alone just says no",
            Waits::Adam if chat.log.lost => "The line is broken",
            Waits::Adam => "Say something to steer",
            Waits::Words => "Your answer",
            _ => "What next?",
        };
        u.input(r, hint);
    }
    // Pip sits on the edge of the box, and walks along it while there is work.
    let home = i32::from(u.w) - 4 - PIP_W;
    let at_work = chat.log.waits == Waits::Adam && !chat.log.lost;
    let since = app.now % 4000;
    let blink = since < 150 && mood != Mood::Oops && !at_work;
    let (x, hop) = if at_work {
        let span = (home - 46).clamp(0, 30).max(1);
        let p = (app.now / 150) as i32 % (2 * span);
        (home - if p > span { 2 * span - p } else { p }, (app.now / 150 % 2) as i32)
    } else {
        (home, i32::from(mood == Mood::Happy && (400..900).contains(&since) && (since / 125).is_multiple_of(2)))
    };
    if roomy {
        pip::small(u.b, x, i32::from(iy) * 2 - 6 - hop, if blink { Mood::Blink } else { mood }, Kind::Lime, u.t);
        if mood == Mood::Ask {
            u.put((home - 2) as u16, iy - 2, "?", u.fg(u.t.warn).add_modifier(Modifier::BOLD));
        }
    }
    let y = iy.saturating_sub(1);
    let room = if roomy { (x - 4).max(0) as usize } else { u.w as usize - 6 };
    if asking {
        u.keys(3, y, (3 + room) as u16, &[("tab", "choose"), ("enter", "answer"), ("↑↓", "scroll")]);
    } else if let Some((_, set, card)) = &set {
        let q = &set.questions[card.at];
        let mut keys = vec![("enter", if card.at + 1 < set.questions.len() { "next" } else { "answer" })];
        if !q.options().is_empty() {
            keys.insert(0, ("↑↓", "choose"));
        }
        if matches!(q.spec, Spec::Multiple { .. }) {
            keys.insert(1, ("space", "tick"));
        }
        if card.at > 0 {
            keys.push(("←", "back"));
        }
        keys.push(("esc", "not now"));
        u.keys(3, y, (3 + room) as u16, &keys);
    } else if at_work {
        let time = format!("{}s", app.now.saturating_sub(chat.since) / 1000 + 1);
        let text = cut(&text, room.saturating_sub(time.len() + 14));
        let end = u.put(3, y, &text, u.ink());
        let end = u.put(end + 2, y, &time, u.dim());
        u.keys(end + 2, y, (3 + room) as u16, &[("esc", "stop")]);
    } else {
        let st = if mood == Mood::Oops { u.fg(u.t.warn) } else { u.ink() };
        u.put(3, y, &cut(&text, room), st);
    }
    u.foot(Some(chat));
    overlays(u, iy, false);
}

/// The nearest of the 256 colours, for a terminal that has no more.
fn nearest(c: Color) -> Color {
    let Color::Rgb(r, g, b) = c else { return c };
    let step = |v: u8| match v {
        0..48 => 0u8,
        48..115 => 1,
        _ => (v - 35) / 40,
    };
    let level = |i: u8| if i == 0 { 0i32 } else { 55 + 40 * i32::from(i) };
    let far = |x: [i32; 3]| (x[0] - i32::from(r)).pow(2) + (x[1] - i32::from(g)).pow(2) + (x[2] - i32::from(b)).pow(2);
    let cube = [step(r), step(g), step(b)];
    let grey = ((i32::from(r) + i32::from(g) + i32::from(b)) / 3 - 3).clamp(0, 235) / 10;
    let as_grey = 8 + 10 * grey;
    if far([as_grey; 3]) < far(cube.map(level)) { Color::Indexed(232 + grey as u8) } else { Color::Indexed(16 + 36 * cube[0] + 6 * cube[1] + cube[2]) }
}

pub fn draw(b: &mut Buffer, app: &App, colours: bool) {
    let theme = if app.settings.light { Theme::light() } else { Theme::dark() };
    let (w, h) = (b.area.width, b.area.height);
    let mut u = Ui { b, app, t: &theme, w, h };
    u.fill(Rect::new(0, 0, w, h), theme.bg);
    if w < 40 || h < 14 {
        u.put(1, 1, "A little more room, please.", u.ink());
    } else if let Some(open) = app.chat() {
        chat(&mut u, open);
    } else {
        home(&mut u);
    }
    if !colours {
        for cell in &mut b.content {
            (cell.fg, cell.bg) = (nearest(cell.fg), nearest(cell.bg));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use adam_tui_core::{Approval, Event, Log, Logins};

    fn screen(app: &App, w: u16, h: u16) -> String {
        let mut b = Buffer::empty(Rect::new(0, 0, w, h));
        draw(&mut b, app, true);
        b.content.chunks(w as usize).map(|row| row.iter().map(|c| c.symbol()).collect::<String>() + "\n").collect()
    }

    fn waiting(tool: &str, arguments: serde_json::Value) -> App {
        let mut logins = Logins::default();
        logins.save(Login::another());
        let mut log = Log::default();
        log.you("go");
        log.apply(Event::Asked(Approval { call: "1".into(), tool: tool.into(), question: "?".into(), arguments: arguments.as_object().cloned(), cut: false }));
        let chat = Chat {
            id: "c".into(),
            title: "go".into(),
            login: "another".into(),
            folder: "/tmp".into(),
            at: Some("c".into()),
            run: Some("r".into()),
            log,
            allowed: Default::default(),
            updated: 0,
            live: false,
            since: 0,
            asked: 0,
        };
        let mut app = App::new("/tmp".into(), None, Default::default(), logins, vec![chat]);
        app.open = Some("c".into());
        app
    }

    #[test]
    fn a_question_shows_its_choices_and_no_raw_step() {
        let mut app = waiting("x", serde_json::json!({}));
        app.chats[0].log = Log::default();
        app.chats[0].log.you("go");
        let input = serde_json::json!({"questions": [{"kind": "single"}]}).as_object().cloned();
        let step = Step {
            id: "tool:1".into(),
            parent: None,
            helper: false,
            label: "Ask you".into(),
            state: StepState::Waiting,
            icon: Some("think".into()),
            detail: None,
            input,
            output: None,
        };
        app.chats[0].log.apply(Event::Step(step));
        app.chats[0].log.apply(Event::Asks(crate::ask::tests::set()));
        for (w, h) in [(110, 36), (40, 14)] {
            let seen = screen(&app, w, h);
            for words in ["Storage  1/3", "Which database?", "1  Postgres", "2  SQLite ★", "Something else"] {
                assert!(seen.contains(words), "{words} at {w}x{h}:\n{seen}");
            }
            assert!(!seen.contains("kind"), "{seen}");
        }
    }

    #[test]
    fn a_command_that_waits_for_a_yes_is_shown_to_its_end() {
        let app = waiting("run_command", serde_json::json!({"command": format!("echo {} && rm -rf the-end", "x".repeat(300)), "note": "odd\u{1b}[2J"}));
        let seen = screen(&app, 80, 40);
        assert!(seen.replace([' ', '\n', '│', '─'], "").contains("rm-rfthe-end"), "{seen}");
        assert!(seen.contains("May I run this command?") && seen.contains("note") && !seen.contains('\u{1b}'), "{seen}");
    }

    #[test]
    fn every_size_can_be_drawn() {
        let app = waiting("edit_file", serde_json::json!({"path": "a", "old": "x", "new": "日本語".repeat(60)}));
        for (w, h) in [(1, 1), (40, 14), (41, 15), (63, 24), (84, 34), (200, 60)] {
            screen(&app, w, h);
        }
        let home = App::new("/tmp".into(), None, Default::default(), Logins::default(), vec![]);
        for (w, h) in [(40, 14), (64, 24), (120, 40)] {
            screen(&home, w, h);
        }
    }
}
