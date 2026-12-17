//! The `ctrl+p` command palette: a fuzzy matcher, the command catalog (built from the live
//! [`App`] state every time it is asked, so titles like `Toggle weekly cron (currently ON)` are
//! never stale) and the palette's own input state.

use crate::academics::Margin;
use crate::app::{App, TtMode, View};
use crate::leave::{LeaveType, default_leave_index};
use crate::theme::Theme;
use tui_input::Input;

// ───────────────────────────── fuzzy matching ─────────────────────────────

/// A successful fuzzy match: higher `score` is better; `indices` are the matched *char*
/// positions in the candidate (for highlighting).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub score: i64,
    pub indices: Vec<usize>,
}

const SCORE_MATCH: i64 = 16;
const BONUS_BOUNDARY: i64 = 24;
const BONUS_FIRST_CHAR: i64 = 8;
const BONUS_CAMEL: i64 = 16;
const BONUS_CONSECUTIVE: i64 = 24;
const BONUS_PREFIX: i64 = 64;
const PENALTY_GAP: i64 = 2;
const PENALTY_LEADING_MAX: i64 = 12;

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Bonus for matching at `j`: the start of the text or of a word, or a camelCase hump.
fn position_bonus(text: &[char], j: usize) -> i64 {
    if j == 0 {
        return BONUS_BOUNDARY + BONUS_FIRST_CHAR;
    }
    let (prev, cur) = (text[j - 1], text[j]);
    if !prev.is_alphanumeric() {
        BONUS_BOUNDARY
    } else if (prev.is_lowercase() && cur.is_uppercase()) || (prev.is_alphabetic() && cur.is_numeric()) {
        BONUS_CAMEL
    } else {
        0
    }
}

/// Case-insensitive subsequence match of `query` (whitespace ignored) against `text`.
///
/// Every query character must appear in `text`, in order. Among all such alignments the best
/// scoring one wins: matches at the start of a word, runs of consecutive characters and an
/// exact prefix score high; gaps cost a little. An empty query matches everything with score 0.
pub fn fuzzy_match(query: &str, text: &str) -> Option<FuzzyMatch> {
    let q: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).map(lower).collect();
    if q.is_empty() {
        return Some(FuzzyMatch { score: 0, indices: Vec::new() });
    }
    let t: Vec<char> = text.chars().collect();
    let tl: Vec<char> = t.iter().copied().map(lower).collect();
    let (n, m) = (q.len(), t.len());
    if n > m {
        return None;
    }
    // Cheap rejection before the DP.
    let mut qi = 0;
    for &c in &tl {
        if qi < n && c == q[qi] {
            qi += 1;
        }
    }
    if qi < n {
        return None;
    }

    const NONE: i64 = i64::MIN / 4;
    // dp[i][j]: best score with q[..=i] matched and q[i] sitting on t[j]; from[i][j]: where q[i-1] sat.
    let mut dp = vec![vec![NONE; m]; n];
    let mut from = vec![vec![usize::MAX; m]; n];
    for i in 0..n {
        // Best `dp[i-1][k] + k·gap` over k ≤ j-2 (a non-adjacent predecessor), kept as j advances.
        let (mut run_best, mut run_k) = (NONE, usize::MAX);
        for j in 0..m {
            if i > 0 && j >= 2 {
                let k = j - 2;
                if dp[i - 1][k] > NONE {
                    let v = dp[i - 1][k] + k as i64 * PENALTY_GAP;
                    if v > run_best {
                        (run_best, run_k) = (v, k);
                    }
                }
            }
            if tl[j] != q[i] {
                continue;
            }
            let base = SCORE_MATCH + position_bonus(&t, j);
            if i == 0 {
                dp[0][j] = base - (j as i64).min(PENALTY_LEADING_MAX);
                continue;
            }
            let (mut best, mut best_k) = (NONE, usize::MAX);
            if j >= 1 && dp[i - 1][j - 1] > NONE {
                (best, best_k) = (dp[i - 1][j - 1] + BONUS_CONSECUTIVE, j - 1);
            }
            if run_best > NONE {
                let v = run_best - (j as i64 - 1) * PENALTY_GAP;
                if v > best {
                    (best, best_k) = (v, run_k);
                }
            }
            if best > NONE {
                dp[i][j] = best + base;
                from[i][j] = best_k;
            }
        }
    }

    let (end, &best) = dp[n - 1].iter().enumerate().max_by_key(|&(j, s)| (*s, std::cmp::Reverse(j)))?;
    if best <= NONE {
        return None;
    }
    let mut indices = vec![0; n];
    let mut j = end;
    for i in (0..n).rev() {
        indices[i] = j;
        j = from[i][j];
    }
    let squashed: String = tl.iter().filter(|c| !c.is_whitespace()).collect();
    let q_str: String = q.iter().collect();
    let prefix = if squashed.starts_with(&q_str) { BONUS_PREFIX } else { 0 };
    // Shorter candidates win ties.
    let score = best + prefix - (m as i64) / 8;
    Some(FuzzyMatch { score, indices })
}

// ───────────────────────────── commands ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    View,
    Action,
    Theme,
    Subject,
}

impl Category {
    pub fn badge(self) -> &'static str {
        match self {
            Category::View => "VIEW",
            Category::Action => "ACTION",
            Category::Theme => "THEME",
            Category::Subject => "SUBJECT",
        }
    }
}

/// Leave types the palette can preselect on the Leave tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaveKind {
    Od,
    Medical,
    Leave,
}

impl LeaveKind {
    pub fn label(self) -> &'static str {
        match self {
            LeaveKind::Od => "OD",
            LeaveKind::Medical => "Medical Leave",
            LeaveKind::Leave => "Leave",
        }
    }

    /// This kind's position in the account's leave types (`None` if the institute has none).
    pub fn index_in(self, choices: &[LeaveType]) -> Option<usize> {
        let words = |t: &LeaveType| format!("{} {}", t.code, t.text).to_lowercase();
        match self {
            LeaveKind::Od => (!choices.is_empty()).then(|| default_leave_index(choices)),
            LeaveKind::Medical => choices
                .iter()
                .position(|t| words(t).contains("medical") || t.code.eq_ignore_ascii_case("ML")),
            LeaveKind::Leave => choices
                .iter()
                .position(|t| t.label().eq_ignore_ascii_case("leave") || t.code.eq_ignore_ascii_case("leave"))
                .or_else(|| {
                    choices.iter().position(|t| {
                        let w = words(t);
                        w.contains("leave") && !w.contains("medical") && !w.contains("duty")
                    })
                }),
        }
    }
}

/// What a palette entry does when run.
#[derive(Debug, Clone, PartialEq)]
pub enum CommandId {
    GoTo(View),
    RunBatch,
    ApproveAll,
    ResetDates,
    ApplyLeave(LeaveKind),
    ToggleTimetableMode,
    TimetableToday,
    ToggleCron,
    CronDryRun,
    SetTheme(Theme),
    /// Index into the attendance summary's subjects.
    OpenSubject(usize),
    /// Refetch everything (or reconnect when showing cached / offline data).
    Refresh,
    /// Delete `cache.json`.
    ClearCache,
    /// Quit and upgrade to the newer release the background check found.
    Update,
    SignIn,
    ToggleHelp,
    Quit,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub id: CommandId,
    pub category: Category,
    pub title: String,
    /// The equivalent key, shown on the right (`ctrl+s`, `w`, …).
    pub hint: &'static str,
    /// Marks the current choice (the active theme).
    pub active: bool,
}

impl Command {
    fn new(id: CommandId, category: Category, title: impl Into<String>, hint: &'static str) -> Self {
        Self { id, category, title: title.into(), hint, active: false }
    }
}

/// `can skip +3`, `attend +2`, `on edge`, …
pub fn margin_words(m: Margin) -> String {
    match m {
        Margin::NoClasses => "no classes".into(),
        Margin::CanSkip(0) => "on edge".into(),
        Margin::CanSkip(k) => format!("can skip +{k}"),
        Margin::Attend(k) => format!("attend +{k}"),
        Margin::Unreachable => "can't recover".into(),
    }
}

/// Every command the palette offers right now, in display order (for an empty query).
pub fn catalog(app: &App) -> Vec<Command> {
    use CommandId as C;
    let mut out = Vec::new();
    let view_hints = ["1", "2", "3", "4", "5", "6"];
    for (v, hint) in View::ALL.into_iter().zip(view_hints) {
        let title = match v {
            View::Leave => "Go to Leave / OD".to_string(),
            v => format!("Go to {}", v.title()),
        };
        out.push(Command { active: app.view == v, ..Command::new(C::GoTo(v), Category::View, title, hint) });
    }

    let a = Category::Action;
    out.push(Command::new(C::RunBatch, a, "Run gate pass batch", "ctrl+s"));
    out.push(Command::new(C::ApproveAll, a, "Approve all pending passes", "A"));
    out.push(Command::new(C::ResetDates, a, "Reset run dates to defaults", "d"));
    for kind in [LeaveKind::Od, LeaveKind::Medical, LeaveKind::Leave] {
        let title = format!("Apply {} (Leave tab)", kind.label());
        out.push(Command::new(C::ApplyLeave(kind), a, title, ""));
    }
    let tt = match app.tt_mode {
        TtMode::Day => "Toggle Timetable Day / Week (now Day)",
        TtMode::Week => "Toggle Timetable Day / Week (now Week)",
    };
    out.push(Command::new(C::ToggleTimetableMode, a, tt, "w"));
    out.push(Command::new(C::TimetableToday, a, "Timetable: Jump to Today", "t"));
    let cron = if app.cron_status.enabled { "ON" } else { "OFF" };
    out.push(Command::new(C::ToggleCron, a, format!("Toggle weekly cron (currently {cron})"), "t"));
    out.push(Command::new(C::CronDryRun, a, "Dry-run weekly cron", "x"));

    for t in Theme::ALL {
        let cmd = Command::new(C::SetTheme(t), Category::Theme, format!("Theme: {}", t.label()), "");
        out.push(Command { active: app.config.theme == t, ..cmd });
    }

    if let Some(att) = &app.att {
        let min = f64::from(app.config.min_attendance_pct);
        for (i, s) in att.subjects.iter().enumerate() {
            let title = format!("Attendance: {} ({:.1}% · {})", s.label(), s.pct(), margin_words(s.margin(min)));
            out.push(Command::new(C::OpenSubject(i), Category::Subject, title, ""));
        }
    }

    out.push(Command::new(C::Refresh, a, "Refresh all data", "ctrl+r"));
    out.push(Command::new(C::ClearCache, a, "Clear local cache", ""));
    if let Some(v) = &app.update_available {
        out.push(Command::new(C::Update, a, format!("Update camu-tui (v{v} available)"), ""));
    }
    out.push(Command::new(C::SignIn, a, "Sign in / Switch account", "ctrl+l"));
    out.push(Command::new(C::ToggleHelp, a, "Toggle Help (?)", "?"));
    out.push(Command::new(C::Quit, a, "Quit", "q"));
    out
}

/// One row of the filtered list.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteItem {
    pub cmd: Command,
    pub score: i64,
    /// Matched char positions in `cmd.title`.
    pub indices: Vec<usize>,
}

/// Keeps the commands whose title matches `query`, best first (catalog order breaks ties).
pub fn filter(commands: Vec<Command>, query: &str) -> Vec<PaletteItem> {
    let mut items: Vec<PaletteItem> = commands
        .into_iter()
        .filter_map(|cmd| {
            let m = fuzzy_match(query, &cmd.title)?;
            Some(PaletteItem { cmd, score: m.score, indices: m.indices })
        })
        .collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.score));
    items
}

/// The open palette: the query and the highlighted row.
#[derive(Debug, Clone, Default)]
pub struct CommandPalette {
    pub input: Input,
    /// Highlighted row among the filtered results.
    pub selected: usize,
    /// First visible result row.
    pub scroll: usize,
}

impl CommandPalette {
    /// Keeps `selected` valid for `len` results and on screen in a `cap`-row window.
    pub fn clamp(&mut self, len: usize, cap: usize) {
        let cap = cap.max(1);
        self.selected = self.selected.min(len.saturating_sub(1));
        self.scroll = self.scroll.min(len.saturating_sub(cap));
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + cap {
            self.scroll = self.selected + 1 - cap;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(q: &str, t: &str) -> i64 {
        fuzzy_match(q, t).unwrap_or_else(|| panic!("{q:?} should match {t:?}")).score
    }

    #[test]
    fn empty_query_matches_everything_with_no_highlights() {
        let m = fuzzy_match("", "Go to Run").unwrap();
        assert_eq!(m, FuzzyMatch { score: 0, indices: vec![] });
        assert!(fuzzy_match("   ", "Quit").is_some());
    }

    #[test]
    fn no_match_returns_none() {
        assert!(fuzzy_match("xyz", "Go to Run").is_none());
        assert!(fuzzy_match("nur", "Run").is_none(), "order matters");
        assert!(fuzzy_match("runs", "Run").is_none(), "longer than the text");
    }

    #[test]
    fn matching_is_case_insensitive() {
        assert!(fuzzy_match("TOKYO", "Theme: Tokyo Night").is_some());
        assert!(fuzzy_match("tokyo", "THEME: TOKYO NIGHT").is_some());
        assert_eq!(score("NORD", "Theme: Nord"), score("nord", "Theme: Nord"));
    }

    #[test]
    fn highlights_the_exact_char_indices() {
        // "Go to Run": G0 o1 ' '2 t3 o4 ' '5 R6 u7 n8
        assert_eq!(fuzzy_match("run", "Go to Run").unwrap().indices, vec![6, 7, 8]);
        assert_eq!(fuzzy_match("gtr", "Go to Run").unwrap().indices, vec![0, 3, 6], "word starts");
        // Prefers the word-start `N` of Night over the `n` inside "Tokyo"… there is none; check Nord.
        assert_eq!(fuzzy_match("nord", "Theme: Nord").unwrap().indices, vec![7, 8, 9, 10]);
        // Non-ASCII titles index by char, not byte.
        assert_eq!(fuzzy_match("os", "Attendance: Operating Systems (82.4% · can skip +3)").unwrap().indices, vec![12, 22]);
    }

    #[test]
    fn exact_prefix_beats_a_scattered_match() {
        assert!(score("go", "Go to Run") > score("go", "Toggle weekly cron (currently OFF)"));
        assert!(score("the", "Theme: Nord") > score("the", "Timetable: Jump to Today · the end"));
        assert!(score("run", "Run gate pass batch") > score("run", "Dry-run weekly cron"));
    }

    #[test]
    fn consecutive_and_word_start_matches_score_higher() {
        assert!(score("tok", "Theme: Tokyo Night") > score("tok", "Toggle Timetable Day / Week (now Day)"));
        assert!(score("cron", "Dry-run weekly cron") > score("cron", "Catppuccin Rose Ochre Night"));
        assert!(score("att", "Attendance: Data Structures") > score("att", "Data Structures: Lab Batch Two"));
    }

    #[test]
    fn filter_sorts_best_first_and_keeps_catalog_order_on_ties() {
        let cmds = vec![
            Command::new(CommandId::Quit, Category::Action, "Quit", "q"),
            Command::new(CommandId::SetTheme(Theme::Nord), Category::Theme, "Theme: Nord", ""),
            Command::new(CommandId::SetTheme(Theme::TokyoNight), Category::Theme, "Theme: Tokyo Night", ""),
        ];
        let all = filter(cmds.clone(), "");
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].cmd.title, "Quit", "empty query keeps catalog order");
        let hits = filter(cmds.clone(), "tokyo");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].cmd.id, CommandId::SetTheme(Theme::TokyoNight));
        let hits = filter(cmds, "th");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].cmd.title, "Theme: Nord", "shorter title wins a tie");
    }

    #[test]
    fn leave_kinds_find_their_types() {
        let fallback = LeaveType::fallback();
        assert_eq!(LeaveKind::Od.index_in(&fallback), Some(0));
        assert_eq!(LeaveKind::Medical.index_in(&fallback), Some(1));
        assert_eq!(LeaveKind::Leave.index_in(&fallback), Some(2));
        let custom = vec![
            LeaveType { code: "ML".into(), text: "Sick".into() },
            LeaveType { code: "OD".into(), text: "On Duty".into() },
            LeaveType { code: "CL".into(), text: "Casual Leave".into() },
        ];
        assert_eq!(LeaveKind::Od.index_in(&custom), Some(1));
        assert_eq!(LeaveKind::Medical.index_in(&custom), Some(0));
        assert_eq!(LeaveKind::Leave.index_in(&custom), Some(2));
        assert_eq!(LeaveKind::Medical.index_in(&custom[1..]), None);
    }

    #[test]
    fn palette_selection_stays_in_its_window() {
        let mut p = CommandPalette { selected: 9, ..CommandPalette::default() };
        p.clamp(20, 4);
        assert_eq!((p.selected, p.scroll), (9, 6));
        p.selected = 2;
        p.clamp(20, 4);
        assert_eq!((p.selected, p.scroll), (2, 2));
        p.clamp(0, 4);
        assert_eq!((p.selected, p.scroll), (0, 0));
    }
}
