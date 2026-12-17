//! Calm, minimal rendering: one top bar, one view, one footer line.

use crate::academics::{
    AttendanceSummary, DayTimetable, Highlight, LogFilter, Margin, Period, WeekSlot, WeekTimetable, fmt_clock,
    fmt_minutes, fmt_range, parse_clock_range, week_monday,
};
use crate::api::parse_flexible_time;
use crate::app::{
    App, CacheState, DefaultsField, EditTarget, Fetch, LeaveField, LogKind, LoginField, OdFocus, PlanAction, RunField, Screen,
    Tone, TtMode, View, count_plan, date_words, pass_date_label,
};
use crate::hitmap::{ScrollZone, Target};
use crate::leave::{LeaveRecord, LeaveScope, LeaveStatus};
use crate::palette::Category;
use crate::config::MAX_RANGE_DAYS;
use crate::cron;
use crate::theme::{Palette, Theme};
use chrono::{Datelike, NaiveDate, Timelike, Weekday};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Position, Rect, Size};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Clear, LineGauge, Padding, Paragraph, Row, Scrollbar, ScrollbarOrientation,
    ScrollbarState, Table, TableState, Wrap,
};
use ratatui_toaster::{ToastBuilder, ToastConstraint, ToastEngineBuilder, ToastPosition, ToastType};
use tui_checkbox::Checkbox;
use tui_input::Input;
use tui_piechart::{PieChart, PieSlice};
use tui_popup::{KnownSizeWrapper, Popup, PopupState};
use tui_scrollview::{ScrollView, ScrollViewState, ScrollbarVisibility};
use tui_slider::Slider;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

thread_local! {
    /// The palette of the frame being drawn: set from `app.config.theme.palette()` at the top of
    /// [`draw`], so every helper below can colour itself without threading `&App` through.
    static PALETTE: std::cell::Cell<Palette> = std::cell::Cell::new(Theme::Default.palette());
}

/// The active theme's palette.
fn pal() -> Palette {
    PALETTE.with(std::cell::Cell::get)
}

pub const MIN_WIDTH: u16 = 60;
pub const MIN_HEIGHT: u16 = 16;

fn muted() -> Style {
    Style::default().fg(pal().muted)
}
fn soft() -> Style {
    Style::default().fg(pal().soft)
}
fn accent() -> Style {
    Style::default().fg(pal().accent)
}
fn strong() -> Style {
    Style::default().add_modifier(Modifier::BOLD)
}

fn tone_color(t: Tone) -> Color {
    match t {
        Tone::Info => pal().soft,
        Tone::Success => pal().ok,
        Tone::Warn => pal().warn,
        Tone::Error => pal().err,
    }
}

fn spinner(app: &App) -> &'static str {
    SPINNER[app.spinner_tick % SPINNER.len()]
}

/// Char-based truncation with an ellipsis.
pub fn truncate(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

fn pill(text: &str, bg: Color) -> Span<'static> {
    Span::styled(format!(" {text} "), Style::default().fg(pal().text_on_accent).bg(bg).add_modifier(Modifier::BOLD))
}

fn section(title: &str) -> Span<'static> {
    Span::styled(title.to_uppercase(), Style::default().fg(pal().soft).add_modifier(Modifier::BOLD))
}

/// A section heading with an optional right-aligned note.
fn heading(frame: &mut Frame, area: Rect, title: &str, right: Line<'static>) {
    frame.render_widget(Paragraph::new(Line::from(section(title))), area);
    frame.render_widget(Paragraph::new(right).alignment(Alignment::Right), area);
}

fn rows(area: Rect, heights: &[u16]) -> Vec<Rect> {
    Layout::vertical(heights.iter().map(|&h| Constraint::Length(h)).chain([Constraint::Min(0)]))
        .split(area)
        .to_vec()
}

/// Records a clickable / scrollable region for the mouse (see [`crate::hitmap`]).
fn hit(app: &App, area: Rect, target: Target) {
    app.hits.borrow_mut().push(area, target);
}

/// A modal's hit regions: everything else becomes its backdrop (a click there dismisses it),
/// and its own area swallows clicks that miss its controls.
fn modal_hits(app: &App, screen: Rect, modal: Rect) {
    hit(app, screen, Target::Backdrop);
    hit(app, modal, Target::ModalBody);
}

/// `width` cells of `area` starting `offset` cells in (clipped to `area`).
fn slice(area: Rect, offset: u16, width: u16) -> Rect {
    let x = area.x.saturating_add(offset).min(area.right());
    Rect { x, width: width.min(area.right() - x), ..area }
}

/// A single row `y` of `area`.
fn row_at(area: Rect, y: u16) -> Rect {
    Rect { y, height: 1, ..area }.intersection(area)
}

fn centered(width: u16, height: u16, area: Rect) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

// ───────────────────────────── shared widgets ─────────────────────────────

/// Renders `spans` on one line and returns what is left of `area` to their right (after `gap`).
fn spans_then(frame: &mut Frame, area: Rect, spans: Vec<Span<'static>>, gap: u16) -> Rect {
    let line = Line::from(spans);
    let used = (line.width() as u16).saturating_add(gap).min(area.width);
    frame.render_widget(Paragraph::new(line), area);
    Rect {
        x: area.x + used,
        width: area.width - used,
        ..area
    }
}

/// A one-line `tui-input` field, scrolled to keep the cursor in view; when focused the terminal
/// cursor sits on it. `masked` draws one `•` per character, so secrets never reach the buffer.
fn draw_input(frame: &mut Frame, input: &Input, area: Rect, masked: bool, focused: bool) {
    if area.is_empty() {
        return;
    }
    if !focused && input.value().is_empty() {
        frame.render_widget(Paragraph::new(Span::styled("—", muted())), area);
        return;
    }
    let room = area.width as usize - 1; // keep a cell for the cursor at the end
    let (text, cursor, scroll) = if masked {
        let cursor = input.cursor();
        ("•".repeat(input.value().chars().count()), cursor, cursor.saturating_sub(room))
    } else {
        (input.value().to_string(), input.visual_cursor(), input.visual_scroll(room))
    };
    let style = if focused { Style::default().bg(pal().chip_bg) } else { Style::default() };
    frame.render_widget(Paragraph::new(text).style(style).scroll((0, scroll as u16)), area);
    if focused {
        frame.set_cursor_position(Position::new(area.x + (cursor - scroll) as u16, area.y));
    }
}

/// `[✓] On` / `[ ] Off` styled checkbox.
fn checkbox(label: Line<'static>, checked: bool, focused: bool) -> Checkbox<'static> {
    let mark = match (checked, focused) {
        (true, _) => Style::default().fg(pal().ok).add_modifier(Modifier::BOLD),
        (false, true) => accent(),
        (false, false) => muted(),
    };
    Checkbox::new(label, checked)
        .checked_symbol("[✓]")
        .unchecked_symbol("[ ]")
        .checkbox_style(mark)
        .focus_style(Style::default())
        .focused(focused)
}

/// A thin `━━━●────` track (no label) for minutes-of-day or range days.
fn track(value: f64, max: f64) -> Slider<'static> {
    Slider::new(value.clamp(0.0, max), 0.0, max)
        .filled_symbol("━")
        .empty_symbol("─")
        .handle_symbol("●")
        .filled_color(pal().accent)
        .empty_color(pal().divider)
        .handle_color(pal().accent)
}

/// A centred `tui-popup` modal: rounded border, `title`, the body padded one cell left/right
/// and at least `min_width` wide. Returns where it landed.
fn draw_modal(frame: &mut Frame, area: Rect, title: Line<'static>, border: Style, lines: Vec<Line<'static>>, min_width: usize) -> Rect {
    let width = lines.iter().map(Line::width).max().unwrap_or(0).max(title.width()).max(min_width) + 2;
    let width = width.min(area.width.saturating_sub(2) as usize);
    let height = lines.len().min(area.height.saturating_sub(2) as usize);
    let body = Paragraph::new(lines).block(Block::new().padding(Padding::horizontal(1)));
    let popup = Popup::new(KnownSizeWrapper { inner: body, width, height })
        .title(title)
        .border_set(border::ROUNDED)
        .border_style(border);
    let mut state = PopupState::default();
    frame.render_stateful_widget(popup, area, &mut state);
    state.area().unwrap_or_default()
}

/// A scroll view whose content is `height` rows tall; the scrollbar (and its column) only
/// appears when the content overflows `area`. Returns the view and its content width.
fn scroll_view(area: Rect, height: usize) -> (ScrollView, u16) {
    let overflow = height > area.height as usize;
    let width = area.width.saturating_sub(overflow as u16);
    let view = ScrollView::new(Size::new(width, height.max(1) as u16))
        .horizontal_scrollbar_visibility(ScrollbarVisibility::Never);
    (view, width)
}

/// Long logs: newest line pinned to the bottom (or `from_bottom` lines above it), scrollbar
/// when there is more above.
fn draw_log_tail(frame: &mut Frame, area: Rect, entries: Vec<(Span<'static>, String, Style)>, from_bottom: usize) {
    let total = entries.len();
    let (mut view, width) = scroll_view(area, total);
    let lines: Vec<Line> = entries
        .into_iter()
        .map(|(icon, text, style)| {
            let room = (width as usize).saturating_sub(icon.width());
            Line::from(vec![icon, Span::styled(truncate(&text, room), style)])
        })
        .collect();
    let content = view.area();
    view.render_widget(Paragraph::new(lines), content);
    let top = total.saturating_sub(area.height as usize).saturating_sub(from_bottom);
    let mut state = ScrollViewState::with_offset(Position::new(0, top as u16));
    frame.render_stateful_widget(view, area, &mut state);
}

fn toast_type(t: Tone) -> ToastType {
    match t {
        Tone::Info => ToastType::Info,
        Tone::Success => ToastType::Success,
        Tone::Warn => ToastType::Warning,
        Tone::Error => ToastType::Error,
    }
}

/// The current toast, bottom-right of `area` (it dismisses itself after a few seconds).
fn draw_toast(frame: &mut Frame, app: &App, area: Rect) {
    let Some(t) = &app.toast else {
        return;
    };
    let text = truncate(&t.text, area.width.saturating_sub(8) as usize);
    let width = Line::from(text.as_str()).width() as u16 + 4; // text + side bars + padding
    let mut engine = ToastEngineBuilder::<()>::new(area).build();
    engine.show_toast(
        ToastBuilder::new(text.into())
            .toast_type(toast_type(t.tone))
            .position(ToastPosition::BottomRight)
            .constraint(ToastConstraint::Manual {
                width: Constraint::Length(width),
                height: Constraint::Length(1),
            }),
    );
    frame.render_widget(&engine, area);
    // The toaster colours its side bars with fixed named colours; named themes recolour them.
    if app.config.theme != Theme::Default {
        let color = match t.tone {
            Tone::Info => pal().accent,
            other => tone_color(other),
        };
        let r = engine.toast_area().intersection(frame.area());
        let buf = frame.buffer_mut();
        for y in r.top()..r.bottom() {
            for x in [r.left(), r.right().saturating_sub(1)] {
                buf[(x, y)].set_fg(color);
            }
        }
    }
}

// ───────────────────────────── entry ─────────────────────────────

pub fn draw(frame: &mut Frame, app: &App) {
    PALETTE.with(|p| p.set(app.config.theme.palette()));
    app.hits.borrow_mut().clear();
    let area = frame.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        draw_too_small(frame, area);
        return;
    }
    match app.screen {
        Screen::Login => draw_login(frame, app, area),
        Screen::Main => draw_main(frame, app, area),
    }
    if app.show_help {
        draw_help(frame, app, area);
    }
    if app.palette.is_some() {
        draw_palette(frame, app, area);
    }
}

fn draw_too_small(frame: &mut Frame, area: Rect) {
    let msg = vec![
        Line::from(Span::styled("camu", accent().add_modifier(Modifier::BOLD))),
        Line::from(Span::styled(format!("Please enlarge the terminal to at least {MIN_WIDTH}×{MIN_HEIGHT}."), soft())),
    ];
    let r = centered(area.width, 2, area);
    frame.render_widget(Paragraph::new(msg).alignment(Alignment::Center), r);
}

fn draw_main(frame: &mut Frame, app: &App, area: Rect) {
    let [top, body, footer] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(0), Constraint::Length(1)]).areas(area);
    draw_top_bar(frame, app, top);

    let inner = body.inner(ratatui::layout::Margin { horizontal: 2, vertical: 0 });
    let inner = Rect {
        y: inner.y + 1,
        height: inner.height.saturating_sub(1),
        ..inner
    };
    match app.view {
        View::Run => draw_run(frame, app, inner),
        View::Passes => draw_passes(frame, app, inner),
        View::Leave => draw_leave(frame, app, inner),
        View::Timetable => draw_timetable(frame, app, inner),
        View::Attendance => draw_attendance(frame, app, inner),
        View::Defaults => draw_defaults(frame, app, inner),
    }
    if let Some(rec) = &app.confirm_cancel {
        draw_cancel_confirm(frame, app, rec, body);
    }
    if let Some(rec) = &app.confirm_leave_cancel {
        draw_leave_cancel_confirm(frame, app, rec, body);
    }
    if app.od.is_some() {
        draw_od_modal(frame, app, body);
    }
    draw_toast(frame, app, inner);
    draw_footer(frame, app, footer);
}

// ───────────────────────────── chrome ─────────────────────────────

/// The subtle tags on the top bar's rule: data freshness and a newer release.
/// `compact` drops the words that only add context (`cached`, `available`).
fn status_tags(app: &App, compact: bool) -> Vec<(Span<'static>, Option<Target>)> {
    let mut tags = Vec::new();
    if let Some(v) = &app.update_available {
        let text = if compact { format!(" ↑ v{v} ") } else { format!(" ↑ v{v} available ") };
        tags.push((Span::styled(text, accent().add_modifier(Modifier::BOLD)), Some(Target::UpdatePill)));
    }
    if let Some(age) = app.cache_age() {
        match &app.cache_state {
            CacheState::Offline { .. } => {
                let text = if compact { format!("offline · {age}") } else { format!("offline · cached {age}") };
                tags.push((pill(&text, pal().warn), Some(Target::CachePill)));
            }
            state => {
                let lead = if state.is_refreshing() { format!("{} ", spinner(app)) } else { String::new() };
                let text = if compact { format!(" {lead}{age} ") } else { format!(" {lead}cached {age} ") };
                tags.push((Span::styled(text, soft()), None));
            }
        }
    }
    tags
}

fn draw_status_tags(frame: &mut Frame, app: &App, rule: Rect) {
    let room = rule.width.saturating_sub(4) as usize;
    let fits = |tags: &[(Span<'static>, Option<Target>)]| {
        tags.iter().map(|(s, _)| s.width()).sum::<usize>() + tags.len().saturating_sub(1) <= room
    };
    let mut tags = status_tags(app, false);
    if !fits(&tags) {
        tags = status_tags(app, true);
    }
    while !fits(&tags) && !tags.is_empty() {
        tags.remove(0);
    }
    if tags.is_empty() {
        return;
    }
    // Right-aligned on the rule, one cell in from the edge: `──── ↑ v0.6.0 available ─ offline · … ─`.
    let total: usize = tags.iter().map(|(s, _)| s.width()).sum::<usize>() + tags.len() - 1;
    let mut x = rule.x + rule.width.saturating_sub(total as u16 + 2);
    for (i, (span, target)) in tags.into_iter().enumerate() {
        if i > 0 {
            x += 1;
        }
        let w = span.width() as u16;
        let r = Rect { x, y: rule.y, width: w, height: 1 };
        frame.render_widget(Paragraph::new(Line::from(span)), r);
        if let Some(t) = target {
            hit(app, r, t);
        }
        x += w;
    }
}

fn draw_top_bar(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::new().borders(Borders::BOTTOM).border_style(muted());
    let line_area = block.inner(area);
    frame.render_widget(block, area);
    if area.height >= 2 {
        draw_status_tags(frame, app, Rect { y: area.y + area.height - 1, height: 1, ..area });
    }
    let line_area = Rect {
        x: line_area.x + 1,
        width: line_area.width.saturating_sub(2),
        ..line_area
    };

    let (cron_txt, cron_bg) = if app.cron_status.enabled { ("CRON ON", pal().ok) } else { ("CRON OFF", pal().muted) };
    let cron_pill = pill(cron_txt, cron_bg);
    let cron_w = cron_pill.width() as u16;

    // The roomiest tab line that fits next to the cron pill: full labels, short labels,
    // short labels packed tighter, and finally without the `camu` brand.
    let tiers = [(false, 2, true), (true, 2, true), (true, 1, true), (true, 1, false)];
    let left_line = tiers
        .iter()
        .map(|&(short, gap, brand)| tab_line(app, short, gap, brand))
        .find(|l| l.width() as u16 + cron_w + 2 <= line_area.width)
        .unwrap_or_else(|| tab_line(app, true, 1, false));
    let left_w = left_line.width() as u16;
    let room = line_area.width.saturating_sub(left_w + cron_w + 4) as usize;
    let mut right = Vec::new();
    if let Some(ctx) = &app.ctx
        && room > 6
    {
        let who = if ctx.user_type == "parent" {
            ctx.student_name.clone()
        } else {
            format!("{} · {}", ctx.student_name, ctx.user_type)
        };
        right.push(Span::styled(truncate(&who, room), soft()));
        right.push(Span::raw("  "));
    }
    right.push(cron_pill);

    frame.render_widget(Paragraph::new(left_line.clone()), line_area);
    frame.render_widget(Paragraph::new(Line::from(right)).alignment(Alignment::Right), line_area);

    // Each tab label (number + title) and the cron pill are clickable.
    let mut x = 0u16;
    let mut spans = left_line.spans.iter();
    if left_line.spans.first().is_some_and(|s| s.content == "camu") {
        x += spans.by_ref().take(2).map(|s| s.width() as u16).sum::<u16>();
    }
    for (i, v) in View::ALL.iter().enumerate() {
        if i > 0 {
            x += spans.next().map_or(0, |s| s.width() as u16);
        }
        let w: u16 = spans.by_ref().take(2).map(|s| s.width() as u16).sum();
        hit(app, slice(line_area, x, w), Target::Tab(*v));
        x += w;
    }
    hit(app, slice(line_area, line_area.width.saturating_sub(cron_w), cron_w), Target::CronPill);
}

/// `camu   1 Run  2 Passes  3 Leave  4 Timetable  5 Attendance  6 Defaults`.
fn tab_line(app: &App, short: bool, gap: usize, brand: bool) -> Line<'static> {
    let mut spans = Vec::new();
    if brand {
        spans.extend([Span::styled("camu", accent().add_modifier(Modifier::BOLD)), Span::raw("   ")]);
    }
    for (i, v) in View::ALL.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw(" ".repeat(gap)));
        }
        let active = *v == app.view;
        let mut title = if short { v.short_title() } else { v.title() }.to_string();
        if *v == View::Passes && app.pending_count() > 0 {
            title.push_str(&format!(" {}", app.pending_count()));
        }
        spans.push(Span::styled(format!("{} ", v.number()), if active { accent() } else { muted() }));
        spans.push(Span::styled(
            title,
            if active { Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED) } else { muted() },
        ));
    }
    Line::from(spans)
}

fn key_hint(key: &str, label: &str) -> Vec<Span<'static>> {
    vec![
        Span::styled(key.to_string(), soft().add_modifier(Modifier::BOLD)),
        Span::styled(format!(" {label}"), muted()),
        Span::raw("   "),
    ]
}

/// The footer's key hints; `ctrl+p commands` joins the main views' lists (it is the first hint
/// dropped when the line runs short).
fn footer_hints(app: &App) -> Vec<(&'static str, &'static str)> {
    if app.palette.is_some() {
        return vec![("↵", "run"), ("↑↓ tab", "select"), ("ctrl+v", "paste"), ("esc", "close")];
    }
    let mut hints = view_footer_hints(app);
    if let Some(i) = hints.iter().position(|(k, _)| *k == "?") {
        hints.insert(i, ("ctrl+p", "commands"));
    }
    hints
}

fn view_footer_hints(app: &App) -> Vec<(&'static str, &'static str)> {
    if app.confirm_cancel.is_some() {
        return vec![("y", "cancel pass"), ("any key", "keep")];
    }
    if app.confirm_leave_cancel.is_some() {
        return vec![("y", "cancel leave"), ("any key", "keep")];
    }
    if app.editing.is_some() {
        return vec![("↵", "save"), ("esc", "cancel"), ("ctrl+u", "clear")];
    }
    if let Some(form) = &app.od {
        if form.submitting {
            return vec![("esc", "close (keeps applying)")];
        }
        return match form.focus {
            OdFocus::Periods => vec![("space", "toggle"), ("↑↓", "period"), ("←→ tab", "type"), ("↵", "apply"), ("esc", "close")],
            OdFocus::Reason => vec![
                ("↵", "apply"),
                ("tab", "leave type"),
                ("↑↓", "periods"),
                ("ctrl+v", "paste"),
                ("ctrl+y", "copy"),
                ("esc", "close"),
            ],
        };
    }
    match app.view {
        View::Run => vec![("↵", "run"), ("←→", "date"), ("↑↓", "field"), ("?", "help"), ("q", "quit")],
        View::Passes => vec![("a", "approve"), ("c", "cancel"), ("r", "refresh"), ("?", "help"), ("q", "quit")],
        View::Leave => match app.lv.field {
            LeaveField::Reason => {
                vec![("↵", "next"), ("ctrl+s", "apply"), ("ctrl+v", "paste"), ("ctrl+y", "copy"), ("esc", "done")]
            }
            LeaveField::Periods => {
                vec![("space", "toggle"), ("a", "all"), ("↑↓", "period"), ("ctrl+s", "apply"), ("?", "help"), ("q", "quit")]
            }
            LeaveField::Submit => vec![("↵", "apply"), ("↓/l", "recent"), ("↑", "form"), ("?", "help"), ("q", "quit")],
            LeaveField::Recent => vec![("c", "cancel leave"), ("↑↓", "select"), ("esc", "form"), ("?", "help"), ("q", "quit")],
            f if f.is_date() => {
                vec![("←→", "±1 day"), ("e", "type date"), ("↑↓", "field"), ("ctrl+s", "apply"), ("?", "help"), ("q", "quit")]
            }
            _ => vec![("←→", "change"), ("↑↓", "field"), ("ctrl+s", "apply"), ("?", "help"), ("q", "quit")],
        },
        View::Timetable if app.tt_mode == TtMode::Week => vec![
            ("←→", "day"),
            ("w", "day view"),
            ("↵", "open day"),
            ("[ ]", "±week"),
            ("t", "today"),
            ("r", "refresh"),
            ("?", "help"),
            ("q", "quit"),
        ],
        View::Timetable => vec![
            ("←→", "day"),
            ("w", "week view"),
            ("[ ]", "±week"),
            ("t", "today"),
            ("r", "refresh"),
            ("?", "help"),
            ("q", "quit"),
        ],
        View::Attendance if app.att_log.is_some() => {
            let mut v = vec![("esc", "back"), ("f", "filter"), ("↑↓", "select"), ("?", "help"), ("q", "quit")];
            if app.selected_log_entry().is_some_and(|e| e.can_apply_od()) {
                v.insert(0, ("↵", "apply OD"));
            }
            v
        }
        View::Attendance => vec![("↵", "log"), ("↑↓", "subject"), ("r", "refresh"), ("?", "help"), ("q", "quit")],
        View::Defaults if app.defaults_field.is_time() => {
            vec![("←→", "±30m"), ("space", "AM/PM"), ("[ ]", "±15m"), ("?", "help"), ("q", "quit")]
        }
        View::Defaults => vec![("↑↓", "select"), ("←→/↵", "change"), ("x", "dry run"), ("?", "help"), ("q", "quit")],
    }
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    let area = Rect {
        x: area.x + 1,
        width: area.width.saturating_sub(2),
        ..area
    };
    let icon = if app.busy { spinner(app).to_string() } else { "●".to_string() };
    let color = tone_color(app.status.tone);
    let status_len = app.status.text.chars().count() as u16 + 2;
    // Leave the status at least half the line (all of it if it fits); drop optional
    // hints from the middle, always keeping the first one and the trailing help/quit.
    let want = status_len.min(area.width / 2) + 3;
    let mut hints_list = footer_hints(app);
    let build = |list: &[(&'static str, &'static str)]| {
        let mut spans: Vec<Span> = list.iter().flat_map(|(k, l)| key_hint(k, l)).collect();
        spans.pop();
        Line::from(spans)
    };
    let mut hints = build(&hints_list);
    while hints.width() as u16 + want > area.width && hints_list.len() > 3 {
        hints_list.remove(hints_list.len() - 3);
        hints = build(&hints_list);
    }
    let hints_w = hints.width() as u16;
    let room = area.width.saturating_sub(hints_w + 3) as usize;
    let status = Line::from(vec![
        Span::styled(format!("{icon} "), Style::default().fg(color)),
        Span::styled(
            truncate(&app.status.text, room.saturating_sub(2)),
            if app.status.tone == Tone::Info { soft() } else { Style::default().fg(color) },
        ),
    ]);
    frame.render_widget(Paragraph::new(status), area);
    frame.render_widget(Paragraph::new(hints).alignment(Alignment::Right), area);
}

// ───────────────────────────── run view ─────────────────────────────

fn summary_lines(app: &App, compact: bool) -> Vec<Line<'static>> {
    let cfg = &app.config;
    let (_, pass_name) = app.effective_pass_type();
    let dot = || Span::styled("  ·  ", muted());
    let check = |on: bool| {
        if on {
            Span::styled("✓", Style::default().fg(pal().ok))
        } else {
            Span::styled("✗", muted())
        }
    };
    let times = Span::raw(format!("{} – {}", cfg.from_time, cfg.to_time));
    let reason = Span::styled(format!("“{}”", truncate(&cfg.reason, 24)), soft());
    let approve_note = if cfg.auto_approve && !app.is_parent() { " (parent only)" } else { "" };
    let flags = vec![
        Span::raw("Auto-approve "),
        check(app.effective_auto_approve()),
        Span::styled(approve_note, muted()),
        dot(),
        Span::raw("Skip existing "),
        check(cfg.skip_existing),
    ];
    let filter = vec![
        Span::raw(cfg.day_filter.label()),
        dot(),
        Span::raw(cfg.apply_mode.label()),
    ];
    if compact {
        let mut l1 = vec![Span::styled(pass_name, strong()), dot(), times, dot(), reason];
        l1.truncate(5);
        let mut l2 = filter;
        l2.push(dot());
        l2.extend(flags);
        vec![Line::from(l1), Line::from(l2)]
    } else {
        vec![
            Line::from(Span::styled(pass_name, strong())),
            Line::from(vec![times, dot(), reason]),
            Line::from(filter),
            Line::from(flags),
        ]
    }
}

fn draw_date_row(frame: &mut Frame, app: &App, area: Rect, label: &str, field: RunField, target: EditTarget) {
    hit(app, area, Target::RunField(field));
    let focused = app.run_field == field;
    let value = if field == RunField::Start { &app.start_date } else { &app.end_date };
    let label_style = if focused { accent().add_modifier(Modifier::BOLD) } else { muted() };
    let mut spans = vec![
        Span::styled(if focused { "▸ " } else { "  " }, accent()),
        Span::styled(format!("{label:<7}"), label_style),
    ];
    if let Some(e) = app.editing.as_ref().filter(|e| e.target == target) {
        spans.push(Span::raw(" "));
        let rest = spans_then(frame, area, spans, 0);
        let field_area = Rect { width: rest.width.min(16), ..rest };
        hit(app, field_area, Target::EditInput);
        draw_input(frame, &e.input, field_area, false, true);
        let hint = Rect {
            x: field_area.right(),
            width: rest.width - field_area.width,
            ..rest
        };
        frame.render_widget(Paragraph::new(Span::styled("  17 Dec 2026", muted())), hint);
        return;
    }
    let arrows = if focused { accent() } else { muted() };
    let left_x = Line::from(spans.clone()).width() as u16;
    spans.push(Span::styled("‹ ", arrows));
    if let Ok(d) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        let long_fmt = d.format("%a, %-d %B %Y").to_string();
        let short_fmt = d.format("%a, %-d %b %Y").to_string();
        let suffix = if field == RunField::End
            && let Ok(s) = NaiveDate::parse_from_str(&app.start_date, "%Y-%m-%d")
        {
            let days = (d - s).num_days() + 1;
            format!("  ·  {days} day{}", if days == 1 { "" } else { "s" })
        } else {
            String::new()
        };
        // Prefix is "▸ Start  ‹ " + " ›" = 13 chars; use full month name when it fits cleanly.
        let display = if 13 + long_fmt.chars().count() + suffix.chars().count() <= area.width as usize {
            long_fmt
        } else {
            short_fmt
        };
        spans.push(Span::styled(display, if focused { strong() } else { Style::default() }));
        spans.push(Span::styled(" ›", arrows));
        if !suffix.is_empty() {
            spans.push(Span::styled(suffix, muted()));
        }
    } else {
        spans.push(Span::styled(
            value.to_string(),
            if focused { strong() } else { Style::default() },
        ));
        spans.push(Span::styled(" ›", arrows));
        spans.push(Span::styled("  invalid", Style::default().fg(pal().err)));
    }
    // `‹` and `›` step the date; the `›` sits right after the date text.
    let right_x = left_x + 2 + spans.get(date_text_index(&spans)).map_or(0, |s| s.width() as u16);
    hit(app, slice(area, left_x, 2), Target::RunStep(field, -1));
    hit(app, slice(area, right_x, 2), Target::RunStep(field, 1));
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// Index of the date text in a date row's spans (right after `‹ `).
fn date_text_index(spans: &[Span<'static>]) -> usize {
    spans.iter().position(|s| s.content == "‹ ").map_or(0, |i| i + 1)
}

fn run_button(app: &App) -> Line<'static> {
    let focused = app.run_field == RunField::Run;
    if app.busy && app.show_run_log {
        return Line::from(vec![
            Span::raw("  "),
            Span::styled(
                format!(" {} Running {}/{} ", spinner(app), app.progress_done, app.progress_total),
                Style::default().fg(pal().warn).add_modifier(Modifier::BOLD),
            ),
        ]);
    }
    let counts = app.plan_counts();
    let detail = match counts {
        Some(c) if c.actionable() == 0 => "nothing to do".to_string(),
        Some(c) => {
            let mut parts = Vec::new();
            if c.create > 0 {
                parts.push(format!("{} new", c.create));
            }
            if c.approve > 0 {
                parts.push(format!("{} to approve", c.approve));
            }
            parts.join(" · ")
        }
        None => "check dates".to_string(),
    };
    let btn_style = if focused {
        Style::default().fg(pal().text_on_accent).bg(pal().ok).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(pal().ok).add_modifier(Modifier::BOLD)
    };
    Line::from(vec![
        Span::styled(if focused { "▸ " } else { "  " }, accent()),
        Span::styled(" ▶ Run ", btn_style),
        Span::styled(format!("   {detail}"), muted()),
    ])
}

fn draw_run(frame: &mut Frame, app: &App, area: Rect) {
    let wide = area.width >= 100;
    let (controls, plan_area) = if wide {
        let [l, _, r] =
            Layout::horizontal([Constraint::Length(46), Constraint::Length(4), Constraint::Min(30)]).areas(area);
        (l, r)
    } else {
        let card_h = 4;
        let ctrl_h = 1 + card_h + 1 + 2 + 1 + 1 + 1;
        let [c, p] = Layout::vertical([Constraint::Length(ctrl_h), Constraint::Min(0)]).areas(area);
        (c, p)
    };
    draw_run_controls(frame, app, controls, !wide);
    if app.show_run_log && !app.run_log.is_empty() {
        draw_progress(frame, app, plan_area);
    } else {
        draw_plan(frame, app, plan_area);
    }
}

fn draw_run_controls(frame: &mut Frame, app: &App, area: Rect, compact: bool) {
    let card_lines = summary_lines(app, compact);
    let card_h = card_lines.len() as u16 + 2;
    let r = rows(area, &[1, card_h, 1, 1, 1, 1, 1]);

    heading(
        frame,
        r[0],
        "Defaults",
        Line::from(vec![Span::styled("6", soft().add_modifier(Modifier::BOLD)), Span::styled(" edit", muted())]),
    );
    hit(app, slice(r[0], r[0].width.saturating_sub(6), 6), Target::RunEditDefaults);
    let card = Paragraph::new(card_lines).block(
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(muted())
            .padding(Padding::horizontal(1)),
    );
    frame.render_widget(card, r[1]);

    draw_date_row(frame, app, r[3], "Start", RunField::Start, EditTarget::StartDate);
    draw_date_row(frame, app, r[4], "End", RunField::End, EditTarget::EndDate);
    frame.render_widget(Paragraph::new(run_button(app)), r[6]);
    hit(app, r[6], Target::RunField(RunField::Run));
    hit(app, slice(r[6], 2, 7), Target::RunButton);
}

fn badge(action: PlanAction) -> Span<'static> {
    match action {
        PlanAction::Create => Span::styled("READY", Style::default().fg(pal().ok).add_modifier(Modifier::BOLD)),
        PlanAction::Approve => Span::styled("APPROVE", Style::default().fg(pal().accent).add_modifier(Modifier::BOLD)),
        PlanAction::Done => Span::styled("DONE", muted()),
        PlanAction::Duplicate => Span::styled("AGAIN", Style::default().fg(pal().warn)),
    }
}

fn draw_plan(frame: &mut Frame, app: &App, area: Rect) {
    if area.height < 3 {
        return;
    }
    let plan = match app.planned_passes() {
        Ok(p) => p,
        Err(e) => {
            heading(frame, area, "Plan", Line::default());
            let r = rows(area, &[2]);
            frame.render_widget(Paragraph::new(Span::styled(e, Style::default().fg(pal().err))), r[1]);
            return;
        }
    };
    let auto = app.effective_auto_approve();
    let c = count_plan(&plan, auto, app.config.skip_existing);
    let mut summary = Vec::new();
    let mut push = |n: usize, label: &str, color: Color| {
        if n > 0 {
            if !summary.is_empty() {
                summary.push(Span::styled("  ·  ", muted()));
            }
            summary.push(Span::styled(format!("{n} {label}"), Style::default().fg(color)));
        }
    };
    push(c.create, "ready", pal().ok);
    push(c.approve, "approve", pal().accent);
    push(c.done, "done", pal().muted);
    heading(frame, area, "Plan", Line::from(summary));

    let list_area = Rect {
        y: area.y + 2,
        height: area.height.saturating_sub(2),
        ..area
    };
    if plan.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled("No dates match this range and day filter.", soft())),
            list_area,
        );
        return;
    }
    hit(app, area, Target::Scroll(ScrollZone::RunPlan));
    let capacity = list_area.height as usize;
    let overflow = plan.len() > capacity;
    let shown = if overflow { capacity.saturating_sub(1) } else { plan.len() };
    app.plan_capacity.set(shown.max(1));
    let scroll = app.plan_scroll.min(plan.len().saturating_sub(shown));

    let rows_vec: Vec<Row> = plan
        .iter()
        .skip(scroll)
        .take(shown)
        .map(|p| {
            let date = if p.date == p.end_date {
                p.date.format("%a %d %b").to_string()
            } else {
                format!("{} → {}", p.date.format("%a %d %b"), p.end_date.format("%a %d %b"))
            };
            let times = format!("{} → {}", app.config.from_time, app.config.to_time);
            let action = p.action(auto, app.config.skip_existing);
            let dim = action == PlanAction::Done;
            Row::new(vec![
                Cell::from(Span::styled(date, if dim { muted() } else { Style::default() })),
                Cell::from(Span::styled(times, if dim { muted() } else { soft() })),
                Cell::from(badge(action)),
            ])
        })
        .collect();
    let date_w = if app.config.apply_mode == crate::config::ApplyMode::SingleSpan { 25 } else { 11 };
    let table = Table::new(
        rows_vec,
        [Constraint::Length(date_w), Constraint::Min(10), Constraint::Length(7)],
    )
    .column_spacing(3);
    frame.render_widget(table, list_area);
    if overflow {
        let more = Rect {
            y: list_area.y + shown as u16,
            height: 1,
            ..list_area
        };
        let below = plan.len() - scroll - shown;
        let text = match (scroll, below) {
            (0, n) => format!("+ {n} more"),
            (up, 0) => format!("{up} above"),
            (up, n) => format!("+ {n} more  ·  {up} above"),
        };
        frame.render_widget(Paragraph::new(Span::styled(text, muted())), more);
    }
}

fn draw_progress(frame: &mut Frame, app: &App, area: Rect) {
    if area.height < 4 {
        return;
    }
    let right = if app.busy {
        Line::from(Span::styled(format!("{}/{}", app.progress_done, app.progress_total), soft()))
    } else {
        Line::from(vec![Span::styled("l", soft().add_modifier(Modifier::BOLD)), Span::styled(" back to plan", muted())])
    };
    heading(frame, area, if app.busy { "Running" } else { "Last run" }, right);
    let ratio = if app.progress_total > 0 {
        (app.progress_done as f64 / app.progress_total as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let r = rows(area, &[1, 1, 1, 1]);
    frame.render_widget(
        LineGauge::default()
            .ratio(ratio)
            .label("")
            .filled_style(Style::default().fg(if app.busy { pal().accent } else { pal().ok }))
            .unfilled_style(muted()),
        r[2],
    );
    let entries = app
        .run_log
        .iter()
        .map(|e| {
            let (icon, color) = match e.kind {
                LogKind::Info => ("·", pal().soft),
                LogKind::Success => ("✓", pal().ok),
                LogKind::Skipped => ("↷", pal().muted),
                LogKind::Error => ("✗", pal().err),
            };
            let style = if e.kind == LogKind::Error { Style::default().fg(pal().err) } else { Style::default() };
            (Span::styled(format!("{icon} "), Style::default().fg(color)), e.text.clone(), style)
        })
        .collect();
    app.run_log_capacity.set((r[4].height as usize).max(1));
    hit(app, area, Target::Scroll(ScrollZone::RunLog));
    if !app.busy {
        hit(app, slice(area, area.width.saturating_sub(14), 14), Target::RunBackToPlan);
    }
    draw_log_tail(frame, r[4], entries, app.run_log_scroll);
}

// ───────────────────────────── passes view ─────────────────────────────

fn status_badge(rec: &crate::api::GatepassRecord) -> Span<'static> {
    if rec.needs_parent_approval() {
        return Span::styled("● Pending", Style::default().fg(pal().warn).add_modifier(Modifier::BOLD));
    }
    let (txt, style) = match rec.status.as_str() {
        "APPRVD" => ("● Approved", Style::default().fg(pal().ok)),
        "CMPT" => ("● Completed", soft()),
        "SUB" => ("● Submitted", Style::default().fg(pal().warn)),
        "CNCL" => ("○ Cancelled", muted()),
        "EXP" => ("○ Expired", muted()),
        "REJ" => ("● Rejected", Style::default().fg(pal().err)),
        "" => ("○ Unknown", muted()),
        _ => ("● Other", soft()),
    };
    if txt == "● Other" {
        return Span::styled(format!("● {}", truncate(&rec.status, 9)), style);
    }
    Span::styled(txt, style)
}

fn time_span(rec: &crate::api::GatepassRecord) -> String {
    let from_t = rec.frdt.get(11..16).unwrap_or("");
    let to_t = rec.todt.get(11..16).unwrap_or("");
    let same_day = rec.frdt.get(..10) == rec.todt.get(..10);
    if same_day {
        format!("{from_t} → {to_t}")
    } else {
        let end = rec
            .todt
            .get(..10)
            .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
            .map(|d| d.format("%d %b").to_string())
            .unwrap_or_default();
        format!("{from_t} → {end} {to_t}")
    }
}

fn draw_passes(frame: &mut Frame, app: &App, area: Rect) {
    let pending = app.pending_count();
    let mut right = Vec::new();
    if pending > 0 {
        right.push(Span::styled(format!("{pending} pending"), Style::default().fg(pal().warn).add_modifier(Modifier::BOLD)));
        right.push(Span::styled("  ·  ", muted()));
    }
    right.push(Span::styled(format!("{} total", app.passes.len()), soft()));
    heading(frame, area, "Recent passes", Line::from(right));

    let body = Rect {
        y: area.y + 2,
        height: area.height.saturating_sub(2),
        ..area
    };
    if app.passes.is_empty() {
        let msg = if app.ctx.is_some() {
            "No gate passes yet — create some from the Run view."
        } else {
            "Not signed in — press ctrl+l."
        };
        frame.render_widget(Paragraph::new(Span::styled(msg, soft())), body);
        return;
    }

    let show_type = body.width >= 72;
    let detail_h = if body.height >= 8 { 2 } else { 0 };
    let table_area = Rect {
        height: body.height.saturating_sub(detail_h),
        ..body
    };
    let type_w: u16 = if body.width >= 100 { 22 } else { 16 };

    let mut header_cells = vec!["DATE", "TIME"];
    if show_type {
        header_cells.push("TYPE");
    }
    header_cells.extend(["REASON", "STATUS"]);
    let header = Row::new(header_cells.into_iter().map(|h| Cell::from(Span::styled(h, muted()))));

    let body_rows: Vec<Row> = app
        .passes
        .iter()
        .map(|r| {
            let inactive = !r.is_active();
            let base = if inactive { muted() } else { Style::default() };
            let name = if !r.pass_ty_nme.is_empty() { &r.pass_ty_nme } else { &r.pass_ty_code };
            let mut cells = vec![
                Cell::from(Span::styled(pass_date_label(r), base)),
                Cell::from(Span::styled(time_span(r), if inactive { muted() } else { soft() })),
            ];
            if show_type {
                cells.push(Cell::from(Span::styled(truncate(name, type_w as usize), base)));
            }
            cells.push(Cell::from(Span::styled(r.rson.clone(), base)));
            cells.push(Cell::from(status_badge(r)));
            Row::new(cells)
        })
        .collect();

    let mut widths = vec![Constraint::Length(10), Constraint::Length(20)];
    if show_type {
        widths.push(Constraint::Length(type_w));
    }
    widths.extend([Constraint::Min(6), Constraint::Length(11)]);

    let table = Table::new(body_rows, widths)
        .header(header)
        .column_spacing(2)
        .row_highlight_style(Style::default().bg(pal().highlight_bg).add_modifier(Modifier::BOLD))
        .highlight_symbol(Span::styled("▸ ", accent()));
    let mut state = TableState::default();
    state.select(Some(app.pass_idx.min(app.passes.len() - 1)));
    frame.render_stateful_widget(table, table_area, &mut state);
    hit(app, body, Target::Scroll(ScrollZone::Passes));
    table_row_hits(app, table_area, state.offset(), app.passes.len(), Target::PassRow);

    if detail_h > 0
        && let Some(rec) = app.passes.get(app.pass_idx)
    {
        let d = Rect {
            y: body.y + body.height - 1,
            height: 1,
            ..body
        };
        let mut spans = vec![Span::styled(format!("id {}", rec.id), muted())];
        if !rec.prnt_ap.is_empty() {
            spans.push(Span::styled(format!("  ·  parent {}", rec.prnt_ap), muted()));
        }
        if rec.needs_parent_approval() {
            spans.push(Span::styled("  ·  a approves this pass", soft()));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), d);
    }
}

/// Click regions for a `Table` with a one-line header drawn at `area` and scrolled to `offset`.
fn table_row_hits(app: &App, area: Rect, offset: usize, len: usize, target: fn(usize) -> Target) {
    let visible = area.height.saturating_sub(1) as usize;
    for (k, i) in (offset..len).take(visible).enumerate() {
        hit(app, row_at(area, area.y + 1 + k as u16), target(i));
    }
}

/// The `y …` / `any key …` buttons on the last line of a cancel confirmation.
fn confirm_hits(app: &App, screen: Rect, modal: Rect, yes_label: &str) {
    modal_hits(app, screen, modal);
    let line = row_at(modal, modal.y + 1 + 3);
    let content = Rect { x: modal.x + 2, width: modal.width.saturating_sub(4), ..line };
    let yes_w = 1 + 1 + yes_label.chars().count() as u16;
    hit(app, slice(content, 0, yes_w), Target::ConfirmYes);
    hit(app, slice(content, yes_w + 5, 15), Target::ConfirmNo);
}

/// `Cancel the pass for Sat 19 Dec?` — the confirmation modal over the Passes view.
fn draw_cancel_confirm(frame: &mut Frame, app: &App, rec: &crate::api::GatepassRecord, area: Rect) {
    let detail = format!("{}  ·  {}", time_span(rec), truncate(&rec.rson, 28));
    let lines = vec![
        Line::from(Span::styled(format!("Cancel the pass for {}?", pass_date_label(rec)), strong())),
        Line::from(Span::styled(detail, muted())),
        Line::default(),
        Line::from(vec![
            Span::styled("y", Style::default().fg(pal().err).add_modifier(Modifier::BOLD)),
            Span::styled(" cancel pass     ", muted()),
            Span::styled("any key", soft().add_modifier(Modifier::BOLD)),
            Span::styled(" keep it", muted()),
        ]),
    ];
    let modal = draw_modal(frame, area, Line::from(Span::styled(" cancel pass ", soft())), Style::default().fg(pal().warn), lines, 0);
    confirm_hits(app, frame.area(), modal, "cancel pass");
}

// ───────────────────────────── defaults view ─────────────────────────────

/// The selected From/To time: `◂  1:00 AM ▸`, followed by a time-of-day track.
fn draw_time_stepper(frame: &mut Frame, area: Rect, t: chrono::NaiveTime) {
    let chip = Style::default().bg(pal().chip_bg).add_modifier(Modifier::BOLD);
    let spans = vec![
        Span::styled("◂ ", accent()),
        Span::styled(format!(" {:>5} ", t.format("%-I:%M")), chip),
        Span::styled(format!("{} ", t.format("%p")), chip.fg(pal().accent_alt)),
        Span::styled(" ▸", accent()),
    ];
    let rest = spans_then(frame, area, spans, 3);
    if rest.width >= 8 {
        let mins = f64::from(t.hour() * 60 + t.minute());
        frame.render_widget(track(mins, 1439.0), Rect { width: rest.width.min(24), ..rest });
    }
}

/// Text-only values (cyclers, notes); checkboxes, the time stepper and editors are drawn in `draw_defaults_row`.
fn defaults_value(app: &App, f: DefaultsField, selected: bool) -> Vec<Span<'static>> {
    let cfg = &app.config;
    let cycler = |text: String| -> Vec<Span<'static>> {
        if selected {
            vec![
                Span::styled("‹ ", Style::default().fg(pal().accent_alt)),
                Span::styled(text, strong()),
                Span::styled(" ›", Style::default().fg(pal().accent_alt)),
            ]
        } else {
            vec![Span::raw(text)]
        }
    };
    match f {
        DefaultsField::PassType => {
            let mut v = cycler(truncate(&cfg.pass_name, 26));
            if app.pass_types.is_empty() && selected {
                v.push(Span::styled("  sign in first", muted()));
            }
            v
        }
        DefaultsField::RangeDays => {
            let n = cfg.default_range_days;
            cycler(format!("{n} day{}", if n == 1 { "" } else { "s" }))
        }
        DefaultsField::MinAttendance => cycler(format!("{}%", cfg.min_attendance_pct)),
        DefaultsField::FromTime | DefaultsField::ToTime => {
            let raw = if f == DefaultsField::FromTime { &cfg.from_time } else { &cfg.to_time };
            let Ok(t) = parse_flexible_time(raw) else {
                return vec![Span::styled(format!("{raw}  invalid"), Style::default().fg(pal().err))];
            };
            let mut v = vec![Span::raw(t.format("%-I:%M %p").to_string())];
            if f == DefaultsField::ToTime
                && let Ok(from) = parse_flexible_time(&cfg.from_time)
            {
                let mins = (t - from).num_minutes();
                if mins > 0 {
                    v.push(Span::styled(format!("  ·  {} window", fmt_minutes(mins)), muted()));
                } else if cfg.apply_mode == crate::config::ApplyMode::PerDay {
                    v.push(Span::styled("  ·  before From time", Style::default().fg(pal().warn)));
                }
            }
            v
        }
        DefaultsField::Reason => vec![Span::raw(format!("“{}”", truncate(&cfg.reason, 28)))],
        DefaultsField::DayFilter => cycler(cfg.day_filter.label().to_string()),
        DefaultsField::Mode => cycler(cfg.apply_mode.label().to_string()),
        DefaultsField::Theme => {
            let mut v = cycler(cfg.theme.label().to_string());
            v.push(Span::raw("  "));
            v.extend(theme_swatch(cfg.theme));
            v
        }
        DefaultsField::AutoApprove | DefaultsField::SkipExisting | DefaultsField::Cron => Vec::new(),
        DefaultsField::DryRun => vec![Span::styled("preview the next weekly run", muted())],
        DefaultsField::CronLog => {
            let shown = app.show_cron_output && !app.cron_output_is_dry_run;
            vec![Span::styled(if shown { "hide" } else { "show" }, soft())]
        }
    }
}

/// Five `●` dots in the theme's accent / ok / warn / err / muted colours.
fn theme_swatch(theme: Theme) -> Vec<Span<'static>> {
    let p = theme.palette();
    [p.accent, p.ok, p.warn, p.err, p.muted]
        .into_iter()
        .map(|c| Span::styled("●", Style::default().fg(c)))
        .collect()
}

fn draw_defaults_row(frame: &mut Frame, app: &App, f: DefaultsField, area: Rect) {
    hit(app, area, Target::DefaultsRow(f));
    let cfg = &app.config;
    let selected = app.defaults_field == f;
    let label_style = if selected { accent().add_modifier(Modifier::BOLD) } else { soft() };
    let label = vec![
        Span::styled(if selected { "▸ " } else { "  " }, accent()),
        Span::styled(format!("{:<17}", f.label()), label_style),
    ];
    let value = spans_then(frame, area, label, 0);
    if let Some(e) = app.editing.as_ref().filter(|e| e.target == EditTarget::Setting(f)) {
        let field = Rect { width: value.width.min(30), ..value };
        hit(app, field, Target::EditInput);
        draw_input(frame, &e.input, field, false, true);
        return;
    }
    let (checked, note) = match f {
        DefaultsField::AutoApprove => {
            (cfg.auto_approve, if cfg.auto_approve && !app.is_parent() { "  needs parent login" } else { "" })
        }
        DefaultsField::SkipExisting => (cfg.skip_existing, ""),
        DefaultsField::Cron => (app.cron_status.enabled, ""),
        DefaultsField::FromTime | DefaultsField::ToTime if selected => {
            let raw = if f == DefaultsField::FromTime { &cfg.from_time } else { &cfg.to_time };
            match parse_flexible_time(raw) {
                Ok(t) => {
                    draw_time_stepper(frame, value, t);
                    // `◂ ` · ` 1:00 ` · `AM ` · ` ▸` — fixed widths.
                    hit(app, slice(value, 0, 2), Target::DefaultsStep(f, -1));
                    hit(app, slice(value, 9, 3), Target::DefaultsMeridiem(f));
                    hit(app, slice(value, 12, 2), Target::DefaultsStep(f, 1));
                }
                Err(_) => frame.render_widget(Paragraph::new(Line::from(defaults_value(app, f, selected))), value),
            }
            return;
        }
        _ => {
            let spans = defaults_value(app, f, selected);
            if selected && spans.first().is_some_and(|s| s.content == "‹ ") {
                let text_w = spans.get(1).map_or(0, |s| s.width() as u16);
                hit(app, slice(value, 0, 2), Target::DefaultsStep(f, -1));
                hit(app, slice(value, 2 + text_w, 2), Target::DefaultsStep(f, 1));
            }
            let rest = spans_then(frame, value, spans, 2);
            if f == DefaultsField::RangeDays {
                let (_, end) = cfg.default_dates(app.today);
                let note = Span::styled(format!("→ {}", end.format("%a %d %b")), muted());
                let rest = if selected && rest.width >= 24 {
                    let w = rest.width.min(40) - 14;
                    frame.render_widget(track(cfg.default_range_days as f64, MAX_RANGE_DAYS as f64), Rect { width: w, ..rest });
                    Rect { x: rest.x + w + 2, width: rest.width - w - 2, ..rest }
                } else {
                    rest
                };
                frame.render_widget(Paragraph::new(note), rest);
            } else if f == DefaultsField::MinAttendance && selected && rest.width >= 10 {
                let w = rest.width.min(24);
                frame.render_widget(track(f64::from(cfg.min_attendance_pct), 100.0), Rect { width: w, ..rest });
            }
            return;
        }
    };
    let label = Line::from(vec![
        Span::styled(if checked { "On" } else { "Off" }, if checked { Style::default() } else { muted() }),
        Span::styled(note, muted()),
    ]);
    // `[✓] On` — the box and its label.
    hit(app, slice(value, 0, 4 + label.width() as u16), Target::DefaultsToggle(f));
    frame.render_widget(checkbox(label, checked, selected), value);
}

fn draw_cron_output(frame: &mut Frame, app: &App, out: Rect) {
    let (title, src): (&str, &[String]) = if app.cron_output_is_dry_run {
        ("Dry run", &app.cron_output)
    } else {
        ("cron.log", &app.cron_status.log_tail)
    };
    heading(
        frame,
        out,
        title,
        Line::from(vec![Span::styled("l", soft().add_modifier(Modifier::BOLD)), Span::styled(" hide", muted())]),
    );
    let inner = Rect {
        y: out.y + 2,
        height: out.height.saturating_sub(2),
        ..out
    };
    if src.is_empty() {
        frame.render_widget(Paragraph::new(Span::styled("Nothing logged yet.", muted())), inner);
        return;
    }
    let entries = src
        .iter()
        .map(|l| {
            let color = if l.contains("FAIL") || l.contains("ERROR") || l.contains("WARN") {
                pal().err
            } else if l.contains("SKIP") {
                pal().muted
            } else if l.contains(" OK ") || l.contains("APPR") || l.contains("WOULD") {
                pal().ok
            } else {
                pal().soft
            };
            (Span::raw(""), l.trim().to_string(), Style::default().fg(color))
        })
        .collect();
    draw_log_tail(frame, inner, entries, 0);
}

/// Rows of the Defaults view's two sections. Narrow terminals stack them; when even that is
/// too tall (80×24 has 20 body rows for 13 + 1 + 7) the cron heading's spacer goes first,
/// then the gap between the sections, and only then does the settings list scroll.
struct DefaultsLayout {
    left: Rect,
    right: Rect,
    /// Blank row between "Weekly auto-run" and its first row.
    cron_gap: bool,
}

const DEFAULTS_CRON_ROWS: u16 = 6;

fn defaults_layout(area: Rect) -> DefaultsLayout {
    let settings_h = 2 + DefaultsField::SETTINGS.len() as u16;
    if area.width >= 110 {
        let [l, _, r] =
            Layout::horizontal([Constraint::Length(58), Constraint::Length(3), Constraint::Min(30)]).areas(area);
        return DefaultsLayout { left: l, right: r, cron_gap: true };
    }
    let cron_gap = area.height > settings_h + 1 + DEFAULTS_CRON_ROWS;
    let cron_h = DEFAULTS_CRON_ROWS + u16::from(cron_gap);
    let section_gap = u16::from(area.height > settings_h + cron_h);
    let left_h = settings_h.min(area.height.saturating_sub(cron_h + section_gap)).max(3.min(area.height));
    let [l, _, r] =
        Layout::vertical([Constraint::Length(left_h), Constraint::Length(section_gap), Constraint::Min(0)]).areas(area);
    DefaultsLayout { left: l, right: r, cron_gap }
}

/// The settings rows that fit in `list`, scrolled so the selected one stays visible, plus a
/// scrollbar when some are hidden.
fn draw_settings_list(frame: &mut Frame, app: &App, list: Rect) {
    let all = &DefaultsField::SETTINGS;
    let visible = (list.height as usize).min(all.len());
    if visible == 0 {
        return;
    }
    let overflow = visible < all.len();
    let offset = all
        .iter()
        .position(|&f| f == app.defaults_field)
        .map_or(0, |i| (i + 1).saturating_sub(visible))
        .min(all.len() - visible);
    let rows_area = Rect { width: list.width.saturating_sub(u16::from(overflow)), ..list };
    let r = rows(rows_area, &vec![1; visible]);
    for (&f, &row) in all[offset..offset + visible].iter().zip(&r) {
        draw_defaults_row(frame, app, f, row);
    }
    if overflow {
        let mut state = ScrollbarState::new(all.len() - visible + 1).position(offset);
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None)
                .track_style(muted())
                .thumb_style(accent()),
            list,
            &mut state,
        );
    }
}

fn draw_defaults(frame: &mut Frame, app: &App, area: Rect) {
    hit(app, area, Target::Scroll(ScrollZone::Defaults));
    let DefaultsLayout { left, right, cron_gap } = defaults_layout(area);
    let cron_h = DEFAULTS_CRON_ROWS + u16::from(cron_gap);
    let in_cron = DefaultsField::CRON.contains(&app.defaults_field);
    // Below the cron rows when there is room; otherwise (narrow, short terminals) the output
    // takes the settings' place while a cron row is selected.
    let below = Rect {
        y: right.y + cron_h + 1,
        height: right.height.saturating_sub(cron_h + 1),
        ..right
    };
    let show_out = app.show_cron_output;
    if show_out && below.height >= 4 {
        draw_cron_output(frame, app, below);
    }
    if show_out && below.height < 4 && in_cron {
        draw_cron_output(frame, app, left);
    } else {
        heading(frame, left, "Defaults", Line::from(Span::styled("changes save automatically", muted())));
        draw_settings_list(frame, app, body_below(left, 2));
    }

    // Weekly auto-run
    let mut r = rows(right, &vec![1; cron_h as usize]);
    if !cron_gap {
        // No spacer: an empty stand-in keeps the indices below, and every row moves up one.
        r.insert(1, Rect::default());
    }
    heading(frame, r[0], "Weekly auto-run", Line::from(Span::styled("Thu 2:00 PM IST", muted())));
    draw_defaults_row(frame, app, DefaultsField::Cron, r[2]);
    let (thu, from, to) = cron::next_run_window();
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw("  "),
            Span::styled(format!("{:<17}", "Next run"), soft()),
            Span::raw(thu.format("%a %d %b").to_string()),
            Span::styled(
                format!("  ·  {} → {}", from.format("%a %d"), to.format("%a %d")),
                muted(),
            ),
        ])),
        r[3],
    );
    draw_defaults_row(frame, app, DefaultsField::DryRun, r[4]);
    draw_defaults_row(frame, app, DefaultsField::CronLog, r[5]);
    let creds_note = if app.cron_status.has_saved_creds {
        "Uses the defaults above · sign-in saved"
    } else {
        "Uses the defaults above · needs remembered sign-in"
    };
    frame.render_widget(Paragraph::new(Span::styled(format!("  {creds_note}"), muted())), r[6]);
}

// ───────────────────────────── lazy-load states ─────────────────────────────

/// A quiet, centred message for empty / loading / error states.
fn empty_state(frame: &mut Frame, area: Rect, lines: Vec<Line<'static>>) {
    if area.height == 0 {
        return;
    }
    let n = lines.len() as u16 + 1;
    let top = area.height.saturating_sub(n) / 3;
    let r = Rect {
        y: area.y + top,
        height: area.height - top,
        ..area
    };
    frame.render_widget(
        Paragraph::new(lines).alignment(Alignment::Center).wrap(ratatui::widgets::Wrap { trim: true }),
        r,
    );
}

/// Renders the non-ready states shared by Timetable and Attendance.
fn draw_fetch_state<T>(frame: &mut Frame, app: &App, area: Rect, state: &Fetch<'_, T>, noun: &str) {
    let w = area.width as usize;
    let lines = match state {
        Fetch::NotSignedIn => vec![
            Line::from(Span::styled("Not signed in", strong())),
            Line::default(),
            Line::from(Span::styled("Press ctrl+l to sign in.", muted())),
        ],
        Fetch::NeedsResignIn => vec![
            Line::from(Span::styled("One more sign-in needed", strong())),
            Line::default(),
            Line::from(Span::styled("Press Ctrl+L to re-sign in once to load program metadata.", soft())),
            Line::from(Span::styled("Use email & password — sessions saved by older versions lack it.", muted())),
        ],
        Fetch::Loading => vec![Line::from(vec![
            Span::styled(format!("{} ", spinner(app)), accent()),
            Span::styled(format!("Loading {noun}…"), soft()),
        ])],
        Fetch::Failed(e) => vec![
            Line::from(Span::styled(format!("Couldn't load {noun}"), Style::default().fg(pal().err).add_modifier(Modifier::BOLD))),
            Line::default(),
            Line::from(Span::styled(truncate(e, w.saturating_mul(2).max(20)), muted())),
            Line::default(),
            Line::from(vec![Span::styled("r", soft().bold()), Span::styled(" try again", muted())]),
        ],
        Fetch::Ready(_) => return,
    };
    empty_state(frame, area, lines);
}

fn body_below(area: Rect, offset: u16) -> Rect {
    Rect {
        y: area.y + offset.min(area.height),
        height: area.height.saturating_sub(offset),
        ..area
    }
}

// ───────────────────────────── timetable view ─────────────────────────────

fn day_tag(date: NaiveDate, today: NaiveDate) -> Span<'static> {
    match (date - today).num_days() {
        0 => Span::styled("Today", accent().add_modifier(Modifier::BOLD)),
        1 => Span::styled("Tomorrow", soft()),
        -1 => Span::styled("Yesterday", soft()),
        n if n > 0 => Span::styled(format!("in {n} days"), muted()),
        n => Span::styled(format!("{} days ago", -n), muted()),
    }
}

fn timetable_summary(day: &DayTimetable, wide: bool) -> Line<'static> {
    if day.periods.is_empty() {
        return Line::from(Span::styled(if day.is_holiday() { "Holiday" } else { "Free day" }, muted()));
    }
    let live = day.active_periods().count();
    let cancelled = day.periods.len() - live;
    let mut parts = vec![format!("{live} class{}", if live == 1 { "" } else { "es" })];
    if cancelled > 0 {
        parts.push(format!("{cancelled} cancelled"));
    }
    if wide && day.attended() > 0 {
        parts.push(format!("{} attended", day.attended()));
    }
    let total = day.total_minutes();
    if total > 0 && (wide || cancelled == 0) {
        parts.push(fmt_minutes(total));
    }
    Line::from(Span::styled(parts.join("  ·  "), muted()))
}

fn period_time_label(p: &Period) -> String {
    match (p.start_time(), p.end_time()) {
        (Some(s), Some(e)) => fmt_range(s, e),
        (Some(s), None) => fmt_clock(s),
        _ => "—".to_string(),
    }
}

/// `Period 1 · 50m` (second line of the time column).
fn period_sub_label(p: &Period) -> String {
    [p.period_name.clone(), p.duration_min().map(fmt_minutes).unwrap_or_default()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn period_badges(p: &Period, hl: Option<Highlight>) -> Line<'static> {
    let mut spans = Vec::new();
    if p.is_cancelled() {
        spans.push(Span::styled("CANCELLED", Style::default().fg(pal().err)));
        return Line::from(spans);
    }
    match hl {
        Some(Highlight::Now(_)) => spans.push(pill("NOW", pal().accent)),
        Some(Highlight::Next(_)) => spans.push(Span::styled("NEXT", accent().add_modifier(Modifier::BOLD))),
        None => {}
    }
    if p.attendance_saved {
        if !spans.is_empty() {
            spans.push(Span::raw(" "));
        }
        spans.push(pill("✓ Attended", pal().ok));
    }
    Line::from(spans)
}

fn draw_period(view: &mut ScrollView, p: &Period, hl: Option<Highlight>, past: bool, area: Rect, time_w: usize) {
    let cancelled = p.is_cancelled();
    let badges = period_badges(p, hl);
    let badge_w = badges.width();
    let bar_style = if hl.is_some() { accent() } else { muted() };
    let time_style = match (hl, cancelled || past) {
        (Some(_), _) => accent().add_modifier(Modifier::BOLD),
        (None, true) => muted(),
        (None, false) => Style::default(),
    };
    let title_style = if cancelled { muted() } else { strong() };
    let text_w = (area.width as usize).saturating_sub(time_w + 4);

    let title_room = text_w.saturating_sub(if badge_w > 0 { badge_w + 2 } else { 0 });
    let line1 = Line::from(vec![
        Span::styled(format!("{:<time_w$}", period_time_label(p)), time_style),
        Span::styled(" ┃  ", bar_style),
        Span::styled(truncate(p.title(), title_room), title_style),
    ]);
    let sub_left = period_sub_label(p);
    let details = p.details();
    let line2 = Line::from(vec![
        Span::styled(format!("{:<time_w$}", truncate(&sub_left, time_w)), muted()),
        Span::styled(" ┃  ", bar_style),
        Span::styled(truncate(&details, text_w), if cancelled { muted() } else { soft() }),
    ]);
    let r1 = Rect { height: 1, ..area };
    view.render_widget(Paragraph::new(line1), r1);
    view.render_widget(Paragraph::new(badges).alignment(Alignment::Right), r1);
    view.render_widget(Paragraph::new(line2), Rect { y: area.y + 1, height: 1, ..area });
}

fn holiday_line(day: &DayTimetable) -> Line<'static> {
    let h = &day.holidays[0];
    let mut spans = vec![pill("HOLIDAY", pal().warn), Span::raw("  ")];
    spans.push(Span::styled(if h.title.is_empty() { h.event_type.clone() } else { h.title.clone() }, strong()));
    if !h.title.is_empty() && !h.event_type.is_empty() {
        spans.push(Span::styled(format!("  ·  {}", h.event_type), muted()));
    }
    if day.holidays.len() > 1 {
        spans.push(Span::styled(format!("  ·  +{} more", day.holidays.len() - 1), muted()));
    }
    Line::from(spans)
}

fn draw_day(frame: &mut Frame, app: &App, day: &DayTimetable, area: Rect) {
    let mut area = area;
    if day.is_holiday() {
        if day.periods.is_empty() {
            let h = &day.holidays[0];
            let title = if h.title.is_empty() { "Holiday".to_string() } else { h.title.clone() };
            let sub = [h.event_type.as_str(), h.working_type.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("  ·  ");
            let mut lines = vec![
                Line::from(vec![pill("HOLIDAY", pal().warn), Span::raw("  "), Span::styled(title, strong())]),
                Line::default(),
            ];
            if !sub.is_empty() {
                lines.push(Line::from(Span::styled(sub, soft())));
            }
            for extra in day.holidays.iter().skip(1) {
                lines.push(Line::from(Span::styled(extra.title.clone(), muted())));
            }
            lines.push(Line::from(Span::styled("No classes today — enjoy the break.", muted())));
            empty_state(frame, area, lines);
            return;
        }
        frame.render_widget(Paragraph::new(holiday_line(day)), Rect { height: 1, ..area });
        area = body_below(area, 2);
    }
    if day.periods.is_empty() {
        empty_state(
            frame,
            area,
            vec![
                Line::from(Span::styled("No classes scheduled for this day.", soft())),
                Line::default(),
                Line::from(Span::styled("← → browse days  ·  t today", muted())),
            ],
        );
        return;
    }

    // Two lines per class, a blank line between them when everything fits that way;
    // longer days scroll (by whole classes) in a scroll view with a scrollbar.
    let n = day.periods.len();
    let h = area.height as usize;
    let per = if n * 3 - 1 <= h { 3 } else { 2 };
    let content_h = n * per - (per - 2);
    let cap = if content_h <= h { n } else { (h / per).max(1) };
    app.tt_capacity.set(cap);
    let scroll = app.tt_scroll.min(n.saturating_sub(cap));
    let time_w = day
        .periods
        .iter()
        .map(|p| period_time_label(p).chars().count().max(period_sub_label(p).chars().count()))
        .max()
        .unwrap_or(14)
        .clamp(12, 20);
    let highlight = app.tt_highlight();
    let now = app.now();
    let is_today = app.tt_date == now.date();
    let (mut view, width) = scroll_view(area, content_h);
    for (i, p) in day.periods.iter().enumerate() {
        let hl = highlight.filter(|h| matches!(h, Highlight::Now(j) | Highlight::Next(j) if *j == i));
        let past = is_today && p.end_time().is_some_and(|e| e <= now.time());
        let r = Rect::new(0, (i * per) as u16, width, 2);
        draw_period(&mut view, p, hl, past, r, time_w);
    }
    let mut state = ScrollViewState::with_offset(Position::new(0, (scroll * per) as u16));
    frame.render_stateful_widget(view, area, &mut state);
}

/// `Day · Week  w`, the active layout as a pill.
fn mode_switcher(mode: TtMode) -> Vec<Span<'static>> {
    let tab = |label: &str, active: bool| {
        if active { pill(label, pal().accent) } else { Span::styled(format!(" {label} "), muted()) }
    };
    vec![
        tab("Day", mode == TtMode::Day),
        Span::styled("·", muted()),
        tab("Week", mode == TtMode::Week),
        Span::styled("  w", soft().add_modifier(Modifier::BOLD)),
    ]
}

/// The timetable's top line: date navigation on the left; summary and the Day/Week switcher on
/// the right. Optional parts (`extra` on the left, then the long summary, then any summary)
/// are dropped, in that order of preference, until everything fits on one line.
fn draw_tt_header(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    nav: Vec<Span<'static>>,
    extra: Vec<Span<'static>>,
    summaries: &[Line<'static>],
) {
    let top = Rect { height: 1, ..area };
    let switch = mode_switcher(app.tt_mode);
    let right_for = |summary: Option<&Line<'static>>| {
        let mut spans: Vec<Span<'static>> = summary.map(|l| l.spans.clone()).unwrap_or_default();
        if !spans.is_empty() {
            spans.push(Span::raw("   "));
        }
        spans.extend(switch.iter().cloned());
        Line::from(spans)
    };
    let nav_w = Line::from(nav.clone()).width();
    let extra_w = Line::from(extra.clone()).width();
    // Keep `extra` with every summary first, then every summary without it, then no summary.
    let shown: Vec<&Line<'static>> = summaries.iter().filter(|l| l.width() > 0).collect();
    let mut choices = [true, false]
        .into_iter()
        .flat_map(|x| shown.iter().map(move |s| (x, Some(*s))))
        .chain([(true, None), (false, None)]);
    let (with_extra, summary) = choices
        .find(|(x, s)| nav_w + if *x { extra_w } else { 0 } + right_for(*s).width() + 3 <= area.width as usize)
        .unwrap_or((false, None));
    // `◂  date  ▸` step; the switcher's `Day` / `Week` pick a layout and `w` toggles it.
    let date_w = nav.get(1).map_or(0, |s| s.width() as u16);
    hit(app, slice(top, 0, 3), Target::TtStep(-1));
    hit(app, slice(top, 3 + date_w, 3), Target::TtStep(1));
    let switch_w: Vec<u16> = switch.iter().map(|s| s.width() as u16).collect();
    let mut x = top.width.saturating_sub(switch_w.iter().sum());
    // ` Day ` `·` ` Week ` `  w` — the dot between them does nothing.
    for (w, target) in switch_w.iter().zip([
        Some(Target::TtMode(TtMode::Day)),
        None,
        Some(Target::TtMode(TtMode::Week)),
        Some(Target::TtToggle),
    ]) {
        if let Some(target) = target {
            hit(app, slice(top, x, *w), target);
        }
        x += w;
    }

    let mut left = nav;
    if with_extra {
        left.extend(extra);
    }
    frame.render_widget(Paragraph::new(Line::from(left)), top);
    frame.render_widget(Paragraph::new(right_for(summary)).alignment(Alignment::Right), top);
}

fn draw_timetable(frame: &mut Frame, app: &App, area: Rect) {
    hit(app, area, Target::Scroll(ScrollZone::Timetable));
    match app.tt_mode {
        TtMode::Day => draw_day_mode(frame, app, area),
        TtMode::Week => draw_week_mode(frame, app, area),
    }
}

fn refreshing_line(app: &App) -> Line<'static> {
    Line::from(vec![Span::styled(format!("{} ", spinner(app)), accent()), Span::styled("refreshing", muted())])
}

fn draw_day_mode(frame: &mut Frame, app: &App, area: Rect) {
    let date = app.tt_date;
    let today = app.now().date();
    let wide = area.width >= 100;
    let nav = vec![
        Span::styled("◂  ", accent()),
        Span::styled(date.format("%a, %-d %b %Y").to_string(), strong()),
        Span::styled("  ▸", accent()),
        Span::raw("   "),
        day_tag(date, today),
    ];
    let mut extra = Vec::new();
    if matches!(date.weekday(), Weekday::Sat | Weekday::Sun) && (date - today).num_days().abs() > 1 {
        extra.push(Span::styled("  ·  weekend", muted()));
    }
    let state = app.timetable_state();
    let refreshing = app.tt_inflight.contains(&date) && matches!(state, Fetch::Ready(_));
    let summaries = match &state {
        _ if refreshing => vec![refreshing_line(app)],
        Fetch::Ready(day) => vec![timetable_summary(day, wide), timetable_summary(day, false)],
        _ => Vec::new(),
    };
    draw_tt_header(frame, app, area, nav, extra, &summaries);

    let body = body_below(area, 2);
    match &state {
        Fetch::Ready(day) => draw_day(frame, app, day, body),
        other => draw_fetch_state(frame, app, body, other, "the timetable"),
    }
}

// ───────────────────────────── week grid ─────────────────────────────

/// `14 – 20 Dec 2026`, `30 Nov – 6 Dec 2026`, `28 Dec 2026 – 3 Jan 2027`.
fn week_range_label(monday: NaiveDate) -> String {
    let sunday = monday + chrono::Duration::days(6);
    let left = if monday.year() != sunday.year() {
        monday.format("%-d %b %Y")
    } else if monday.month() != sunday.month() {
        monday.format("%-d %b")
    } else {
        monday.format("%-d")
    };
    format!("{left} – {}", sunday.format("%-d %b %Y"))
}

fn week_tag(monday: NaiveDate, today: NaiveDate) -> Span<'static> {
    match (monday - week_monday(today)).num_days() / 7 {
        0 => Span::styled("This week", accent().add_modifier(Modifier::BOLD)),
        1 => Span::styled("Next week", soft()),
        -1 => Span::styled("Last week", soft()),
        n if n > 0 => Span::styled(format!("in {n} weeks"), muted()),
        n => Span::styled(format!("{} weeks ago", -n), muted()),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `12 classes · 1 cancelled · 2 holidays` (long) or `12 classes` (short).
fn week_summaries(week: &WeekTimetable) -> Vec<Line<'static>> {
    if week.is_empty() {
        return vec![Line::from(Span::styled("Free week", muted()))];
    }
    let mut parts = vec![plural(week.class_count(), "class", "classes")];
    if week.cancelled_count() > 0 {
        parts.push(format!("{} cancelled", week.cancelled_count()));
    }
    if week.holiday_days() > 0 {
        parts.push(plural(week.holiday_days(), "holiday", "holidays"));
    }
    let long = Line::from(Span::styled(parts.join("  ·  "), muted()));
    let short = Line::from(Span::styled(parts[0].clone(), muted()));
    vec![long, short]
}

fn draw_week_mode(frame: &mut Frame, app: &App, area: Rect) {
    let monday = week_monday(app.tt_date);
    let today = app.now().date();
    let nav = vec![
        Span::styled("◂  ", accent()),
        Span::styled(week_range_label(monday), strong()),
        Span::styled("  ▸", accent()),
    ];
    let extra = vec![Span::raw("   "), week_tag(monday, today)];
    let state = app.week_state();
    let refreshing = app.wk_inflight.contains(&monday) && matches!(state, Fetch::Ready(_));
    let summaries = match &state {
        _ if refreshing => vec![refreshing_line(app)],
        Fetch::Ready(week) => week_summaries(week),
        _ => Vec::new(),
    };
    draw_tt_header(frame, app, area, nav, extra, &summaries);

    let body = body_below(area, 2);
    match &state {
        Fetch::Ready(week) => draw_week(frame, app, week, body),
        other => draw_fetch_state(frame, app, body, other, "the week"),
    }
}

/// Where the grid's columns sit (x offsets relative to the grid's left edge).
struct WeekColumns {
    time_w: u16,
    first_x: u16,
    col_w: u16,
}

impl WeekColumns {
    fn new(width: u16, time_w: u16, days: usize) -> Self {
        let first_x = time_w + 2;
        let col_w = (width.saturating_sub(first_x) / days.max(1) as u16).max(2);
        Self { time_w, first_x, col_w }
    }

    /// The text width of a day cell (one column of air on its right).
    fn cell_w(&self) -> usize {
        self.col_w.saturating_sub(1).max(1) as usize
    }

    fn cell(&self, i: usize, y: u16, origin_x: u16) -> Rect {
        Rect::new(origin_x + self.first_x + i as u16 * self.col_w, y, self.cell_w() as u16, 1)
    }
}

/// `▸ Thu 17 ●` — the selected day gets the arrow, today the dot; markers tighten, then drop,
/// when the column is narrow.
fn week_day_header(date: NaiveDate, selected: bool, today: bool, holiday: bool, w: usize) -> Line<'static> {
    let label = date.format("%a %-d").to_string();
    let style = if selected {
        accent().add_modifier(Modifier::BOLD)
    } else if holiday {
        Style::default().fg(pal().warn)
    } else if today {
        Style::default().fg(pal().ok).add_modifier(Modifier::BOLD)
    } else {
        soft()
    };
    let mut pre = if selected { "▸ " } else { "" };
    let mut post = if today { " ●" } else { "" };
    let n = |p: &str, q: &str| p.chars().count() + label.chars().count() + q.chars().count();
    if n(pre, post) > w {
        pre = pre.trim_end();
        post = post.trim_start();
    }
    if n(pre, post) > w {
        post = "";
    }
    if n(pre, post) > w {
        pre = "";
    }
    Line::from(vec![
        Span::styled(pre, accent()),
        Span::styled(truncate(&label, w), style),
        Span::styled(post, Style::default().fg(pal().ok)),
    ])
}

/// `9:00 AM` (narrow) or `9:00–9:50` (wide).
fn week_slot_label(slot: &WeekSlot, wide: bool) -> String {
    match (slot.start, slot.end) {
        (Some(s), Some(e)) if wide => format!("{}–{}", s.format("%-I:%M"), e.format("%-I:%M")),
        (Some(s), _) => fmt_clock(s),
        _ => "—".to_string(),
    }
}

/// Cuts a run of spans to `max` columns, ending with `…` when something was dropped.
fn fit_spans(spans: Vec<Span<'static>>, max: usize) -> Vec<Span<'static>> {
    let total: usize = spans.iter().map(Span::width).sum();
    if total <= max {
        return spans;
    }
    let mut out = Vec::new();
    let mut room = max.saturating_sub(1);
    for sp in spans {
        let w = sp.width();
        if w <= room {
            room -= w;
            out.push(sp);
        } else {
            let cut: String = sp.content.chars().take(room).collect();
            out.push(Span::styled(cut, sp.style));
            break;
        }
    }
    out.push(Span::styled("…", muted()));
    out
}

/// The selected day in words, its holiday, and every class with its full title — so a
/// truncated grid cell is never a mystery.
fn draw_week_detail(frame: &mut Frame, app: &App, week: &WeekTimetable, area: Rect) {
    if area.height == 0 {
        return;
    }
    let sel = app.tt_date;
    let now = app.now();
    let classes: Vec<_> = week.classes_on(sel).collect();
    let holidays: Vec<_> = week.holidays_on(sel).collect();
    let live = classes.iter().filter(|c| !c.is_cancelled()).count();
    let cancelled = classes.len() - live;

    let mut head = vec![
        Span::styled("▸ ", accent()),
        Span::styled(sel.format("%a, %-d %b %Y").to_string(), strong()),
        Span::raw("   "),
        day_tag(sel, now.date()),
    ];
    if let Some(h) = holidays.first() {
        head.push(Span::styled("  ·  ", muted()));
        head.push(Span::styled(h.title.clone(), Style::default().fg(pal().warn)));
        if holidays.len() > 1 {
            head.push(Span::styled(format!(" +{}", holidays.len() - 1), muted()));
        }
    }
    if !classes.is_empty() {
        let mut count = plural(live, "class", "classes");
        if cancelled > 0 {
            count.push_str(&format!(" · {cancelled} cancelled"));
        }
        head.push(Span::styled(format!("  ·  {count}"), muted()));
    }
    let hint = Line::from(vec![
        Span::styled("↵", soft().add_modifier(Modifier::BOLD)),
        Span::styled(" open day", muted()),
    ]);
    let width = area.width as usize;
    let head_room = width.saturating_sub(hint.width() + 2);
    let r1 = Rect { height: 1, ..area };
    frame.render_widget(Paragraph::new(Line::from(fit_spans(head, head_room))), r1);
    let hint_w = hint.width() as u16;
    frame.render_widget(Paragraph::new(hint).alignment(Alignment::Right), r1);
    hit(app, slice(r1, r1.width.saturating_sub(hint_w), hint_w), Target::TtOpenDay);

    if area.height < 2 {
        return;
    }
    let mut spans: Vec<Span<'static>> = vec![Span::raw("  ")];
    if classes.is_empty() {
        let text = if holidays.is_empty() { "No classes scheduled." } else { "No classes — holiday." };
        spans.push(Span::styled(text, muted()));
    }
    for (i, c) in classes.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled("  ·  ", muted()));
        }
        if let Some(t) = c.start_time() {
            spans.push(Span::styled(format!("{} ", t.format("%-I:%M")), muted()));
        }
        let style = if c.is_cancelled() {
            muted().add_modifier(Modifier::CROSSED_OUT)
        } else if c.is_live(now) {
            Style::default().fg(pal().ok).add_modifier(Modifier::BOLD)
        } else {
            soft()
        };
        spans.push(Span::styled(c.display_title().to_string(), style));
    }
    let r2 = Rect { y: area.y + 1, height: 1, ..area };
    frame.render_widget(Paragraph::new(Line::from(fit_spans(spans, width))), r2);
}

/// Mon–Sat (+ Sun) grid: a fixed header row, an all-day lane for holidays, then one row per
/// start time (two lines each when there's room: title, then room), scrolling vertically.
fn draw_week(frame: &mut Frame, app: &App, week: &WeekTimetable, area: Rect) {
    let now = app.now();
    let sel = app.tt_date;
    let wide = area.width >= 100;
    let [grid, _, strip] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(1), Constraint::Length(2)]).areas(area);
    draw_week_detail(frame, app, week, strip);

    if week.is_empty() {
        app.wk_capacity.set(usize::MAX);
        empty_state(
            frame,
            grid,
            vec![
                Line::from(Span::styled("No classes scheduled this week.", soft())),
                Line::default(),
                Line::from(Span::styled("← → days  ·  [ ] weeks  ·  w day view", muted())),
            ],
        );
        return;
    }

    let days = week.visible_days(sel);
    let slots = week.slots();
    let has_holidays = days.iter().any(|d| week.is_holiday(*d));
    let head_h = 2 + has_holidays as u16;
    let rows_area = body_below(grid, head_h);
    let avail = rows_area.height as usize;
    // Title + room + a blank line when there's plenty of room, title + room, else title only.
    let per = match slots.len() {
        n if n * 3 - 1 <= avail => 3,
        n if n * 2 <= avail => 2,
        _ => 1,
    };
    let content_h = (slots.len() * per).saturating_sub(per / 3);
    let cap = if content_h <= avail { slots.len() } else { (avail / per).max(1) };
    app.wk_capacity.set(cap);
    let scroll = app.wk_scroll.min(slots.len().saturating_sub(cap));
    let (mut view, width) = scroll_view(rows_area, content_h);
    let cols = WeekColumns::new(width, if wide { 11 } else { 8 }, days.len());
    let cw = cols.cell_w();
    let today_live = week.classes_on(now.date()).any(|c| c.is_live(now));

    // Header: TIME + day names, then a rule that lights up under the selected day.
    let x0 = grid.x;
    frame.render_widget(
        Paragraph::new(Span::styled(format!("{:>w$}", "TIME", w = cols.time_w as usize), muted())),
        Rect::new(x0, grid.y, cols.time_w, 1),
    );
    let mut rule = vec![Span::styled("─".repeat(cols.first_x as usize), muted())];
    for (i, d) in days.iter().enumerate() {
        // The whole column (header, all-day lane and slots) selects that day.
        let column = Rect::new(x0 + cols.first_x + i as u16 * cols.col_w, grid.y, cols.col_w, grid.height);
        hit(app, column.intersection(grid), Target::WeekDay(*d));
        let header = week_day_header(*d, *d == sel, *d == now.date(), week.is_holiday(*d), cw);
        frame.render_widget(Paragraph::new(header), cols.cell(i, grid.y, x0));
        let seg = if *d == sel { accent().add_modifier(Modifier::BOLD) } else { muted() };
        rule.push(Span::styled("─".repeat(cw), seg));
        rule.push(Span::styled("─".repeat((cols.col_w as usize).saturating_sub(cw)), muted()));
    }
    let rule_w = (cols.first_x + cols.col_w * days.len() as u16).min(grid.width);
    frame.render_widget(Paragraph::new(Line::from(fit_spans(rule, rule_w as usize))), Rect::new(x0, grid.y + 1, rule_w, 1));

    // All-day lane.
    if has_holidays {
        let y = grid.y + 2;
        frame.render_widget(
            Paragraph::new(Span::styled(format!("{:>w$}", "all day", w = cols.time_w as usize), muted())),
            Rect::new(x0, y, cols.time_w, 1),
        );
        for (i, d) in days.iter().enumerate() {
            let hols: Vec<_> = week.holidays_on(*d).collect();
            if let Some(h) = hols.first() {
                let more = if hols.len() > 1 { format!(" +{}", hols.len() - 1) } else { String::new() };
                let text = format!("{}{more}", truncate(&h.title, cw.saturating_sub(more.chars().count()).max(1)));
                frame.render_widget(
                    Paragraph::new(Span::styled(truncate(&text, cw), Style::default().fg(pal().warn))),
                    cols.cell(i, y, x0),
                );
            }
        }
    }

    // Time-slot rows.
    for (r, slot) in slots.iter().enumerate() {
        let y = (r * per) as u16;
        let slot_live = today_live
            && week.cell(now.date(), slot).iter().any(|c| c.is_live(now))
            && days.contains(&now.date());
        let time_style = if slot_live { Style::default().fg(pal().ok).add_modifier(Modifier::BOLD) } else { soft() };
        view.render_widget(
            Paragraph::new(Span::styled(
                format!("{:>w$}", truncate(&week_slot_label(slot, wide), cols.time_w as usize), w = cols.time_w as usize),
                time_style,
            )),
            Rect::new(0, y, cols.time_w, 1),
        );
        for (i, d) in days.iter().enumerate() {
            let cell = week.cell(*d, slot);
            let r1 = cols.cell(i, y, 0);
            let Some(first) = cell.iter().find(|c| !c.is_cancelled()).or(cell.first()) else {
                continue;
            };
            let more = if cell.len() > 1 { format!(" +{}", cell.len() - 1) } else { String::new() };
            let title = truncate(first.display_title(), cw.saturating_sub(more.chars().count()).max(1));
            let style = if first.is_cancelled() {
                muted().add_modifier(Modifier::CROSSED_OUT)
            } else if first.is_live(now) {
                Style::default().fg(pal().ok).add_modifier(Modifier::BOLD)
            } else if *d == sel {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                soft()
            };
            view.render_widget(
                Paragraph::new(Line::from(vec![Span::styled(title, style), Span::styled(more, muted())])),
                r1,
            );
            if per >= 2 {
                let sub = if first.is_cancelled() {
                    "cancelled".to_string()
                } else if !first.location.is_empty() {
                    first.location.clone()
                } else {
                    first.staff.clone()
                };
                view.render_widget(
                    Paragraph::new(Span::styled(truncate(&sub, cw), muted())),
                    Rect { y: y + 1, ..r1 },
                );
            }
        }
    }
    let mut state = ScrollViewState::with_offset(Position::new(0, (scroll * per) as u16));
    frame.render_stateful_widget(view, rows_area, &mut state);
}

// ───────────────────────────── attendance view ─────────────────────────────

/// Green ≥ target + 5, yellow within 5 points above target, red below.
pub fn attendance_color(pct: f64, min: f64) -> Color {
    if pct >= min + 5.0 {
        pal().ok
    } else if pct >= min {
        pal().warn
    } else {
        pal().err
    }
}

fn meter(pct: f64, width: usize, color: Color) -> Vec<Span<'static>> {
    let filled = ((pct.clamp(0.0, 100.0) / 100.0) * width as f64).round() as usize;
    vec![
        Span::styled("█".repeat(filled.min(width)), Style::default().fg(color)),
        Span::styled("░".repeat(width.saturating_sub(filled)), muted()),
    ]
}

fn margin_span(m: Margin) -> Span<'static> {
    match m {
        Margin::NoClasses => Span::styled("no classes", muted()),
        Margin::CanSkip(0) => Span::styled("on edge", Style::default().fg(pal().warn)),
        Margin::CanSkip(k) => Span::styled(format!("can skip +{k}"), Style::default().fg(pal().ok)),
        Margin::Attend(k) => Span::styled(format!("attend +{k}"), Style::default().fg(pal().err).add_modifier(Modifier::BOLD)),
        Margin::Unreachable => Span::styled("can't recover", Style::default().fg(pal().err)),
    }
}

fn margin_sentence(m: Margin, min: f64) -> String {
    let target = format!("{min:.0}%");
    let s = |k: u32| if k == 1 { "" } else { "es" };
    match m {
        Margin::NoClasses => "No classes recorded yet.".to_string(),
        Margin::CanSkip(0) => format!("Right on the edge — the next absence drops you below {target}."),
        Margin::CanSkip(k) => format!("You can miss {k} more class{} in a row and stay at {target} or above.", s(k)),
        Margin::Attend(k) => format!("Attend the next {k} class{} in a row to get back to {target}.", s(k)),
        Margin::Unreachable => format!("A {target} target can't be recovered after an absence."),
    }
}

/// Present vs. missed as a small braille donut, coloured against the target.
fn donut(present: u32, total: u32, color: Color) -> PieChart<'static> {
    PieChart::new(vec![
        PieSlice::new("present", f64::from(present), color),
        PieSlice::new("missed", f64::from(total.saturating_sub(present)), pal().divider),
    ])
    .show_legend(false)
    .show_percentages(false)
    .high_resolution(true)
    .hole(0.5)
}

fn stat_block(frame: &mut Frame, area: Rect, title: &str, value: Line<'static>, third: Line<'static>) {
    let r = rows(area, &[1, 1, 1]);
    frame.render_widget(Paragraph::new(Line::from(section(title))), r[0]);
    frame.render_widget(Paragraph::new(value), r[1]);
    frame.render_widget(Paragraph::new(third), r[2]);
}

fn pct_stat(pct: f64, present: u32, total: u32, min: f64, width: u16) -> (Line<'static>, Line<'static>) {
    let color = if total == 0 && pct == 0.0 { pal().muted } else { attendance_color(pct, min) };
    let value = Line::from(vec![
        Span::styled(format!("{pct:.1}%"), Style::default().fg(color).add_modifier(Modifier::BOLD)),
        Span::styled(format!("  {present}/{total}"), muted()),
    ]);
    (value, Line::from(meter(pct, (width as usize).clamp(6, 24), color)))
}

/// Overall · This month · Target. With `donuts` (wide terminals) each percentage gets a donut
/// chart beside it and the meter line becomes a `missed` count.
fn draw_attendance_strip(frame: &mut Frame, a: &AttendanceSummary, min: f64, area: Rect, donuts: bool) {
    let cols = Layout::horizontal([Constraint::Ratio(1, 3); 3]).spacing(3).split(area);
    let stats = [
        ("Overall", a.overall(), a.overall_present, a.overall_total),
        ("This month", a.month(), a.month_present, a.month_total),
    ];
    for (col, (title, pct, present, total)) in cols.iter().zip(stats) {
        let (v, m) = pct_stat(pct, present, total, min, col.width);
        if !donuts || total == 0 {
            stat_block(frame, *col, title, v, m);
            continue;
        }
        let [chart, _, text] =
            Layout::horizontal([Constraint::Length(10), Constraint::Length(2), Constraint::Min(0)]).areas(*col);
        frame.render_widget(donut(present, total, attendance_color(pct, min)), chart);
        let missed = Line::from(Span::styled(format!("{} missed", total - present), muted()));
        stat_block(frame, Rect { y: text.y + 1, ..text }, title, v, missed);
    }
    let below = a.below_target_for(min);
    let status = if a.subjects.is_empty() {
        Line::default()
    } else if below > 0 {
        Line::from(Span::styled(
            format!("{below} subject{} below", if below == 1 { "" } else { "s" }),
            Style::default().fg(pal().err),
        ))
    } else {
        Line::from(Span::styled("✓ all on track", Style::default().fg(pal().ok)))
    };
    let target = if donuts { Rect { y: cols[2].y + 1, ..cols[2] } } else { cols[2] };
    stat_block(
        frame,
        target,
        "Target",
        Line::from(vec![Span::styled(format!("{min:.0}%"), strong()), Span::styled("  minimum", muted())]),
        status,
    );
}

fn draw_subjects(frame: &mut Frame, app: &App, a: &AttendanceSummary, min: f64, area: Rect) {
    let right = if app.att_loading {
        Line::from(vec![Span::styled(format!("{} ", spinner(app)), accent()), Span::styled("refreshing", muted())])
    } else {
        Line::from(vec![
            Span::styled(format!("{} subjects", a.subjects.len()), muted()),
            Span::styled("   ↵ ", soft().bold()),
            Span::styled("log", muted()),
        ])
    };
    heading(frame, area, "Subjects", right);
    hit(app, area, Target::Scroll(ScrollZone::Subjects));
    let body = body_below(area, 2);
    if a.subjects.is_empty() {
        frame.render_widget(Paragraph::new(Span::styled("No subject-wise attendance yet.", soft())), body);
        return;
    }
    let w = body.width as usize;
    let show_code = w >= 90;
    let bar_w: usize = if w >= 100 { 16 } else { 10 };
    let (pct_w, frac_w, margin_w, code_w) = (6usize, 7usize, 13usize, 8usize);
    let spacing = 2usize;
    let cols = if show_code { 6 } else { 5 };
    let fixed = 2 + bar_w + pct_w + frac_w + margin_w + if show_code { code_w } else { 0 } + spacing * (cols - 1);
    let name_w = w.saturating_sub(fixed).max(8);
    let detail_h: u16 = if body.height >= 8 { 2 } else { 0 };
    let table_area = Rect {
        height: body.height.saturating_sub(detail_h),
        ..body
    };

    let mut header = Vec::new();
    if show_code {
        header.push("CODE");
    }
    header.extend(["SUBJECT", "ATTENDANCE", "", "CLASSES", "MARGIN"]);
    let header = Row::new(header.into_iter().map(|h| Cell::from(Span::styled(h, muted()))));
    let body_rows: Vec<Row> = a
        .subjects
        .iter()
        .map(|sub| {
            let pct = sub.pct();
            let color = if sub.all == 0 { pal().muted } else { attendance_color(pct, min) };
            let mut cells = Vec::new();
            if show_code {
                cells.push(Cell::from(Span::styled(truncate(&sub.code, code_w), muted())));
            }
            cells.push(Cell::from(Span::raw(truncate(sub.label(), name_w))));
            cells.push(Cell::from(Line::from(meter(pct, bar_w, color))));
            cells.push(Cell::from(
                Line::from(Span::styled(format!("{pct:.1}%"), Style::default().fg(color))).alignment(Alignment::Right),
            ));
            cells.push(Cell::from(Span::styled(format!("{}/{}", sub.pnt, sub.all), soft())));
            cells.push(Cell::from(margin_span(sub.margin(min))));
            Row::new(cells)
        })
        .collect();
    let mut widths = Vec::new();
    if show_code {
        widths.push(Constraint::Length(code_w as u16));
    }
    widths.extend([
        Constraint::Min(name_w as u16),
        Constraint::Length(bar_w as u16),
        Constraint::Length(pct_w as u16),
        Constraint::Length(frac_w as u16),
        Constraint::Length(margin_w as u16),
    ]);
    let table = Table::new(body_rows, widths)
        .header(header)
        .column_spacing(spacing as u16)
        .row_highlight_style(Style::default().bg(pal().highlight_bg).add_modifier(Modifier::BOLD))
        .highlight_symbol(Span::styled("▸ ", accent()));
    let mut state = TableState::default();
    state.select(Some(app.att_idx.min(a.subjects.len() - 1)));
    frame.render_stateful_widget(table, table_area, &mut state);
    table_row_hits(app, table_area, state.offset(), a.subjects.len(), Target::Subject);

    if detail_h > 0
        && let Some(sub) = a.subjects.get(app.att_idx)
    {
        let d = Rect {
            y: body.y + body.height - 1,
            height: 1,
            ..body
        };
        let text = margin_sentence(sub.margin(min), min);
        frame.render_widget(Paragraph::new(Span::styled(truncate(&text, w), muted())), d);
    }
}

fn draw_attendance_log(frame: &mut Frame, app: &App, area: Rect) {
    let Some(log) = &app.att_log else {
        return;
    };
    let sub = &log.subject;
    let all = app.open_log_entries();
    let count = |f: LogFilter| all.map(|l| l.iter().filter(|e| f.keeps(e)).count());
    let mut tabs = Vec::new();
    for f in LogFilter::ALL {
        if !tabs.is_empty() {
            tabs.push(Span::raw("  "));
        }
        let label = match count(f) {
            Some(n) => format!("{} {n}", f.label()),
            None => f.label().to_string(),
        };
        tabs.push(Span::styled(
            label,
            if f == log.filter { accent().add_modifier(Modifier::BOLD | Modifier::UNDERLINED) } else { muted() },
        ));
    }
    let tabs = Line::from(tabs);
    let room = (area.width as usize).saturating_sub(tabs.width() + 6);
    let mut left = vec![Span::styled("◂ ", accent())];
    let title = if sub.code.is_empty() || sub.code == sub.label() {
        sub.label().to_string()
    } else {
        format!("{} · {}", sub.code, sub.label())
    };
    left.push(Span::styled(truncate(&title, room), strong()));
    let top = Rect { height: 1, ..area };
    hit(app, area, Target::Scroll(ScrollZone::AttendanceLog));
    hit(app, slice(top, 0, Line::from(left.clone()).width() as u16), Target::LogBack);
    // Filter tabs, right-aligned: `Absent 2  Present 1  All 3`.
    let mut x = top.width.saturating_sub(tabs.width() as u16);
    let mut filters = LogFilter::ALL.iter();
    for span in &tabs.spans {
        let w = span.width() as u16;
        if span.content != "  "
            && let Some(f) = filters.next()
        {
            hit(app, slice(top, x, w), Target::LogFilter(*f));
        }
        x += w;
    }
    frame.render_widget(Paragraph::new(Line::from(left)), top);
    frame.render_widget(Paragraph::new(tabs).alignment(Alignment::Right), top);

    let body = body_below(area, 2);
    if log.loading && all.is_none() {
        draw_fetch_state::<()>(frame, app, body, &Fetch::Loading, "the attendance log");
        return;
    }
    if let Some(e) = &log.error {
        draw_fetch_state::<()>(frame, app, body, &Fetch::Failed(e), "the attendance log");
        return;
    }
    let visible = app.visible_log();
    if visible.is_empty() {
        let msg = match log.filter {
            LogFilter::Absent => Span::styled("No absences — every class attended.", Style::default().fg(pal().ok)),
            LogFilter::Present => Span::styled("No classes marked present yet.", soft()),
            LogFilter::All => Span::styled("No attendance recorded for this subject yet.", soft()),
        };
        empty_state(frame, body, vec![Line::from(msg)]);
        return;
    }
    let rows_area = body_below(body, 1);
    let cap = visible.len().min(rows_area.height as usize).max(1);
    app.att_log_capacity.set(cap);
    // Keep the selected row on screen.
    let selected = log.selected.min(visible.len() - 1);
    let mut scroll = log.scroll.min(visible.len().saturating_sub(cap));
    if selected < scroll {
        scroll = selected;
    } else if selected >= scroll + cap {
        scroll = selected + 1 - cap;
    }
    let show_leave = body.width >= 60;
    let header = {
        let mut h = vec!["  DATE", "TIME", "STATUS"];
        if show_leave {
            h.push("LEAVE");
        }
        Row::new(h.into_iter().map(|x| Cell::from(Span::styled(x, muted()))))
    };
    let rows_vec: Vec<Row> = visible
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let date = e.date().map(|d| d.format("%a %d %b %Y").to_string()).unwrap_or_else(|| e.for_date.clone());
            let status = if e.present {
                Span::styled("● Present", Style::default().fg(pal().ok))
            } else {
                Span::styled("○ Absent", Style::default().fg(pal().err).add_modifier(Modifier::BOLD))
            };
            let is_sel = i == selected;
            let mut cells = vec![
                Cell::from(Line::from(vec![
                    Span::styled(if is_sel { "▸ " } else { "  " }, accent()),
                    Span::raw(date),
                ])),
                Cell::from(Span::styled(e.time_label(), soft())),
                Cell::from(status),
            ];
            if show_leave {
                cells.push(Cell::from(Span::styled(e.leave_label(), muted())));
            }
            let row = Row::new(cells);
            if is_sel { row.style(Style::default().bg(pal().highlight_bg).add_modifier(Modifier::BOLD)) } else { row }
        })
        .collect();
    let mut widths = vec![Constraint::Length(17), Constraint::Length(19), Constraint::Length(10)];
    if show_leave {
        widths.push(Constraint::Min(6));
    }
    let header_area = Rect { height: 1, ..body };
    frame.render_widget(Table::new(Vec::<Row>::new(), widths.clone()).header(header).column_spacing(3), body);
    // What ↵ does on the selected row, right-aligned on the header line.
    let hint = match visible.get(selected) {
        Some(e) if e.can_apply_od() => {
            Line::from(vec![Span::styled("↵ ", soft().bold()), Span::styled("apply OD", accent())])
        }
        Some(e) if !e.present => Line::from(Span::styled("leave on file", muted())),
        _ => Line::default(),
    };
    frame.render_widget(Paragraph::new(hint).alignment(Alignment::Right), header_area);
    let (mut view, _) = scroll_view(rows_area, visible.len());
    let content = view.area();
    view.render_widget(Table::new(rows_vec, widths).column_spacing(3), content);
    let mut state = ScrollViewState::with_offset(Position::new(0, scroll as u16));
    frame.render_stateful_widget(view, rows_area, &mut state);
    for (k, i) in (scroll..visible.len()).take(rows_area.height as usize).enumerate() {
        hit(app, row_at(rows_area, rows_area.y + k as u16), Target::LogRow(i));
    }
}

fn draw_attendance(frame: &mut Frame, app: &App, area: Rect) {
    let state = app.attendance_state();
    let Fetch::Ready(a) = state else {
        heading(frame, area, "Attendance", Line::default());
        draw_fetch_state(frame, app, body_below(area, 2), &state, "attendance");
        return;
    };
    let min = f64::from(app.config.min_attendance_pct);
    // Donuts need room: ≥100 columns and enough rows to keep the subject list comfortable.
    let donuts = area.width >= 100 && area.height >= 24;
    let strip_h = if donuts { 5 } else { 3 };
    draw_attendance_strip(frame, a, min, Rect { height: strip_h.min(area.height), ..area }, donuts);
    let rest = body_below(area, strip_h + 2);
    if app.att_log.is_some() {
        draw_attendance_log(frame, app, rest);
    } else {
        draw_subjects(frame, app, a, min, rest);
    }
}

// ───────────────────────────── apply OD modal ─────────────────────────────

/// `Label     value` row for the modal's context block.
fn od_row(label: &str, value: Vec<Span<'static>>) -> Line<'static> {
    let mut spans = vec![Span::styled(format!("{label:<10}"), muted())];
    spans.extend(value);
    Line::from(spans)
}

/// The Apply OD popup: context, leave type, the day's periods, and the focused Reason field.
fn draw_od_modal(frame: &mut Frame, app: &App, area: Rect) {
    let Some(form) = &app.od else {
        return;
    };
    // Content width (inside border + 1-cell padding on each side).
    let w = (area.width as usize).saturating_sub(6).min(66);
    let max_h = (area.height as usize).saturating_sub(2);
    let label_w = 10;

    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(od_row("Subject", vec![Span::styled(truncate(&form.subject, w - label_w), strong())]));
    lines.push(od_row("Date", vec![Span::raw(date_words(form.date))]));
    let periods_state = app.od_periods_state();
    let periods: &[Period] = match &periods_state {
        Fetch::Ready(p) => p,
        _ => &[],
    };
    let time = {
        let t = form.entry.time_label();
        if t.is_empty() {
            form.selected.first().and_then(|&i| periods.get(i)).map(Period::slot_label).unwrap_or_default()
        } else {
            t
        }
    };
    lines.push(od_row("Time", vec![Span::styled(if time.is_empty() { "—".into() } else { time }, soft())]));

    let leave = app.od_leave();
    let chip = Style::default().bg(pal().chip_bg).add_modifier(Modifier::BOLD);
    let mut leave_spans =
        vec![Span::styled("‹", accent()), Span::styled(format!(" {} ", leave.code), chip), Span::styled("›", accent())];
    if !leave.text.is_empty() && !leave.text.eq_ignore_ascii_case(&leave.code) {
        leave_spans.push(Span::styled(format!("  {}", truncate(&leave.text, 24)), soft()));
    }
    if app.leave_types_loading {
        leave_spans.push(Span::styled(format!("  {} loading types", spinner(app)), muted()));
    } else if app.leave_types_error.is_some() {
        leave_spans.push(Span::styled("  couldn't load types", Style::default().fg(pal().warn)));
    } else if app.leave_choices().len() > 1 {
        leave_spans.push(Span::styled("  tab", soft().bold()));
        leave_spans.push(Span::styled(" change", muted()));
    }
    // Click regions, as (line, x offset in the content, width, target) until the popup is placed.
    let mut regions: Vec<(usize, u16, u16, Target)> = Vec::new();
    let chip_w = leave_spans.get(1).map_or(0, |s| s.width() as u16);
    regions.push((lines.len(), label_w as u16, 1, Target::OdLeaveStep(-1)));
    regions.push((lines.len(), label_w as u16 + 1, chip_w + 1, Target::OdLeaveStep(1)));
    lines.push(od_row("Leave", leave_spans));
    lines.push(Line::default());

    // Periods: header + rows (windowed around the cursor).
    let footer_lines = 4 + usize::from(form.error.is_some()); // blank, reason, blank, hint (+ error)
    let room = max_h.saturating_sub(lines.len() + 1 + footer_lines).max(1);
    let note = match (&periods_state, form.matched) {
        (Fetch::Ready(p), Some(how)) if !p.is_empty() => {
            format!("{} of {} selected · {}", form.selected.len(), p.len(), how.label())
        }
        _ => String::new(),
    };
    lines.push(Line::from(vec![section("Periods"), Span::raw("  "), Span::styled(note, muted())]));
    match &periods_state {
        Fetch::Ready(p) if p.is_empty() => {
            lines.push(Line::from(Span::styled("MyCamu lists no periods for this day.", Style::default().fg(pal().warn))));
        }
        Fetch::Ready(p) => {
            let start = form.cursor.saturating_sub(room - 1).min(p.len().saturating_sub(room));
            let name_w = p
                .iter()
                .filter(|x| parse_clock_range(&x.period_name).is_none())
                .map(|x| x.period_name.chars().count())
                .max()
                .unwrap_or(0)
                .clamp(6, 16);
            for (i, period) in p.iter().enumerate().skip(start).take(room) {
                let on = form.selected.binary_search(&i).is_ok();
                let at = form.focus == OdFocus::Periods && i == form.cursor;
                let slot = period.slot_label();
                let mut spans = vec![
                    Span::styled(if at { "▸ " } else { "  " }, accent()),
                    if on {
                        Span::styled("[✓] ", Style::default().fg(pal().ok).add_modifier(Modifier::BOLD))
                    } else {
                        Span::styled("[ ] ", muted())
                    },
                ];
                let name_style = if on { strong() } else { soft() };
                // Periods named by their time (`9:00 AM - 9:50 AM`) show it once.
                let name = if period.period_name.is_empty() || parse_clock_range(&period.period_name).is_some() {
                    String::new()
                } else {
                    period.period_name.clone()
                };
                spans.push(Span::styled(format!("{:<name_w$}  ", truncate(&name, name_w)), name_style));
                spans.push(Span::styled(format!("{slot:<19}"), if name.is_empty() { name_style } else { soft() }));
                if !period.subject.is_empty() {
                    spans.push(Span::styled(period.subject.clone(), muted()));
                }
                let mut line = Line::from(spans);
                if line.width() > w {
                    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
                    line = Line::from(Span::styled(truncate(&text, w), name_style));
                }
                regions.push((lines.len(), 0, w as u16, Target::OdPeriod(i)));
                lines.push(if at { line.style(Style::default().bg(pal().highlight_bg)) } else { line });
            }
        }
        Fetch::Failed(e) => {
            lines.push(Line::from(Span::styled(
                truncate(&format!("Couldn't load periods: {e}"), w),
                Style::default().fg(pal().err),
            )));
        }
        _ => lines.push(Line::from(vec![
            Span::styled(format!("{} ", spinner(app)), accent()),
            Span::styled("Loading the day's periods…", soft()),
        ])),
    }

    lines.push(Line::default());
    let reason_row = lines.len();
    let reason_label = Span::styled(
        format!("{:<label_w$}", "Reason"),
        if form.focus == OdFocus::Reason { accent().add_modifier(Modifier::BOLD) } else { muted() },
    );
    lines.push(Line::from(reason_label));
    lines.push(Line::default());
    if let Some(err) = &form.error {
        lines.push(Line::from(Span::styled(truncate(err, w), Style::default().fg(pal().err))));
    }
    let hint = if form.submitting {
        Line::from(vec![
            Span::styled(format!("{} ", spinner(app)), accent()),
            Span::styled(format!("Applying {} for {}…", leave.code, date_words(form.date)), soft()),
        ])
    } else {
        let mut spans: Vec<Span> = [("↵", "apply"), ("esc", "close"), ("↑↓ space", "periods"), ("ctrl+v", "paste")]
            .iter()
            .flat_map(|(k, l)| key_hint(k, l))
            .collect();
        spans.pop();
        let line = Line::from(spans);
        if line.width() > w { Line::from(key_hint("↵", "apply").into_iter().chain(key_hint("esc", "close")).collect::<Vec<_>>()) } else { line }
    };
    // `↵ apply` and `esc close` work as buttons.
    let mut x = (w as u16).saturating_sub(hint.width() as u16);
    for pair in hint.spans.windows(2) {
        let target = match pair[0].content.as_ref() {
            "↵" if !form.submitting => Some(Target::OdApply),
            "esc" => Some(Target::OdClose),
            _ => None,
        };
        if let Some(t) = target {
            regions.push((lines.len(), x, (pair[0].width() + pair[1].width()) as u16, t));
        }
        x += pair[0].width() as u16;
    }
    lines.push(hint.alignment(Alignment::Right));

    let height = lines.len().min(max_h);
    let body = Paragraph::new(lines).block(Block::new().padding(Padding::horizontal(1)));
    let title = Line::from(vec![
        Span::styled(" apply ", soft()),
        Span::styled(leave.code.clone(), accent().add_modifier(Modifier::BOLD)),
        Span::styled(" · period-wise ", soft()),
    ]);
    let popup = Popup::new(KnownSizeWrapper { inner: body, width: w + 2, height })
        .title(title)
        .border_set(border::ROUNDED)
        .border_style(accent());
    let mut state = PopupState::default();
    frame.render_stateful_widget(popup, area, &mut state);

    // The Reason `tui-input` sits on its row, right of the label.
    let Some(pa) = *state.area() else {
        return;
    };
    modal_hits(app, frame.area(), pa);
    hit(app, pa, Target::Scroll(ScrollZone::OdPeriods));
    let content = Rect { x: pa.x + 2, y: pa.y + 1, width: pa.width.saturating_sub(4), height: pa.height.saturating_sub(2) };
    for (line, x, w, target) in regions {
        if line < height {
            hit(app, slice(row_at(content, content.y + line as u16), x, w), target);
        }
    }
    let y = pa.y + 1 + reason_row as u16;
    if reason_row >= height || y >= pa.bottom().saturating_sub(1) {
        return;
    }
    let x = pa.x + 2 + label_w as u16;
    let field = Rect { x, y, width: (pa.right().saturating_sub(2)).saturating_sub(x), height: 1 };
    hit(app, row_at(content, y), Target::OdReason);
    let focused = form.focus == OdFocus::Reason && !form.submitting;
    if form.reason.value().is_empty() && focused {
        let ph = Paragraph::new(Span::styled("type or paste why (cmd/ctrl+v)", muted()))
            .style(Style::default().bg(pal().chip_bg));
        frame.render_widget(ph, field);
        frame.set_cursor_position(Position::new(field.x, field.y));
    } else {
        draw_input(frame, &form.reason, field, false, focused);
    }
}

// ───────────────────────────── leave / OD view ─────────────────────────────

/// Width of the form's label column (`▸ ` + label).
const LV_LABEL: usize = 11;
/// Form rows besides the scope's extras: heading, gap, type, scope, start, end, reason, error, apply.
const LV_FIXED: u16 = 9;

/// Rows the checklist gets: every period if there's room, at least one (for state messages).
fn lv_period_rows(app: &App, max: u16) -> u16 {
    let wanted = match app.lv_periods_state() {
        Fetch::Ready(p) => p.len().max(1),
        _ => 1,
    };
    (wanted as u16).clamp(1, max.max(1))
}

/// Height of the form for its scope (`k` = checklist rows).
fn lv_form_height(scope: LeaveScope, k: u16) -> u16 {
    match scope {
        LeaveScope::FullDay => LV_FIXED,
        LeaveScope::HalfDay => LV_FIXED + 2,
        LeaveScope::PeriodWise => LV_FIXED + 1 + k,
    }
}

fn draw_leave(frame: &mut Frame, app: &App, area: Rect) {
    if area.width >= 100 {
        let [left, _, right] =
            Layout::horizontal([Constraint::Length(60), Constraint::Length(3), Constraint::Min(30)]).areas(area);
        let k = lv_period_rows(app, area.height.saturating_sub(LV_FIXED + 1));
        draw_leave_form(frame, app, left, k);
        draw_recent_leaves(frame, app, right);
        return;
    }
    // Stacked: the form on top, Recent below with at least four rows when possible.
    let k = lv_period_rows(app, area.height.saturating_sub(LV_FIXED + 1 + 1 + 4));
    let form_h = lv_form_height(app.lv.scope, k).min(area.height);
    let [form, _, recent] =
        Layout::vertical([Constraint::Length(form_h), Constraint::Length(1), Constraint::Min(0)]).areas(area);
    draw_leave_form(frame, app, form, k);
    if recent.height >= 3 {
        draw_recent_leaves(frame, app, recent);
    }
}

/// `▸ Label    ` and the rest of the row.
fn lv_label(frame: &mut Frame, app: &App, area: Rect, field: LeaveField) -> Rect {
    hit(app, area, Target::LeaveRow(field));
    let focused = app.lv.field == field;
    let style = if focused { accent().add_modifier(Modifier::BOLD) } else { muted() };
    spans_then(
        frame,
        area,
        vec![
            Span::styled(if focused { "▸ " } else { "  " }, accent()),
            Span::styled(format!("{:<w$}", field.label(), w = LV_LABEL - 2), style),
        ],
        0,
    )
}

/// `‹` / `›` of a `‹ value ›` cycler drawn at the start of `value`.
fn lv_cycler_hits(app: &App, value: Rect, spans: &[Span<'static>], field: LeaveField) {
    let text_w = spans.get(1).map_or(0, |s| s.width() as u16);
    hit(app, slice(value, 0, 2), Target::LeaveStep(field, -1));
    hit(app, slice(value, 2 + text_w, 2), Target::LeaveStep(field, 1));
}

/// `‹ value ›` (accented arrows when focused).
fn lv_cycler(text: String, focused: bool) -> Vec<Span<'static>> {
    let arrows = if focused { accent() } else { muted() };
    vec![
        Span::styled("‹ ", arrows),
        Span::styled(text, if focused { strong() } else { Style::default() }),
        Span::styled(" ›", arrows),
    ]
}

fn draw_lv_date(frame: &mut Frame, app: &App, area: Rect, field: LeaveField) {
    let value = lv_label(frame, app, area, field);
    if let Some(e) = app.editing.as_ref().filter(|e| e.target == EditTarget::Leave(field)) {
        let input = Rect { width: value.width.min(20), ..value };
        hit(app, input, Target::EditInput);
        draw_input(frame, &e.input, input, false, true);
        let hint = Rect { x: input.right(), width: value.width - input.width, ..value };
        frame.render_widget(Paragraph::new(Span::styled("  17 Dec 2026 · 2026-12-17", muted())), hint);
        return;
    }
    let lv = &app.lv;
    let d = match field {
        LeaveField::End => lv.end,
        LeaveField::Partial => lv.partial,
        _ => lv.start,
    };
    let suffix = if field == LeaveField::End {
        let days = (lv.end - lv.start).num_days() + 1;
        format!("  ·  {days} day{}", if days == 1 { "" } else { "s" })
    } else {
        String::new()
    };
    let long = d.format("%a, %-d %B %Y").to_string();
    let text = if long.chars().count() + 4 + suffix.chars().count() <= value.width as usize {
        long
    } else {
        d.format("%a, %-d %b %Y").to_string()
    };
    let mut spans = lv_cycler(text, lv.field == field);
    lv_cycler_hits(app, value, &spans, field);
    spans.push(Span::styled(suffix, muted()));
    frame.render_widget(Paragraph::new(Line::from(spans)), value);
}

fn draw_leave_form(frame: &mut Frame, app: &App, area: Rect, k: u16) {
    hit(app, area, Target::Scroll(ScrollZone::LeaveForm));
    let lv = &app.lv;
    let leave = app.lv_leave();
    let right = if app.leave_types_loading {
        Line::from(vec![Span::styled(format!("{} ", spinner(app)), accent()), Span::styled("loading types", muted())])
    } else {
        Line::from(vec![Span::styled("ctrl+s", soft().bold()), Span::styled(" apply", muted())])
    };
    heading(frame, Rect { height: 1, ..area }, "Apply leave / OD", right);

    let mut heights = vec![1, 1, 1, 1, 1, 1];
    match lv.scope {
        LeaveScope::FullDay => {}
        LeaveScope::HalfDay => heights.extend([1, 1]),
        LeaveScope::PeriodWise => heights.extend([1, k]),
    }
    heights.extend([1, 1, 1]);
    let r = rows(area, &heights);
    let mut i = 2;
    let mut next = || {
        i += 1;
        r[i - 1]
    };

    // Type
    let row = next();
    let value = lv_label(frame, app, row, LeaveField::Type);
    let mut spans = lv_cycler(leave.short().to_string(), lv.field == LeaveField::Type);
    lv_cycler_hits(app, value, &spans, LeaveField::Type);
    if !leave.text.is_empty() && !leave.text.eq_ignore_ascii_case(leave.short()) {
        spans.push(Span::styled(format!("  {}", truncate(&leave.text, 22)), soft()));
    }
    if app.leave_types_error.is_some() {
        spans.push(Span::styled("  couldn't load types", Style::default().fg(pal().warn)));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), value);

    // Scope
    let row = next();
    let value = lv_label(frame, app, row, LeaveField::Scope);
    let spans = lv_cycler(lv.scope.label().into(), lv.field == LeaveField::Scope);
    lv_cycler_hits(app, value, &spans, LeaveField::Scope);
    frame.render_widget(Paragraph::new(Line::from(spans)), value);

    draw_lv_date(frame, app, next(), LeaveField::Start);
    draw_lv_date(frame, app, next(), LeaveField::End);

    match lv.scope {
        LeaveScope::FullDay => {}
        LeaveScope::HalfDay => {
            draw_lv_date(frame, app, next(), LeaveField::Partial);
            let row = next();
            let value = lv_label(frame, app, row, LeaveField::Session);
            let mut spans = lv_cycler(lv.session.code().into(), lv.field == LeaveField::Session);
            lv_cycler_hits(app, value, &spans, LeaveField::Session);
            let note = if lv.session == crate::leave::Session::Am { "  morning" } else { "  afternoon" };
            spans.push(Span::styled(note, muted()));
            frame.render_widget(Paragraph::new(Line::from(spans)), value);
        }
        LeaveScope::PeriodWise => {
            let head = next();
            let list = next();
            draw_lv_periods(frame, app, head, list);
        }
    }

    // Reason
    let row = next();
    let value = lv_label(frame, app, row, LeaveField::Reason);
    let focused = lv.field == LeaveField::Reason && !lv.submitting && app.editing.is_none();
    if lv.reason.value().is_empty() && focused {
        let ph = Paragraph::new(Span::styled("type or paste why (cmd/ctrl+v)", muted()))
            .style(Style::default().bg(pal().chip_bg));
        frame.render_widget(ph, value);
        frame.set_cursor_position(Position::new(value.x, value.y));
    } else {
        draw_input(frame, &lv.reason, value, false, focused);
    }

    // Error (or a calm gap)
    let row = next();
    if let Some(err) = &lv.error {
        let text = truncate(err, (row.width as usize).saturating_sub(2));
        frame.render_widget(Paragraph::new(Span::styled(format!("  {text}"), Style::default().fg(pal().err))), row);
    }

    // Apply
    let row = next();
    hit(app, row, Target::LeaveRow(LeaveField::Submit));
    let focused = lv.field == LeaveField::Submit;
    let line = if lv.submitting {
        Line::from(vec![
            Span::raw("  "),
            Span::styled(
                format!(" {} Applying {}… ", spinner(app), leave.short()),
                Style::default().fg(pal().warn).add_modifier(Modifier::BOLD),
            ),
        ])
    } else {
        let style = if focused {
            Style::default().fg(pal().text_on_accent).bg(pal().ok).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(pal().ok).add_modifier(Modifier::BOLD)
        };
        let days = (lv.end - lv.start).num_days() + 1;
        let detail = match lv.scope {
            LeaveScope::FullDay => format!("{days} day{}", if days == 1 { "" } else { "s" }),
            LeaveScope::HalfDay => format!("{} half · {}", lv.session.code(), lv.partial.format("%a %d %b")),
            LeaveScope::PeriodWise => {
                let n = app.lv_selected_ids().len();
                format!("{n} period{}", if n == 1 { "" } else { "s" })
            }
        };
        let button = Span::styled(format!(" ▶ Apply {} ", truncate(leave.short(), 16)), style);
        hit(app, slice(row, 2, button.width() as u16), Target::LeaveSubmit);
        Line::from(vec![
            Span::styled(if focused { "▸ " } else { "  " }, accent()),
            button,
            Span::styled(format!("   {detail}"), muted()),
        ])
    };
    frame.render_widget(Paragraph::new(line), row);
}

/// The `Periods` header row and the `tui-checkbox` checklist under it.
fn draw_lv_periods(frame: &mut Frame, app: &App, head: Rect, list: Rect) {
    let lv = &app.lv;
    let value = lv_label(frame, app, head, LeaveField::Periods);
    hit(app, head.union(list), Target::Scroll(ScrollZone::LeavePeriods));
    let state = app.lv_periods_state();
    let note: Line = match &state {
        Fetch::Ready(p) if p.is_empty() => Line::from(Span::styled("none listed for these dates", Style::default().fg(pal().warn))),
        Fetch::Ready(p) => Line::from(vec![
            Span::styled(format!("{} of {} selected", app.lv_selected_ids().len(), p.len()), soft()),
            Span::styled("  ·  space toggle · a all", muted()),
        ]),
        Fetch::Loading => Line::from(vec![
            Span::styled(format!("{} ", spinner(app)), accent()),
            Span::styled("loading periods…", muted()),
        ]),
        Fetch::Failed(_) => Line::from(Span::styled("couldn't load · r retries", Style::default().fg(pal().err))),
        Fetch::NotSignedIn => Line::from(Span::styled("sign in to load periods", muted())),
        Fetch::NeedsResignIn => Line::from(Span::styled("ctrl+l: sign in once more", muted())),
    };
    frame.render_widget(Paragraph::new(note), value);

    let Fetch::Ready(periods) = state else {
        if let Fetch::Failed(e) = state {
            let r = Rect { x: list.x + LV_LABEL as u16, width: list.width.saturating_sub(LV_LABEL as u16), height: 1, ..list };
            frame.render_widget(Paragraph::new(Span::styled(truncate(e, r.width as usize), muted())), r);
        }
        return;
    };
    let room = list.height as usize;
    if room == 0 || periods.is_empty() {
        return;
    }
    let start = lv.cursor.saturating_sub(room - 1).min(periods.len().saturating_sub(room));
    let focused = lv.field == LeaveField::Periods;
    let name_w = periods
        .iter()
        .filter(|p| parse_clock_range(&p.period_name).is_none())
        .map(|p| p.period_name.chars().count())
        .max()
        .unwrap_or(0)
        .clamp(0, 12);
    for (row, (i, p)) in periods.iter().enumerate().skip(start).take(room).enumerate() {
        let r = Rect { y: list.y + row as u16, height: 1, ..list };
        hit(app, r, Target::LeavePeriod(i));
        let at = focused && i == lv.cursor;
        let on = lv.selected.contains(&p.id);
        let rest = spans_then(
            frame,
            r,
            vec![Span::raw(" ".repeat(LV_LABEL - 2)), Span::styled(if at { "▸ " } else { "  " }, accent())],
            0,
        );
        let name = if p.period_name.is_empty() || parse_clock_range(&p.period_name).is_some() {
            String::new()
        } else {
            truncate(&p.period_name, name_w)
        };
        let mut label = vec![];
        if name_w > 0 {
            label.push(Span::styled(format!("{name:<name_w$}  "), if on { strong() } else { soft() }));
        }
        label.push(Span::styled(p.slot_label(), if name.is_empty() && on { strong() } else { soft() }));
        if !p.subject.is_empty() {
            label.push(Span::styled(format!("  {}", p.subject), muted()));
        }
        let mut line = Line::from(label);
        let room = (rest.width as usize).saturating_sub(4);
        if line.width() > room {
            let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            line = Line::from(Span::styled(truncate(&text, room), soft()));
        }
        if at {
            frame.render_widget(Block::new().style(Style::default().bg(pal().highlight_bg)), rest);
        }
        frame.render_widget(checkbox(line, on, at), rest);
    }
}

/// `● Submitted` / `● Approved` / `● Rejected` / `○ Cancelled`.
fn leave_status_badge(rec: &LeaveRecord) -> Span<'static> {
    match rec.status_kind() {
        LeaveStatus::Submitted => Span::styled("● Submitted", Style::default().fg(pal().warn)),
        LeaveStatus::Approved => Span::styled("● Approved", Style::default().fg(pal().ok)),
        LeaveStatus::Rejected => Span::styled("● Rejected", Style::default().fg(pal().err)),
        LeaveStatus::Cancelled => Span::styled("○ Cancelled", muted()),
        LeaveStatus::Other => Span::styled(format!("● {}", truncate(&rec.status, 9)), soft()),
    }
}

fn leave_type_pill(rec: &LeaveRecord) -> Span<'static> {
    let ty = if rec.leave_type.is_empty() { "Leave" } else { rec.leave_type.as_str() };
    let inactive = matches!(rec.status_kind(), LeaveStatus::Cancelled | LeaveStatus::Rejected);
    pill(&truncate(ty, 8), if inactive { pal().inactive } else { pal().accent })
}

fn draw_recent_leaves(frame: &mut Frame, app: &App, area: Rect) {
    let lv = &app.lv;
    let focused = lv.field == LeaveField::Recent;
    let right = if app.leaves.is_empty() {
        Line::default()
    } else if focused {
        Line::from(Span::styled(format!("{}/{}", lv.recent_idx + 1, app.leaves.len()), soft()))
    } else {
        Line::from(vec![
            Span::styled(format!("{} total", app.leaves.len()), muted()),
            Span::styled("   l ", soft().bold()),
            Span::styled("browse", muted()),
        ])
    };
    heading(frame, Rect { height: 1, ..area }, "Recent leaves & ODs", right);
    hit(app, area, Target::Scroll(ScrollZone::LeaveRecent));
    let body = body_below(area, 2);
    if body.height == 0 {
        return;
    }
    if app.leaves.is_empty() {
        let msg = if app.ctx.is_none() { "Not signed in — press ctrl+l." } else { "No leaves or ODs yet." };
        frame.render_widget(Paragraph::new(Span::styled(msg, soft())), body);
        return;
    }
    let n = app.leaves.len();
    let detail_h: u16 = if focused && body.height >= 4 { 2 } else { 0 };
    let rows_area = Rect { height: (body.height - detail_h).min(n as u16), ..body };
    let cap = n.min(rows_area.height as usize).max(1);
    app.lv_recent_capacity.set(cap);
    let selected = lv.recent_idx.min(n - 1);
    let scroll = if focused { (selected + 1).saturating_sub(cap) } else { 0 };
    let date_w = app.leaves.iter().map(|r| r.range_words().chars().count()).max().unwrap_or(10).clamp(10, 23) as u16 + 2;
    let rows_vec: Vec<Row> = app
        .leaves
        .iter()
        .enumerate()
        .map(|(i, rec)| {
            let at = focused && i == selected;
            let dim = matches!(rec.status_kind(), LeaveStatus::Cancelled);
            let base = if dim { muted() } else { Style::default() };
            let row = Row::new(vec![
                Cell::from(Line::from(vec![
                    Span::styled(if at { "▸ " } else { "  " }, accent()),
                    Span::styled(rec.range_words(), base),
                ])),
                Cell::from(leave_type_pill(rec)),
                Cell::from(Span::styled(rec.reason.clone(), if dim { muted() } else { soft() })),
                Cell::from(leave_status_badge(rec)),
            ]);
            if at { row.style(Style::default().bg(pal().highlight_bg).add_modifier(Modifier::BOLD)) } else { row }
        })
        .collect();
    let widths = [Constraint::Length(date_w), Constraint::Length(10), Constraint::Min(4), Constraint::Length(11)];
    let (mut view, _) = scroll_view(rows_area, n);
    let content = view.area();
    view.render_widget(Table::new(rows_vec, widths).column_spacing(2), content);
    let mut state = ScrollViewState::with_offset(Position::new(0, scroll as u16));
    frame.render_stateful_widget(view, rows_area, &mut state);
    for (k, i) in (scroll..n).take(rows_area.height as usize).enumerate() {
        hit(app, row_at(rows_area, rows_area.y + k as u16), Target::LeaveRecent(i));
    }

    if detail_h > 0
        && let Some(rec) = app.leaves.get(selected)
    {
        let d = Rect { y: rows_area.bottom() + 1, height: 1, ..body };
        let mut spans = vec![Span::raw("  ")];
        if !rec.reject_reason.is_empty() {
            spans.push(Span::styled(format!("rejected: {}", rec.reject_reason), Style::default().fg(pal().err)));
        } else if rec.can_cancel() {
            spans.push(Span::styled("c", soft().bold()));
            spans.push(Span::styled(" cancels this leave", muted()));
        } else {
            spans.push(Span::styled(format!("{} · can't be cancelled", rec.status_kind().label()), muted()));
        }
        let line = Line::from(spans);
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        if text.chars().count() > d.width as usize {
            frame.render_widget(Paragraph::new(Span::styled(truncate(&text, d.width as usize), muted())), d);
        } else {
            frame.render_widget(Paragraph::new(line), d);
        }
    }
}

/// `Cancel OD for Thu 17 Dec?` — the `tui-popup` confirmation over the Leave view.
fn draw_leave_cancel_confirm(frame: &mut Frame, app: &App, rec: &LeaveRecord, area: Rect) {
    let ty = if rec.leave_type.is_empty() { "leave" } else { rec.leave_type.as_str() };
    let lines = vec![
        Line::from(Span::styled(format!("Cancel {ty} for {}?", rec.range_words()), strong())),
        Line::from(Span::styled(truncate(&format!("“{}”  ·  {}", rec.reason, rec.status_kind().label()), 52), muted())),
        Line::default(),
        Line::from(vec![
            Span::styled("y", Style::default().fg(pal().err).add_modifier(Modifier::BOLD)),
            Span::styled(" cancel leave     ", muted()),
            Span::styled("any key", soft().add_modifier(Modifier::BOLD)),
            Span::styled(" keep it", muted()),
        ]),
    ];
    let modal = draw_modal(frame, area, Line::from(Span::styled(" cancel leave ", soft())), Style::default().fg(pal().warn), lines, 0);
    confirm_hits(app, frame.area(), modal, "cancel leave");
}

// ───────────────────────────── login ─────────────────────────────

/// `▸ Email     you@example.com` — the label, then a `tui-input` field (masked for secrets).
fn draw_login_field(frame: &mut Frame, app: &App, area: Rect, field: LoginField, label: &str, input: &Input) {
    hit(app, area, Target::LoginField(field));
    let focused = app.login_field == field;
    let label_style = if focused { accent().add_modifier(Modifier::BOLD) } else { muted() };
    let mut value = spans_then(
        frame,
        area,
        vec![
            Span::styled(if focused { "▸ " } else { "  " }, accent()),
            Span::styled(format!("{label:<10}"), label_style),
        ],
        0,
    );
    let masked = matches!(field, LoginField::Password | LoginField::Cookie);
    if field == LoginField::Cookie && !input.value().is_empty() {
        let note = format!(" ({} chars)", input.value().chars().count());
        let w = (note.chars().count() as u16).min(value.width);
        value.width -= w;
        let note_area = Rect { x: value.right(), width: w, ..value };
        frame.render_widget(Paragraph::new(Span::styled(note, muted())), note_area);
    }
    draw_input(frame, input, value, masked, focused && !app.busy);
}

fn draw_login(frame: &mut Frame, app: &App, area: Rect) {
    let width = 66.min(area.width.saturating_sub(4));
    let height = if app.cookie_mode { 14 } else { 15 };
    let card = centered(width, height.min(area.height.saturating_sub(1)), area);
    frame.render_widget(Clear, card);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(muted())
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled("camu", accent().add_modifier(Modifier::BOLD)),
            Span::styled(if app.cookie_mode { " · session cookie " } else { " · sign in " }, soft()),
        ]))
        .padding(Padding::new(2, 2, 1, 0));
    let inner = block.inner(card);
    frame.render_widget(block, card);

    let intro = if app.cookie_mode {
        "Paste the connect.sid cookie from a signed-in browser tab."
    } else {
        "Use your MyCamu parent account."
    };
    // intro, gap, portal, 2 rows (email+password | cookie+gap), gap, remember | note, gap, submit, gap, hint
    let r = rows(inner, &[1, 1, 1, 1, 1, 1, 1, 1, 1, 1]);
    frame.render_widget(Paragraph::new(Span::styled(intro, soft())), r[0]);
    draw_login_field(frame, app, r[2], LoginField::BaseUrl, "Portal", &app.base_url);
    if app.cookie_mode {
        draw_login_field(frame, app, r[3], LoginField::Cookie, "Cookie", &app.cookie);
        let note = Span::styled("  Reuses student details from your last sign-in.", muted());
        frame.render_widget(Paragraph::new(note), r[5]);
    } else {
        draw_login_field(frame, app, r[3], LoginField::Email, "Email", &app.email);
        draw_login_field(frame, app, r[4], LoginField::Password, "Password", &app.password);
        let focused = app.login_field == LoginField::Remember;
        let rest = spans_then(frame, r[6], vec![Span::styled(if focused { "▸ " } else { "  " }, accent())], 0);
        let label = Line::from(vec![
            Span::styled("Remember on this device", if focused { strong() } else { soft() }),
            Span::styled("  (for weekly auto-run)", muted()),
        ]);
        hit(app, slice(r[6], 0, 2 + 4 + label.width() as u16), Target::LoginField(LoginField::Remember));
        frame.render_widget(checkbox(label, app.remember_creds, focused), rest);
    }

    let submit_focused = app.login_field == LoginField::Submit;
    let label = if app.busy {
        format!(" {} {} ", spinner(app), if app.cookie_mode { "Connecting…" } else { "Signing in…" })
    } else if app.cookie_mode {
        " Import & connect ".to_string()
    } else {
        " Sign in ".to_string()
    };
    let style = if submit_focused || app.busy {
        Style::default().fg(pal().text_on_accent).bg(pal().accent).add_modifier(Modifier::BOLD)
    } else {
        accent().add_modifier(Modifier::BOLD)
    };
    let submit_row = if app.cookie_mode { r[7] } else { r[8] };
    hit(app, slice(submit_row, 0, 2 + label.chars().count() as u16 + 3), Target::LoginField(LoginField::Submit));
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(if submit_focused { "▸ " } else { "  " }, accent()),
            Span::styled(label, style),
            Span::styled("  ↵", muted()),
        ])),
        submit_row,
    );

    let hint = if let Some(err) = &app.login_error {
        Line::from(Span::styled(truncate(err, inner.width as usize * 2), Style::default().fg(pal().err)))
    } else if app.cookie_mode {
        Line::from(vec![Span::styled("ctrl+k", soft().bold()), Span::styled(" back to password sign-in", muted())])
    } else {
        Line::from(vec![
            Span::styled("Rate-limited? ", muted()),
            Span::styled("ctrl+k", soft().bold()),
            Span::styled(" uses a session cookie instead", muted()),
        ])
    };
    let hint_area = body_below(inner, submit_row.y + 2 - inner.y);
    if app.login_error.is_none() {
        hit(app, row_at(hint_area, hint_area.y), Target::LoginCookieToggle);
    }
    frame.render_widget(Paragraph::new(hint).wrap(Wrap { trim: false }), hint_area);

    // Footer under the card
    let foot = Rect {
        y: area.y + area.height - 1,
        height: 1,
        ..area
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("tab", soft().bold()),
            Span::styled(" next   ", muted()),
            Span::styled("↵", soft().bold()),
            Span::styled(" submit   ", muted()),
            Span::styled("esc", soft().bold()),
            Span::styled(if app.client.is_some() { " back" } else { " quit" }, muted()),
        ]))
        .alignment(Alignment::Center),
        foot,
    );
}

// ───────────────────────────── help ─────────────────────────────

fn help_group(view: View) -> (&'static str, &'static [(&'static str, &'static str)]) {
    match view {
        View::Run => (
            "Run",
            &[
                ("↑ ↓", "start · end · run"),
                ("← →  shift ±7", "step date"),
                ("e / ⌫", "type a date"),
                ("↵ / r", "run · d reset dates · l log"),
            ],
        ),
        View::Passes => (
            "Passes",
            &[("a / A", "approve selected / all pending"), ("c", "cancel (asks first)"), ("r", "refresh")],
        ),
        View::Leave => (
            "Leave / OD",
            &[
                ("↑ ↓  ↵", "move through the form"),
                ("← → / space", "change type · scope · AM/PM"),
                ("dates  ← → / [ ]", "±1 / ±7 days · e types one"),
                ("periods  space a", "toggle one · select all"),
                ("reason  ctrl+v/y", "paste / copy (cmd+v too)"),
                ("ctrl+s / ↵ Apply", "apply the leave"),
                ("↓ past Apply · l", "recent leaves · c cancels"),
                ("t · r", "today · refresh"),
            ],
        ),
        View::Timetable => (
            "Timetable",
            &[
                ("w", "toggle Day ↔ Week grid"),
                ("← →", "previous / next day"),
                ("[ ]  shift ← →", "back / ahead a week"),
                ("t", "jump to today"),
                ("↑ ↓  j k", "scroll the day / week"),
                ("week  pgup pgdn", "scroll the grid a page"),
                ("week  ↵", "open the selected day"),
                ("r", "refresh the day / week"),
            ],
        ),
        View::Attendance => (
            "Attendance",
            &[
                ("↑ ↓  ↵", "select subject · open its log"),
                ("f", "log: absent · present · all"),
                ("log  ↵ on absent", "apply OD for that period"),
                ("OD  tab · ↑↓ space", "leave type · pick periods"),
                ("OD  ctrl+v / ctrl+y", "paste / copy the reason"),
                ("esc / ⌫", "close OD · back to subjects"),
                ("r", "refresh"),
            ],
        ),
        View::Defaults => (
            "Defaults",
            &[
                ("← → ↵", "change (auto-saves)"),
                ("time  ← → / [ ]", "±30 / ±15 minutes"),
                ("time  h H · space", "±1 hour · AM/PM"),
                ("theme  ← → ↵", "cycle the colour theme (live)"),
                ("t", "toggle weekly auto-run"),
                ("x / l", "dry run / cron.log"),
            ],
        ),
    }
}

/// Global keys plus the current view's keys.
fn draw_help(frame: &mut Frame, app: &App, area: Rect) {
    let everywhere: (&str, &[(&str, &str)]) = (
        "Everywhere",
        &[
            ("1–6 / tab", "switch view"),
            ("ctrl+p", "command palette (fuzzy search)"),
            ("mouse", "click tabs · rows · ‹ › · buttons; wheel"),
            ("ctrl+s", "run now (apply on Leave)"),
            ("ctrl+r", "refresh passes & leaves"),
            ("ctrl+l", "sign in / switch account"),
            ("q / esc", "quit"),
        ],
    );
    let groups = [everywhere, help_group(app.view)];
    let mut lines = Vec::new();
    for (i, (title, keys)) in groups.iter().enumerate() {
        if i > 0 {
            lines.push(Line::default());
        }
        lines.push(Line::from(section(title)));
        for (k, d) in keys.iter() {
            lines.push(Line::from(vec![
                Span::styled(format!("  {k:<19}"), accent()),
                Span::styled(d.to_string(), soft()),
            ]));
        }
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled("any key closes", muted())).alignment(Alignment::Right));
    let modal = draw_modal(frame, area, Line::from(Span::styled(" keys ", soft())), muted(), lines, 56);
    modal_hits(app, area, modal);
}

// ───────────────────────────── command palette ─────────────────────────────

/// Most result rows the palette shows at once.
const PALETTE_MAX_ROWS: u16 = 12;

fn category_style(c: Category) -> Style {
    let fg = match c {
        Category::View => pal().accent,
        Category::Action => pal().ok,
        Category::Theme => pal().accent_alt,
        Category::Subject => pal().warn,
    };
    Style::default().fg(fg).bg(pal().chip_bg).add_modifier(Modifier::BOLD)
}

/// `title` cut to `room` columns, with the fuzzy-matched chars in the accent colour.
fn highlighted_title(title: &str, indices: &[usize], room: usize, base: Style) -> Vec<Span<'static>> {
    let shown = truncate(title, room);
    let cut = if shown.chars().count() < title.chars().count() { shown.chars().count() - 1 } else { usize::MAX };
    let hl = accent().add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut run = String::new();
    let mut run_hl = false;
    for (i, c) in shown.chars().enumerate() {
        let on = i < cut && indices.contains(&i);
        if on != run_hl && !run.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut run), if run_hl { hl } else { base }));
        }
        run_hl = on;
        run.push(c);
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, if run_hl { hl } else { base }));
    }
    spans
}

/// The `ctrl+p` palette: a `tui-popup` with a `›` prompt and `tui-input` query, the fuzzy-matched
/// commands (category badge · title with matches highlighted · key hint) and a key legend.
fn draw_palette(frame: &mut Frame, app: &App, area: Rect) {
    let Some(p) = &app.palette else {
        return;
    };
    let items = app.palette_items();
    let total = app.palette_catalog().len();
    let rows_cap = area.height.saturating_sub(7 + 2).clamp(3, PALETTE_MAX_ROWS);
    app.palette_capacity.set(rows_cap as usize);
    let inner_w = area.width.saturating_sub(6).min(76);
    let inner_h = rows_cap + 3; // query, rule, results, legend

    let title = Line::from(vec![Span::styled(" commands ", soft())]);
    let popup = Popup::new(KnownSizeWrapper { inner: Paragraph::new(""), width: inner_w as usize, height: inner_h as usize })
        .title(title)
        .border_set(border::ROUNDED)
        .border_style(accent());
    let mut state = PopupState::default();
    frame.render_stateful_widget(popup, area, &mut state);
    let Some(pa) = *state.area() else {
        return;
    };
    modal_hits(app, area, pa);
    let inner = Rect { x: pa.x + 1, y: pa.y + 1, width: pa.width.saturating_sub(2), height: pa.height.saturating_sub(2) };
    let inner = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
    if inner.height < 4 {
        return;
    }
    let [query_row, rule_row, results, legend] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(1), Constraint::Length(1)]).areas(inner);

    // Query: `› ` prompt, the input, and the match count on the right.
    let count = if p.input.value().trim().is_empty() {
        format!("{total} commands")
    } else {
        format!("{} of {total}", items.len())
    };
    let count_w = count.chars().count() as u16;
    frame.render_widget(Paragraph::new(Span::styled("› ", accent().add_modifier(Modifier::BOLD))), query_row);
    frame.render_widget(Paragraph::new(Span::styled(count, muted())).alignment(Alignment::Right), query_row);
    let field = Rect { x: query_row.x + 2, width: query_row.width.saturating_sub(2 + count_w + 2), ..query_row };
    hit(app, query_row, Target::PaletteInput);
    if p.input.value().is_empty() {
        let ph = Paragraph::new(Span::styled("Type a command, view, theme or subject…", muted()));
        frame.render_widget(ph, field);
        frame.set_cursor_position(Position::new(field.x, field.y));
    } else {
        draw_input(frame, &p.input, field, false, true);
    }
    frame.render_widget(Paragraph::new(Span::styled("─".repeat(rule_row.width as usize), Style::default().fg(pal().divider))), rule_row);

    // Results.
    hit(app, results, Target::Scroll(ScrollZone::Palette));
    if items.is_empty() {
        let msg = vec![
            Line::from(Span::styled("No matching commands", soft())),
            Line::from(Span::styled("try fewer letters · esc closes", muted())),
        ];
        empty_state(frame, results, msg);
    } else {
        let cap = results.height as usize;
        let mut view = p.clone();
        view.clamp(items.len(), cap);
        let overflow = items.len() > cap;
        let list = Rect { width: results.width.saturating_sub(u16::from(overflow) * 2), ..results };
        for (k, (i, item)) in items.iter().enumerate().skip(view.scroll).take(cap).enumerate() {
            let row = row_at(list, list.y + k as u16);
            let selected = i == view.selected;
            if selected {
                frame.render_widget(Block::new().style(Style::default().bg(pal().highlight_bg)), row);
            }
            hit(app, row, Target::PaletteRow(i));
            let cmd = &item.cmd;
            let right = if cmd.active {
                Span::styled("✓ current ", Style::default().fg(pal().ok))
            } else if cmd.hint.is_empty() {
                Span::raw("")
            } else {
                Span::styled(format!("{} ", cmd.hint), soft().add_modifier(Modifier::BOLD))
            };
            let badge = Span::styled(format!(" {:<7} ", cmd.category.badge()), category_style(cmd.category));
            let room = (row.width as usize).saturating_sub(2 + badge.width() + 1 + right.width() + 2);
            let base = if selected { strong() } else { Style::default() };
            let mut spans = vec![Span::styled(if selected { "▸ " } else { "  " }, accent()), badge, Span::raw(" ")];
            spans.extend(highlighted_title(&cmd.title, &item.indices, room, base));
            frame.render_widget(Paragraph::new(Line::from(spans)), row);
            frame.render_widget(Paragraph::new(right).alignment(Alignment::Right), row);
        }
        if overflow {
            let mut sb = ScrollbarState::new(items.len().saturating_sub(cap) + 1).position(view.scroll);
            frame.render_stateful_widget(
                Scrollbar::new(ScrollbarOrientation::VerticalRight)
                    .begin_symbol(None)
                    .end_symbol(None)
                    .track_style(muted())
                    .thumb_style(accent()),
                results,
                &mut sb,
            );
        }
    }

    // Legend.
    let mut spans: Vec<Span> =
        [("↵", "run"), ("↑↓ tab", "select"), ("esc", "close")].iter().flat_map(|(k, l)| key_hint(k, l)).collect();
    spans.pop();
    frame.render_widget(Paragraph::new(Line::from(spans)).alignment(Alignment::Right), legend);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::academics::tests::{sample_attendance_output, sample_timetable_output};
    use crate::academics::{AttendanceLogEntry, Holiday};
    use crate::app::tests::{leave_rec, record, signed_in, test_app, thu};
    use crate::app::{AttendanceLogView, LogEntry, View};
    use serde_json::{Value, json};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    fn text(buf: &Buffer) -> String {
        let area = buf.area;
        let mut out = String::new();
        for y in 0..area.height {
            for x in 0..area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn render(app: &App, w: u16, h: u16) -> String {
        render_with_cursor(app, w, h).0
    }

    /// The screen plus where the frame put the terminal cursor (`None` = hidden).
    fn render_with_cursor(app: &App, w: u16, h: u16) -> (String, Option<(u16, u16)>) {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, app)).unwrap();
        let backend = term.backend();
        let p = backend.cursor_position();
        (text(backend.buffer()), backend.cursor_visible().then_some((p.x, p.y)))
    }

    fn populated() -> App {
        let (mut app, _) = test_app();
        signed_in(&mut app);
        app.passes = vec![
            record("p1", "2026-12-19T01:00:00Z", "SUB", "SUB"),
            record("p2", "2026-12-18T01:00:00Z", "APPRVD", "APPRVD"),
            record("p3", "2026-12-01T01:00:00Z", "CNCL", "APPRVD"),
        ];
        app
    }

    const SIZES: [(u16, u16); 2] = [(80, 24), (120, 36)];

    fn with_timetable(mut app: App) -> App {
        app.tt_cache.insert(thu(), DayTimetable::from_output(&sample_timetable_output()).unwrap());
        app.view = View::Timetable;
        app
    }

    fn with_attendance(mut app: App) -> App {
        app.att = Some(AttendanceSummary::from_output(&sample_attendance_output()).unwrap());
        app.view = View::Attendance;
        app
    }

    fn sample_log() -> Vec<AttendanceLogEntry> {
        AttendanceLogEntry::list_from_output(&json!({"data": [
            {"ForDate": "2026-12-15T00:00:00Z", "FrTime": "11:00 AM", "ToTime": "11:50 AM", "present": false,
             "LvTy": "Medical", "LeaveSt": "Approved"},
            {"ForDate": "2026-12-14T00:00:00Z", "FrTime": "11:00 AM", "ToTime": "11:50 AM", "present": true},
            {"ForDate": "2026-12-10T00:00:00Z", "FrTime": "11:00 AM", "ToTime": "11:50 AM", "present": false}
        ]}))
        .unwrap()
    }

    fn open_log(app: &mut App, filter: LogFilter) {
        let subject = app.att.as_ref().unwrap().subjects[1].clone();
        app.att_log_cache.insert(subject.id.clone(), sample_log());
        app.att_log = Some(AttendanceLogView { filter, ..AttendanceLogView::new(subject) });
    }

    fn footer(s: &str) -> &str {
        s.lines().last().unwrap()
    }

    #[test]
    fn run_view_renders_at_both_sizes() {
        let app = populated();
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("camu"), "{w}x{h}\n{s}");
            assert!(s.contains("1 Run") && s.contains("3 Leave") && s.contains("6 Def"), "numbered tabs\n{s}");
            assert!(s.contains("CRON OFF"));
            assert!(s.contains("Week End Gate Pass"));
            assert!(
                (s.contains("Thu, 17 Dec 2026") || s.contains("Thu, 17 December 2026"))
                    && (s.contains("Thu, 24 Dec 2026") || s.contains("Thu, 24 December 2026")),
                "{s}"
            );
            assert!(s.contains("▶ Run"));
            assert!(s.contains("PLAN"));
            assert!(s.contains("APPROVE"), "pending Sat 19 Dec is approved\n{s}");
            assert!(s.contains("DONE"));
            assert!(s.contains("READY"));
            let last = s.lines().last().unwrap();
            assert!(last.contains("help") && last.contains("quit"), "footer: {last}");
        }
    }

    #[test]
    fn run_view_shows_progress_log() {
        let mut app = populated();
        app.show_run_log = true;
        app.busy = true;
        app.progress_done = 2;
        app.progress_total = 8;
        app.run_log = vec![
            LogEntry { kind: LogKind::Info, text: "8 date(s)".into() },
            LogEntry { kind: LogKind::Success, text: "Thu 17 Dec · created & approved".into() },
            LogEntry { kind: LogKind::Error, text: "Fri 18 Dec · boom".into() },
        ];
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("RUNNING") && s.contains("2/8"), "{s}");
            assert!(s.contains("created & approved") && s.contains("✗ Fri 18 Dec"));
        }
    }

    #[test]
    fn passes_view_renders() {
        let mut app = populated();
        app.view = View::Passes;
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("RECENT PASSES"), "{s}");
            assert!(s.contains("1 pending") && s.contains("3 total"));
            assert!(s.contains("Sat 19 Dec") && s.contains("● Pending"));
            assert!(s.contains("Approved") && s.contains("Cancelled"));
            assert!(s.contains("01:00 → 23:00"));
            assert!(s.contains("Pass 1") || s.contains("Passes 1"), "tab shows pending count\n{s}");
        }
        assert!(render(&app, 120, 36).contains("TYPE"));
    }

    #[test]
    fn defaults_view_renders() {
        let mut app = populated();
        app.view = View::Defaults;
        app.show_cron_output = true;
        app.cron_status.log_tail = vec!["  OK   2026-12-18 (Fri) — created & parent-approved".into()];
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            for label in [
                "Gate pass type",
                "Default range",
                "From time",
                "To time",
                "Reason",
                "Day filter",
                "Mode",
                "Auto-approve",
                "Skip duplicates",
                "WEEKLY AUTO-RUN",
                "Cron job",
                "Next run",
                "Dry run",
                "Recent log",
            ] {
                assert!(s.contains(label), "missing {label} at {w}x{h}\n{s}");
            }
            assert!(s.contains("7 days") && s.contains("1:00 AM") && s.contains("11:00 PM"));
            assert!(s.contains("22h window"), "{s}");
            assert!(s.contains("Every day") && s.contains("One pass per day"));
        }
        assert!(render(&app, 120, 36).contains("CRON.LOG"));
        // 80x24 has no room below the cron rows: the log replaces the settings while a cron row is selected.
        app.defaults_field = DefaultsField::CronLog;
        let s = render(&app, 80, 24);
        assert!(s.contains("CRON.LOG") && s.contains("created & parent-approved"), "{s}");
    }

    /// Every Defaults row, top to bottom.
    const DEFAULT_LABELS: [&str; 18] = [
        "Gate pass type",
        "Default range",
        "From time",
        "To time",
        "Reason",
        "Day filter",
        "Mode",
        "Auto-approve",
        "Skip duplicates",
        "Min attendance",
        "Theme",
        "WEEKLY AUTO-RUN",
        "Cron job",
        "Next run",
        "Dry run",
        "Recent log",
        "Uses the defaults above",
        "changes save automatically",
    ];

    #[test]
    fn defaults_fit_80x24_without_clipping() {
        let mut app = populated();
        app.view = View::Defaults;
        for f in DefaultsField::all() {
            app.defaults_field = f;
            for (w, h) in SIZES {
                let s = render(&app, w, h);
                for label in DEFAULT_LABELS {
                    assert!(s.contains(label), "{f:?}: missing {label} at {w}x{h}\n{s}");
                }
                assert!(footer(&s).contains("quit"), "footer intact\n{s}");
            }
        }
        // 80x24: all 20 body rows are used — the cron note is the last one, right above the footer.
        let s = render(&app, 80, 24);
        let lines: Vec<&str> = s.lines().collect();
        let note = lines.iter().position(|l| l.contains("Uses the defaults above")).unwrap();
        assert_eq!(note, 22, "\n{s}");
        let theme = lines.iter().position(|l| l.contains("Theme")).unwrap();
        let cron = lines.iter().position(|l| l.contains("WEEKLY AUTO-RUN")).unwrap();
        assert_eq!(cron, theme + 2, "one blank row between the sections\n{s}");
    }

    #[test]
    fn defaults_settings_scroll_on_short_terminals() {
        let mut app = populated();
        app.view = View::Defaults;
        app.defaults_field = DefaultsField::Theme;
        // 80x20 leaves 16 body rows: the settings list scrolls, the cron block stays whole.
        let s = render(&app, 80, 20);
        assert!(s.contains("▸ Theme"), "selected row scrolled into view\n{s}");
        for label in ["WEEKLY AUTO-RUN", "Cron job", "Next run", "Dry run", "Recent log", "Uses the defaults above"] {
            assert!(s.contains(label), "missing {label}\n{s}");
        }
        assert!(!s.contains("Gate pass type"), "top rows scrolled away\n{s}");
        app.defaults_field = DefaultsField::PassType;
        let s = render(&app, 80, 20);
        assert!(s.contains("▸ Gate pass type") && !s.contains("  Theme "), "\n{s}");
    }

    #[test]
    fn every_theme_renders_every_view_at_both_sizes() {
        use crate::theme::Theme;
        let mut app = with_attendance(with_timetable(populated()));
        for theme in Theme::ALL {
            app.config.theme = theme;
            let p = theme.palette();
            for (w, h) in SIZES {
                for v in View::ALL {
                    app.view = v;
                    let buf = render_buf(&app, w, h);
                    let s = text(&buf);
                    assert!(s.contains("camu") && footer(&s).contains("quit"), "{theme:?} {v:?} {w}x{h}\n{s}");
                    let brand = find(&buf, "camu").unwrap();
                    assert_eq!(buf[brand].fg, p.accent, "{theme:?}: brand uses the accent");
                }
                app.view = View::Defaults;
                app.defaults_field = DefaultsField::Theme;
                let buf = render_buf(&app, w, h);
                let s = text(&buf);
                assert!(s.contains(&format!("‹ {} ›", theme.label())), "{theme:?} {w}x{h}\n{s}");
                for label in DEFAULT_LABELS {
                    assert!(s.contains(label), "{theme:?}: missing {label} at {w}x{h}\n{s}");
                }
                let swatch = find(&buf, "●●●●●").unwrap();
                assert_eq!(buf[swatch].fg, p.accent);
                assert_eq!(buf[(swatch.0 + 3, swatch.1)].fg, p.err);
            }
        }
    }

    #[test]
    fn named_themes_recolour_pills_rows_and_toasts() {
        use crate::theme::Theme;
        let mut app = with_timetable(populated());
        app.config.theme = Theme::Gruvbox;
        let p = Theme::Gruvbox.palette();
        let buf = render_buf(&app, 80, 24);
        let day = find(&buf, " Day ").unwrap();
        assert_eq!((buf[day].bg, buf[day].fg), (p.accent, p.text_on_accent), "active pill");
        app.view = View::Passes;
        let buf = render_buf(&app, 120, 36);
        let pending = find(&buf, "● Pending").unwrap();
        assert_eq!(buf[pending].fg, p.warn);
        assert_eq!(buf[(pending.0 + 2, pending.1)].bg, p.highlight_bg, "selected row");
        app.toast(Tone::Error, "nope");
        let buf = render_buf(&app, 80, 24);
        let (x, y) = find(&buf, "nope").unwrap();
        assert_eq!(buf[(x - 2, y)].fg, p.err, "toast bar follows the theme");
        // Switching back restores the original named colours.
        app.config.theme = Theme::Default;
        let buf = render_buf(&app, 80, 24);
        let (x, y) = find(&buf, "nope").unwrap();
        assert_eq!(buf[(x - 2, y)].fg, Color::Red);
    }

    #[test]
    fn defaults_editing_places_a_real_cursor() {
        let mut app = populated();
        app.view = View::Defaults;
        app.defaults_field = DefaultsField::Reason;
        app.editing = Some(crate::app::Editing {
            target: EditTarget::Setting(DefaultsField::Reason),
            input: Input::new("late dinner".into()),
        });
        for (w, h) in SIZES {
            let (s, cursor) = render_with_cursor(&app, w, h);
            let (x, y) = cursor.expect("editing shows the terminal cursor");
            let row: Vec<char> = s.lines().nth(y as usize).unwrap().chars().collect();
            let before: String = row[..x as usize].iter().collect();
            assert!(before.ends_with("late dinner"), "cursor sits after the text: {before:?}");
            assert!(footer(&s).contains("save"));
        }
        // ← moves the cursor inside the text; typing inserts there.
        let edit = app.editing.as_mut().unwrap();
        for _ in 0..7 {
            edit.input.handle(tui_input::InputRequest::GoToPrevChar);
        }
        let (_, before) = render_with_cursor(&app, 80, 24);
        let (_, after) = {
            let edit = app.editing.as_mut().unwrap();
            edit.input.handle(tui_input::InputRequest::InsertChar('X'));
            render_with_cursor(&app, 80, 24)
        };
        assert_eq!(after.unwrap().0, before.unwrap().0 + 1);
        assert!(render(&app, 80, 24).contains("lateX dinner"));
        // Not editing → no cursor.
        app.editing = None;
        assert_eq!(render_with_cursor(&app, 80, 24).1, None);
    }

    #[test]
    fn run_date_editing_uses_an_input_field() {
        let mut app = populated();
        app.run_field = RunField::Start;
        app.editing = Some(crate::app::Editing { target: EditTarget::StartDate, input: Input::new("30 Dec 202".into()) });
        for (w, h) in SIZES {
            let (s, cursor) = render_with_cursor(&app, w, h);
            assert!(s.contains("30 Dec 202") && s.contains("17 Dec 2026"), "{s}");
            assert!(cursor.is_some());
        }
    }

    #[test]
    fn top_bar_labels_fit_every_width() {
        let mut app = populated();
        app.view = View::Timetable;
        let wide = render(&app, 120, 36);
        let top = wide.lines().next().unwrap();
        for label in
            ["1 Run", "2 Passes 1", "3 Leave", "4 Timetable", "5 Attendance", "6 Defaults", "Jane Doe", "CRON OFF"]
        {
            assert!(top.contains(label), "missing {label}: {top}");
        }
        // 80 cols: compact labels, two spaces apart, one line, nothing clipped.
        for v in View::ALL {
            app.view = v;
            let narrow = render(&app, 80, 24);
            let top = narrow.lines().next().unwrap();
            assert!(
                top.contains("1 Run  2 Pass 1  3 Leave  4 Time  5 Att  6 Def") && top.contains("CRON OFF"),
                "{v:?}: {top}"
            );
            assert!(top.contains("Jane Doe"), "{top}");
            assert!(narrow.lines().nth(1).unwrap().starts_with('─'), "top bar never wraps");
        }
        let tight = render(&app, 64, 20);
        let top = tight.lines().next().unwrap();
        for label in ["1 Run", "2 Pass", "3 Leave", "4 Time", "5 Att", "6 Def", "CRON OFF"] {
            assert!(top.contains(label), "short labels at 64 cols: {top}");
        }
        let min = render(&app, MIN_WIDTH, MIN_HEIGHT);
        let top = min.lines().next().unwrap();
        assert!(top.contains("6 Def") && top.contains("CRON OFF"), "fits at the minimum width: {top}");
    }

    /// The top bar's rule (second row).
    fn rule(s: &str) -> &str {
        s.lines().nth(1).unwrap()
    }

    #[test]
    fn cached_tag_shows_age_with_a_spinner_while_refreshing() {
        use crate::app::tests::cached_app;
        let (app, _) = cached_app();
        for (w, h) in SIZES {
            let buf = render_buf(&app, w, h);
            let s = text(&buf);
            let r = rule(&s);
            assert!(r.contains("cached 8m ago") && !r.contains("offline"), "{w}x{h}: {r}");
            assert!(SPINNER.iter().any(|sp| r.contains(sp)), "spinner while refreshing: {r}");
            assert!(r.starts_with('─') && r.ends_with('─'), "sits on the rule: {r}");
            assert_eq!(r.chars().count(), w as usize);
            // Subtle: plain soft text, no background.
            let (x, y) = find(&buf, "cached 8m ago").unwrap();
            assert_eq!(buf[(x, y)].bg, Color::Reset);
            // The cached data itself is on screen.
            assert!(s.contains("Week End Gate Pass") || s.contains("Jane Doe"), "{s}");
        }
    }

    #[test]
    fn offline_pill_is_amber_and_clickable() {
        use crate::app::tests::cached_app;
        let (mut app, _) = cached_app();
        app.handle_worker_event(crate::app::WorkerEvent::ReconnectFailed("Rate limited (HTTP 429 on /x): slow down".into()));
        for (w, h) in SIZES {
            let buf = render_buf(&app, w, h);
            let s = text(&buf);
            let r = rule(&s);
            assert!(r.contains(" offline · cached 8m ago "), "{w}x{h}: {r}");
            let (x, y) = find(&buf, "offline · cached").unwrap();
            assert_eq!(buf[(x, y)].bg, Theme::Default.palette().warn, "amber pill");
            assert!(footer(&s).contains("Offline"), "{}", footer(&s));
        }
        click(&mut app, 80, 24, Target::CachePill);
        assert!(app.cache_state.is_refreshing(), "clicking the pill retries");
    }

    #[test]
    fn fresh_data_has_no_tag_and_update_shows_its_own() {
        let mut app = populated();
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(!s.contains("cached") && !s.contains("offline") && !s.contains("available"), "{s}");
            assert!(rule(&s).chars().all(|c| c == '─'), "a bare rule: {}", rule(&s));
        }
        app.update_available = Some("0.6.0".into());
        for (w, h) in SIZES {
            let buf = render_buf(&app, w, h);
            let s = text(&buf);
            assert!(rule(&s).contains("↑ v0.6.0 available"), "{w}x{h}: {}", rule(&s));
            let (x, y) = find(&buf, "v0.6.0 available").unwrap();
            assert_eq!(buf[(x, y)].fg, Theme::Default.palette().accent);
            assert_eq!(s.lines().next().unwrap(), render(&populated(), w, h).lines().next().unwrap(), "tabs untouched");
        }
        click(&mut app, 120, 36, Target::UpdatePill);
        assert!(app.palette_items().first().is_some_and(|i| i.cmd.title == "Update camu-tui (v0.6.0 available)"));
    }

    #[test]
    fn offline_and_update_tags_fit_together_down_to_the_minimum_width() {
        use crate::app::tests::cached_app;
        let (mut app, _) = cached_app();
        app.handle_worker_event(crate::app::WorkerEvent::ReconnectFailed("GET /x failed: timed out".into()));
        app.update_available = Some("0.6.0".into());
        for (w, h) in SIZES {
            let r = rule(&render(&app, w, h)).to_string();
            assert!(r.contains("v0.6.0 available") && r.contains("offline · cached 8m ago"), "{w}x{h}: {r}");
            assert_eq!(r.chars().count(), w as usize);
        }
        let r = rule(&render(&app, MIN_WIDTH, MIN_HEIGHT)).to_string();
        assert!(r.contains("offline"), "{r}");
        assert_eq!(r.chars().count(), MIN_WIDTH as usize, "never overflows: {r}");
    }

    #[test]
    fn defaults_time_selector_renders_as_stepper() {
        let mut app = populated();
        app.status.text = "Ready.".into();
        app.view = View::Defaults;
        app.defaults_field = DefaultsField::FromTime;
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("◂") && s.contains("1:00") && s.contains("AM") && s.contains("▸"), "{w}x{h}\n{s}");
            assert!(s.contains("space AM/PM"), "hint at {w}x{h}\n{s}");
            assert!(!s.contains("1:00 AM▏"), "not a text box");
            assert!(footer(&s).contains("±30m") && footer(&s).contains("AM/PM"), "{}", footer(&s));
        }
        // An inverted window is flagged on the To row.
        app.config.from_time = "11:30 PM".into();
        app.defaults_field = DefaultsField::Reason;
        assert!(render(&app, 80, 24).contains("before From time"));
    }

    fn with_week(mut app: App) -> App {
        let week = WeekTimetable::from_output(&crate::academics::tests::sample_week_output(), week_monday(thu())).unwrap();
        app.wk_cache.insert(week.monday, week);
        app.view = View::Timetable;
        app.tt_mode = TtMode::Week;
        app
    }

    /// Buffer cell where `needle` first starts (rows are scanned as text; grid text is single-width).
    fn find(buf: &Buffer, needle: &str) -> Option<(u16, u16)> {
        let area = buf.area;
        for y in 0..area.height {
            let row: Vec<String> = (0..area.width).map(|x| buf[(x, y)].symbol().to_string()).collect();
            let line: String = row.concat();
            if let Some(byte) = line.find(needle) {
                // Map the byte offset back to a cell index.
                let mut acc = 0;
                for (x, sym) in row.iter().enumerate() {
                    if acc == byte {
                        return Some((x as u16, y));
                    }
                    acc += sym.len();
                }
            }
        }
        None
    }

    fn render_buf(app: &App, w: u16, h: u16) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, app)).unwrap();
        term.backend().buffer().clone()
    }

    #[test]
    fn week_grid_renders_classes_holidays_and_detail_strip() {
        let app = with_week(populated());
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            // Header: week range, tag, switcher.
            assert!(s.contains("◂  14 – 20 Dec 2026  ▸") && s.contains("This week"), "{w}x{h}\n{s}");
            assert!(s.contains("Day · Week") && s.contains(" w "), "{s}");
            assert!(s.contains("6 classes"), "{s}");
            // Columns: Mon–Sat; Sunday hidden (no class, not selected); selected + today markers.
            for d in ["Mon 14", "Tue 15", "Wed 16", "Fri 18", "Sat 19", "TIME"] {
                assert!(s.contains(d), "{d}\n{s}");
            }
            assert!(s.contains("▸ Thu 17 ●"), "{s}");
            assert!(!s.contains("Sun 20"), "{s}");
            // All-day lane with holidays.
            assert!(s.contains("all day") && s.contains("Founders'") && s.contains("Tech Fest"), "{s}");
            // Slots and truncated titles.
            assert!(s.contains("Data Stru") && s.contains("Discrete") && s.contains("Saturday"), "{s}");
            // Detail strip: date in words + full, untruncated titles.
            assert!(s.contains("▸ Thu, 17 Dec 2026") && s.contains("2 classes · 1 cancelled"), "{s}");
            assert!(s.contains("9:00 Data Structures") && s.contains("2:00 Compiler Design Lab"), "{s}");
            assert!(s.contains("↵ open day"));
            assert!(footer(&s).contains("day") && footer(&s).contains("quit"), "{}", footer(&s));
            assert!(!s.contains("▼"), "a normal week fits without scrolling\n{s}");
        }
        // Narrow: start time only; wide: range, full summary and room line.
        let narrow = render(&app, 80, 24);
        assert!(narrow.contains("9:00 AM") && narrow.contains("2:00 PM") && !narrow.contains("9:00–9:50"), "{narrow}");
        let wide = render(&app, 120, 36);
        assert!(wide.contains("9:00–9:50") && wide.contains("10:00–10:50") && wide.contains("2:00–3:30"), "{wide}");
        assert!(wide.contains("6 classes  ·  1 cancelled  ·  4 holidays"), "{wide}");
        assert!(wide.contains("Seminar Hall") && wide.contains("cancelled"), "{wide}");
        assert!(footer(&wide).contains("w day view") && footer(&wide).contains("↵ open day"), "{}", footer(&wide));
    }

    #[test]
    fn week_grid_styles_live_cancelled_and_selected() {
        let app = with_week(populated()); // Thu 9:20 → Data Structures is live
        for (w, h) in SIZES {
            let buf = render_buf(&app, w, h);
            let header = find(&buf, "▸ Thu 17").unwrap();
            assert_eq!(buf[header].fg, pal().accent, "selected day header is accented");
            // Thursday's Data Structures cell (same column as the Thu header) is live → green.
            let (x, _) = header;
            let row = (0..buf.area.height)
                .find(|&y| (x..x + 4).map(|i| buf[(i, y)].symbol()).collect::<String>() == "Data")
                .expect("Thu DS cell");
            assert_eq!(buf[(x, row)].fg, pal().ok, "{w}x{h}: live class is green");
            assert!(buf[(x, row)].modifier.contains(Modifier::BOLD));
            // Its time label is green too.
            let t = find(&buf, if w >= 120 { "9:00–9:50" } else { "9:00 AM" }).unwrap();
            assert_eq!(buf[t].fg, pal().ok);
            // Cancelled Discrete Maths on Thursday: muted + crossed out.
            let cancelled = (0..buf.area.height)
                .find(|&y| (x..x + 4).map(|i| buf[(i, y)].symbol()).collect::<String>() == "Disc")
                .expect("Thu cancelled cell");
            assert!(buf[(x, cancelled)].modifier.contains(Modifier::CROSSED_OUT));
            assert_eq!(buf[(x, cancelled)].fg, pal().muted);
            // Holiday header (Wed) is amber; holiday lane text is amber.
            assert_eq!(buf[find(&buf, "Wed 16").unwrap()].fg, pal().warn);
            assert_eq!(buf[find(&buf, "Founders").unwrap()].fg, pal().warn);
        }
        // Another week: no live highlight, no today marker.
        let mut app = app;
        app.tt_date = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        let next = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let out = json!({"data": [[{"_id": "n1", "start": "2026-12-24T09:00:00Z", "end": "2026-12-24T09:50:00Z",
                                    "title": "Data Structures"}], [], []]});
        app.wk_cache.insert(next, WeekTimetable::from_output(&out, next).unwrap());
        let buf = render_buf(&app, 80, 24);
        let s = text(&buf);
        let grid: String = s.lines().take(8).collect::<Vec<_>>().join("\n");
        assert!(s.contains("Next week") && s.contains("▸ Thu 24") && !grid.contains("●"), "{s}");
        let cell = find(&buf, "Data Stru").unwrap();
        assert_eq!(buf[cell].fg, Color::Reset, "selected-day class is plain bold, not live green");
        assert!(buf[cell].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn week_grid_shows_sunday_when_selected_or_busy() {
        let mut app = with_week(populated());
        app.tt_date = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("Sun 20") && s.contains("Mon 14") && s.contains("Thu 17"), "{w}x{h}\n{s}");
            assert!(s.contains("Sun, 20 Dec 2026") && s.contains("No classes scheduled."), "{s}");
        }
        // A Sunday class shows the column even when Thursday is selected.
        app.tt_date = thu();
        let mon = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let mut out = crate::academics::tests::sample_week_output();
        out["data"][1].as_array_mut().unwrap().push(json!({
            "_id": "sun1", "start": "2026-12-20T10:00:00Z", "end": "2026-12-20T11:00:00Z", "title": "Sunday Workshop"
        }));
        app.wk_cache.insert(mon, WeekTimetable::from_output(&out, mon).unwrap());
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("Sun 20") && s.contains("Sat 19"), "{w}x{h}\n{s}");
            // Seven columns: at 80 wide the markers tighten (`▸Thu 17●`), at 120 they keep their space.
            assert!(s.contains(if w >= 120 { "▸ Thu 17 ●" } else { "▸Thu 17●" }), "{s}");
            assert!(s.contains("Sunday"), "{s}");
        }
    }

    #[test]
    fn week_grid_empty_loading_error_and_signed_out() {
        let mut app = with_week(populated());
        let mon = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        app.wk_cache.insert(mon, WeekTimetable { monday: mon, ..WeekTimetable::default() });
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("No classes scheduled this week.") && s.contains("Free week"), "{w}x{h}\n{s}");
            assert!(s.contains("Thu, 17 Dec 2026"), "the detail strip still names the day\n{s}");
        }
        app.wk_cache.clear();
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("Loading the week") && s.contains("14 – 20 Dec 2026"), "{s}");
            assert!(s.contains("Day · Week"), "{s}");
        }
        app.wk_errors.insert(mon, "HTTP 500 on POST /api/Timetable/get".into());
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("Couldn't load the week") && s.contains("try again"), "{s}");
        }
        app.wk_inflight.insert(mon);
        app.wk_cache.insert(mon, WeekTimetable::from_output(&crate::academics::tests::sample_week_output(), mon).unwrap());
        assert!(render(&app, 120, 36).contains("refreshing"));
        app.ctx = None;
        app.wk_cache.clear();
        assert!(render(&app, 80, 24).contains("Not signed in"));
        // Year-boundary label.
        let mut app = with_week(populated());
        app.tt_date = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let s = render(&app, 120, 36);
        assert!(s.contains("28 Dec 2026 – 3 Jan 2027") && s.contains("in 2 weeks"), "{s}");
        app.tt_date = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        assert!(render(&app, 120, 36).contains("30 Nov – 6 Dec 2026"));
    }

    #[test]
    fn week_grid_scrolls_long_weeks_with_scrollbar() {
        let mut app = with_week(populated());
        let mon = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let classes: Vec<Value> = (0..14u32)
            .map(|i| {
                json!({
                    "_id": format!("x{i}"), "title": format!("Subject {i}"), "Location": "Room",
                    "start": format!("2026-12-15T{:02}:{:02}:00Z", 7 + i / 2, (i % 2) * 30),
                    "end": format!("2026-12-15T{:02}:{:02}:00Z", 7 + i / 2, (i % 2) * 30 + 25)
                })
            })
            .collect();
        let week = WeekTimetable::from_output(&json!({"data": [classes, null, null]}), mon).unwrap();
        assert_eq!(week.slots().len(), 14);
        app.wk_cache.insert(mon, week);
        app.tt_date = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        app.now_override = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap().and_hms_opt(6, 0, 0);
        let s = render(&app, 80, 24);
        assert!(s.contains("7:00 AM") && s.contains("Subject 0") && !s.contains("1:30 PM"), "{s}");
        assert!(s.contains("▲") && s.contains("▼") && s.contains("█"), "scrollbar\n{s}");
        assert!(s.contains("Mon 14") && s.contains("▸Tue 15●") && s.contains("Sat 19"), "columns still fit\n{s}");
        let cap = app.wk_capacity.get();
        assert!((1..14).contains(&cap), "capacity {cap}");
        // Scrolled to the end (and clamped).
        app.wk_scroll = 50;
        let s = render(&app, 80, 24);
        assert!(s.contains("1:30 PM") && !s.contains("7:00 AM"), "{s}");
        assert!(s.contains("Mon 14"), "header stays put while scrolling\n{s}");
        // 120x36 fits all fourteen (one line each), no scrollbar.
        app.wk_scroll = 0;
        let s = render(&app, 120, 36);
        assert!(s.contains("7:00–7:25") && s.contains("1:30–1:55") && !s.contains("▼"), "{s}");
        assert_eq!(app.wk_capacity.get(), 14);
    }

    #[test]
    fn timetable_header_switcher_and_help_mention_week() {
        let mut app = with_timetable(populated());
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("Day · Week") && s.contains("3 classes"), "{w}x{h}\n{s}");
            let buf = render_buf(&app, w, h);
            let day = find(&buf, "Day · Week").unwrap();
            assert_eq!(buf[day].bg, pal().accent, "Day is the active pill");
        }
        assert!(footer(&render(&app, 120, 36)).contains("w week view"));
        app.show_help = true;
        let s = render(&app, 120, 36);
        assert!(s.contains("toggle Day ↔ Week grid") && s.contains("open the selected day"), "{s}");
        app.tt_mode = TtMode::Week;
        app.show_help = false;
        let buf = render_buf(&app, 80, 24);
        let week = find(&buf, "Week ").unwrap();
        assert_eq!(buf[week].bg, pal().accent, "Week is the active pill");
    }

    #[test]
    fn timetable_renders_periods_badges_and_now() {
        let mut app = with_timetable(populated());
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("Thu, 17 Dec 2026") && s.contains("Today"), "{w}x{h}\n{s}");
            assert!(s.contains("◂") && s.contains("▸"));
            assert!(s.contains("9:00 – 9:50 AM") && s.contains("Period 1 · 50m"), "{s}");
            assert!(s.contains("Data Structures") && s.contains("Prof. Rao · Lab 2"));
            assert!(s.contains("┃"));
            assert!(s.contains("NOW") && s.contains("✓ Attended"), "9:20 → DS is running\n{s}");
            assert!(s.contains("CANCELLED") && s.contains("Discrete Maths"));
            assert!(s.contains("2:00 – 3:30 PM") && s.contains("1h 30m"));
            assert!(s.contains("Dr. Meera Iyer · LH-204 · Deadlocks"));
            assert!(s.contains("3 classes") && s.contains("1 cancelled"), "{s}");
            assert!(footer(&s).contains("day") && footer(&s).contains("quit"), "{}", footer(&s));
        }
        app.now_override = thu().and_hms_opt(10, 15, 0);
        let s = render(&app, 120, 36);
        assert!(s.contains("NEXT") && !s.contains(" NOW "), "{s}");
    }

    #[test]
    fn timetable_holiday_free_day_and_states() {
        let mut app = with_timetable(populated());
        app.tt_cache.insert(
            thu(),
            DayTimetable {
                periods: Vec::new(),
                holidays: vec![Holiday { title: "Founders' Day".into(), event_type: "Holiday".into(), working_type: "".into() }],
            },
        );
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("HOLIDAY") && s.contains("Founders' Day"), "{w}x{h}\n{s}");
        }
        // Holiday banner above periods when classes still run.
        let mut with_classes = DayTimetable::from_output(&sample_timetable_output()).unwrap();
        with_classes.holidays.push(Holiday { title: "Fest".into(), ..Holiday::default() });
        app.tt_cache.insert(thu(), with_classes);
        let s = render(&app, 80, 24);
        assert!(s.contains("HOLIDAY") && s.contains("Fest") && s.contains("Data Structures"), "{s}");

        app.tt_cache.insert(thu(), DayTimetable::default());
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("No classes scheduled for this day."), "{s}");
            assert!(s.contains("Free day"));
        }
        app.tt_cache.clear();
        assert!(render(&app, 80, 24).contains("Loading the timetable"));
        app.tt_errors.insert(thu(), "HTTP 500 on POST /api/Timetable/get".into());
        let s = render(&app, 80, 24);
        assert!(s.contains("Couldn't load the timetable") && s.contains("try again"), "{s}");
        app.ctx.as_mut().unwrap().cr_id.clear();
        app.tt_errors.clear();
        let s = render(&app, 80, 24);
        assert!(s.contains("Press Ctrl+L to re-sign in once to load program metadata."), "{s}");
        app.ctx = None;
        assert!(render(&app, 80, 24).contains("Not signed in"));
    }

    #[test]
    fn timetable_long_days_scroll_with_hint() {
        let mut app = with_timetable(populated());
        let mut day = DayTimetable::default();
        for i in 0..12u32 {
            let p: Period = serde_json::from_value(json!({
                "SubNa": format!("Subject {i}"), "PerNm": format!("Period {}", i + 1),
                "start": format!("2026-12-17T{:02}:00:00Z", 7 + i), "end": format!("2026-12-17T{:02}:50:00Z", 7 + i),
                "StaffNm": "Staff"
            }))
            .unwrap();
            day.periods.push(p);
        }
        app.tt_cache.insert(thu(), day);
        app.now_override = thu().and_hms_opt(6, 0, 0);
        let s = render(&app, 80, 24);
        assert!(s.contains("Subject 0") && !s.contains("Subject 11"), "{s}");
        assert!(s.contains("▲") && s.contains("▼") && s.contains("█"), "scrollbar\n{s}");
        let cap = app.tt_capacity.get();
        assert!((1..12).contains(&cap), "capacity {cap}");
        // 120x36 fits all twelve (compact, no scrollbar).
        let s = render(&app, 120, 36);
        assert!(s.contains("Subject 0") && s.contains("Subject 11") && !s.contains("▼"), "{s}");
        assert_eq!(app.tt_capacity.get(), 12);
        app.tt_scroll = 50;
        let s = render(&app, 80, 24);
        assert!(s.contains("Subject 11") && !s.contains("Subject 0 "), "scroll is clamped\n{s}");
        // A short day fits: no scrollbar.
        app.tt_cache.insert(thu(), DayTimetable::from_output(&sample_timetable_output()).unwrap());
        assert!(!render(&app, 120, 36).contains("▼"));
    }

    #[test]
    fn attendance_renders_summary_and_subjects() {
        let app = with_attendance(populated());
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("OVERALL") && s.contains("84.2%") && s.contains("128/152"), "{w}x{h}\n{s}");
            assert!(s.contains("THIS MONTH") && s.contains("88.0%") && s.contains("22/25"));
            assert!(s.contains("TARGET") && s.contains("75%") && s.contains("1 subject below"), "{s}");
            assert!(s.contains("Data Structures") && s.contains("82.4%") && s.contains("28/34"));
            assert!(s.contains("can skip +3") && s.contains("attend +6"), "{s}");
            assert!(s.contains("on edge") && s.contains("no classes"));
            assert!(s.contains("█") && s.contains("░"));
            assert!(s.contains("You can miss 3 more classes in a row"), "detail line\n{s}");
            assert!(footer(&s).contains("log"), "{}", footer(&s));
        }
        assert!(render(&app, 120, 36).contains("CS301"), "codes shown when wide");
    }

    #[test]
    fn attendance_log_drilldown_renders() {
        let mut app = with_attendance(populated());
        app.status.text = "Ready.".into();
        open_log(&mut app, LogFilter::Absent);
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("CS302 · Operating Systems"), "{w}x{h}\n{s}");
            assert!(s.contains("Absent 2") && s.contains("Present 1") && s.contains("All 3"), "{s}");
            assert!(s.contains("Tue 15 Dec 2026") && s.contains("11:00 – 11:50 AM") && s.contains("○ Absent"));
            assert!(!s.contains("● Present"), "filtered to absences\n{s}");
            assert!(s.contains("Medical · Approved"));
            assert!(s.contains("OVERALL"), "summary strip stays visible");
            assert!(footer(&s).contains("filter") && footer(&s).contains("back"), "{}", footer(&s));
        }
        app.att_log.as_mut().unwrap().filter = LogFilter::All;
        let s = render(&app, 80, 24);
        assert!(s.contains("● Present") && s.contains("○ Absent"));
        // Empty & loading & error states.
        app.att_log_cache.clear();
        app.att_log.as_mut().unwrap().loading = true;
        assert!(render(&app, 80, 24).contains("Loading the attendance log"));
        let log = app.att_log.as_mut().unwrap();
        log.loading = false;
        log.error = Some("HTTP 401".into());
        assert!(render(&app, 80, 24).contains("Couldn't load the attendance log"));
        let id = app.att_log.as_ref().unwrap().subject.id.clone();
        app.att_log_cache.insert(id, Vec::new());
        let log = app.att_log.as_mut().unwrap();
        log.error = None;
        log.filter = LogFilter::Absent;
        assert!(render(&app, 80, 24).contains("No absences"));
    }

    #[test]
    fn attendance_states_render() {
        let mut app = populated();
        app.view = View::Attendance;
        assert!(render(&app, 80, 24).contains("Loading attendance"));
        app.att_error = Some("Rate limited (HTTP 429)".into());
        let s = render(&app, 120, 36);
        assert!(s.contains("Couldn't load attendance") && s.contains("HTTP 429"), "{s}");
        app.ctx.as_mut().unwrap().pr_id.clear();
        assert!(render(&app, 80, 24).contains("re-sign in once"));
        let empty = with_attendance(populated());
        let mut empty = empty;
        empty.att.as_mut().unwrap().subjects.clear();
        assert!(render(&empty, 80, 24).contains("No subject-wise attendance yet."));
    }

    #[test]
    fn attendance_colors_follow_target() {
        assert_eq!(attendance_color(80.0, 75.0), pal().ok);
        assert_eq!(attendance_color(79.9, 75.0), pal().warn);
        assert_eq!(attendance_color(75.0, 75.0), pal().warn);
        assert_eq!(attendance_color(74.9, 75.0), pal().err);
    }

    #[test]
    fn login_renders_both_modes() {
        let (mut app, _) = test_app();
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("sign in") && s.contains("Portal") && s.contains("Email") && s.contains("Password"));
            assert!(s.contains("Remember") && s.contains("ctrl+k"), "{s}");
        }
        app.cookie_mode = true;
        app.cookie = "s%3Asecretvalue".into();
        app.login_field = LoginField::Cookie;
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("session cookie") && s.contains("Cookie") && s.contains("Import & connect"));
            assert!(!s.contains("secret") && !s.contains("%3A"), "cookie must be masked\n{s}");
            assert!(s.contains("•••••••••••••••") && s.contains("(15 chars)"), "{s}");
        }
    }

    /// Secrets never reach the screen buffer: not focused, focused, mid-edit, scrolled, or pasted.
    #[test]
    fn password_and_cookie_are_always_masked() {
        let (mut app, _) = test_app();
        app.email = "parent@example.com".into();
        app.password = "hunter2".into();
        let leaks = |s: &str| ["hunter", "unter2", "secret", "S3cr3t"].iter().any(|x| s.contains(x));
        for field in [LoginField::Email, LoginField::Password, LoginField::Submit] {
            app.login_field = field;
            for (w, h) in SIZES {
                let (s, _) = render_with_cursor(&app, w, h);
                assert!(!leaks(&s), "{field:?} {w}x{h}\n{s}");
                assert!(s.contains("•••••••") && s.contains("parent@example.com"), "{s}");
            }
        }
        // Cursor moved into the middle of the password: still masked, cursor on the mask.
        app.login_field = LoginField::Password;
        app.password.handle(tui_input::InputRequest::GoToPrevChar);
        app.password.handle(tui_input::InputRequest::GoToPrevChar);
        let (s, cursor) = render_with_cursor(&app, 80, 24);
        assert!(!leaks(&s));
        let (x, y) = cursor.unwrap();
        let row: Vec<char> = s.lines().nth(y as usize).unwrap().chars().collect();
        assert_eq!(row[..x as usize].iter().rev().take(5).collect::<String>(), "•••••", "cursor after 5 of 7 dots");
        // A long pasted password scrolls horizontally but stays masked.
        app.password = "S3cr3t-".repeat(20).as_str().into();
        let s = render(&app, 80, 24);
        assert!(!leaks(&s) && s.contains("••••••••••••••••••••"), "{s}");
        // Cookie mode with a long cookie.
        app.cookie_mode = true;
        app.login_field = LoginField::Cookie;
        app.cookie = format!("connect.sid=s%3A{}", "secret".repeat(30)).as_str().into();
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(!leaks(&s) && !s.contains("connect.sid=") && s.contains("(196 chars)"), "{s}");
        }
    }

    #[test]
    fn checkboxes_render_for_toggles() {
        let (mut app, _) = test_app();
        app.remember_creds = true;
        assert!(render(&app, 80, 24).contains("[✓] Remember on this device"));
        app.remember_creds = false;
        assert!(render(&app, 80, 24).contains("[ ] Remember on this device"));

        let mut app = populated();
        app.view = View::Defaults;
        app.config.skip_existing = false;
        app.cron_status.enabled = true;
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            let row = |label: &str| s.lines().find(|l| l.contains(label)).unwrap_or("").to_string();
            assert!(row("Auto-approve").contains("[✓] On"), "{s}");
            assert!(row("Skip duplicates").contains("[ ] Off"), "{s}");
            assert!(row("Cron job").contains("[✓] On"), "{s}");
        }
    }

    #[test]
    fn sliders_track_time_of_day_and_range() {
        let mut app = populated();
        app.view = View::Defaults;
        app.defaults_field = DefaultsField::FromTime;
        app.config.from_time = "12:00 PM".into();
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            let row = s.lines().find(|l| l.contains("From time")).unwrap();
            assert!(row.contains("12:00") && row.contains("PM") && row.contains("●"), "{row}");
            let (filled, empty) = (row.matches('━').count(), row.matches('─').count());
            assert!(filled > 0 && filled.abs_diff(empty) <= 2, "noon sits mid-track: {row}");
        }
        app.defaults_field = DefaultsField::RangeDays;
        let s = render(&app, 120, 36);
        let row = s.lines().find(|l| l.contains("Default range")).unwrap();
        assert!(row.contains("‹ 7 days ›") && row.contains("●") && row.contains("→ Thu 24 Dec"), "{row}");
        // Unselected rows stay plain text.
        app.defaults_field = DefaultsField::PassType;
        let s = render(&app, 120, 36);
        assert!(!s.lines().find(|l| l.contains("From time")).unwrap().contains('●'));
    }

    #[test]
    fn cancel_confirmation_is_a_modal() {
        let mut app = populated();
        app.view = View::Passes;
        app.pass_idx = 1;
        app.confirm_cancel = Some(app.passes[1].clone());
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("cancel pass") && s.contains("Cancel the pass for Fri 18 Dec?"), "{s}");
            assert!(s.contains("y cancel pass") && s.contains("any key keep it"));
            assert!(s.contains("╭") && s.contains("╯"));
            assert!(footer(&s).contains("cancel pass"), "{}", footer(&s));
        }
    }

    #[test]
    fn toasts_show_bottom_right_and_respect_tone() {
        let mut app = populated();
        app.toast(Tone::Success, "Saved reason");
        for v in View::ALL {
            app.view = v;
            for (w, h) in SIZES {
                let s = render(&app, w, h);
                let lines: Vec<&str> = s.lines().collect();
                let row = lines.iter().rposition(|l| l.contains("Saved reason")).expect("toast visible");
                assert_eq!(row, h as usize - 3, "sits just above the footer at {w}x{h}\n{s}");
                assert!(lines[row].trim_end().ends_with('▐'), "right-aligned: {:?}", lines[row]);
            }
        }
        app.toast = None;
        assert!(!render(&app, 80, 24).contains("Saved reason"));
        // Not on the sign-in card.
        let (mut login, _) = test_app();
        login.toast(Tone::Error, "nope");
        assert!(!render(&login, 80, 24).contains("nope"));
    }

    #[test]
    fn attendance_donuts_only_when_wide() {
        let app = with_attendance(populated());
        let wide = render(&app, 120, 36);
        let braille = |s: &str| s.chars().filter(|c| ('\u{2801}'..='\u{28FF}').contains(c)).count();
        assert!(braille(&wide) > 10, "donuts drawn at 120 cols\n{wide}");
        assert!(wide.contains("24 missed") && wide.contains("3 missed"), "{wide}");
        let narrow = render(&app, 80, 24);
        assert_eq!(braille(&narrow), 0, "no donuts at 80 cols\n{narrow}");
        assert!(narrow.contains("84.2%") && narrow.contains("128/152") && narrow.contains("█"));
    }

    #[test]
    fn help_overlay_and_tiny_terminal() {
        let mut app = populated();
        app.show_help = true;
        let s = render(&app, 80, 24);
        assert!(s.contains("keys") && s.contains("switch view") && s.contains("any key closes"));
        for v in View::ALL {
            app.view = v;
            let s = render(&app, 80, 24);
            assert!(s.contains(&v.title().to_uppercase()), "help for {v:?}\n{s}");
        }
        app.view = View::Defaults;
        assert!(render(&app, 80, 24).contains("±30 / ±15 minutes"));
        let tiny = render(&app, 40, 10);
        assert!(tiny.contains("enlarge"));
    }

    #[test]
    fn long_values_do_not_break_layout() {
        let mut app = populated();
        app.config.reason = "a very long reason that keeps going and going well past any column".into();
        app.config.pass_name = "An Extremely Long Gate Pass Type Name For Testing".into();
        app.status.text = "x".repeat(300);
        let mut app = with_attendance(with_timetable(app));
        for s in app.att.as_mut().unwrap().subjects.iter_mut() {
            s.name = "Introduction to an Extraordinarily Long-Named Interdisciplinary Elective".into();
        }
        for v in View::ALL {
            app.view = v;
            for (w, h) in SIZES {
                let s = render(&app, w, h);
                assert_eq!(s.lines().count(), h as usize);
                assert!(s.lines().last().unwrap().contains("quit"), "hints survive long status");
            }
        }
    }

    #[test]
    fn long_logs_pin_the_newest_line_with_a_scrollbar() {
        let mut app = populated();
        app.show_run_log = true;
        app.run_log = (1..=40).map(|i| LogEntry { kind: LogKind::Success, text: format!("entry {i}") }).collect();
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("entry 40") && !s.contains("entry 1 "), "{s}");
            assert!(s.contains("▲") && s.contains("▼"), "scrollbar shows hidden history\n{s}");
        }
        app.view = View::Defaults;
        app.show_cron_output = true;
        app.defaults_field = DefaultsField::CronLog;
        app.cron_status.log_tail = (1..=30).map(|i| format!("  OK   line {i}")).collect();
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("line 30") && !s.contains("line 1 "), "{s}");
        }
        // The attendance log scrolls row by row under a fixed header.
        let mut app = with_attendance(populated());
        open_log(&mut app, LogFilter::All);
        let id = app.att_log.as_ref().unwrap().subject.id.clone();
        let many: Vec<AttendanceLogEntry> = (0..30).flat_map(|_| sample_log()).collect();
        app.att_log_cache.insert(id, many);
        app.att_log.as_mut().unwrap().scroll = 5;
        let s = render(&app, 80, 24);
        assert!(s.contains("DATE") && s.contains("▼"), "{s}");
        assert_eq!(app.att_log_capacity.get(), 12, "13 body rows minus the header");
    }

    /// The OS log (filter All) with the 10 Dec absence selected and its periods cached.
    fn app_with_od_modal() -> App {
        let mut app = with_attendance(populated());
        app.status.text = "Ready.".into();
        open_log(&mut app, LogFilter::Absent);
        app.att_log.as_mut().unwrap().selected = 1;
        let periods =
            DayTimetable::from_output(&crate::leave::tests::uniq_periods_output()).unwrap().periods;
        let date = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        app.od_periods_cache.insert(date, periods);
        app.handle_key(crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Enter));
        assert!(app.od.is_some(), "↵ opens the modal");
        app
    }

    #[test]
    fn attendance_log_highlights_the_selected_row() {
        let mut app = with_attendance(populated());
        app.status.text = "Ready.".into();
        open_log(&mut app, LogFilter::All);
        app.att_log.as_mut().unwrap().selected = 2;
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            let row = s.lines().find(|l| l.contains("▸ Thu 10 Dec 2026")).unwrap_or_else(|| panic!("{w}x{h}\n{s}"));
            assert!(row.contains("○ Absent"), "{row}");
            assert!(!s.contains("▸ Tue 15 Dec"), "one highlighted row\n{s}");
            let header = s.lines().find(|l| l.contains("DATE") && l.contains("STATUS")).unwrap();
            assert!(header.contains("↵ apply OD"), "hint on the header: {header}");
            assert!(footer(&s).contains("apply OD"), "{}", footer(&s));
        }
        // The highlight is a real background, not just the marker.
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| draw(f, &app)).unwrap();
        let buf = term.backend().buffer().clone();
        let s = text(&buf);
        let y = s.lines().position(|l| l.contains("▸ Thu 10 Dec 2026")).unwrap() as u16;
        let x = s.lines().nth(y as usize).unwrap().chars().position(|c| c == 'T').unwrap() as u16;
        assert_eq!(buf[(x, y)].bg, pal().chip_bg);

        // A present row: no OD hint; an absent row with a leave says so.
        app.att_log.as_mut().unwrap().selected = 1;
        let s = render(&app, 80, 24);
        assert!(s.contains("▸ Mon 14 Dec 2026") && !s.contains("apply OD"), "{s}");
        app.att_log.as_mut().unwrap().selected = 0;
        let s = render(&app, 120, 36);
        assert!(s.contains("leave on file") && !footer(&s).contains("apply OD"), "{s}");
        // A selection past the screen scrolls into view.
        let id = app.att_log.as_ref().unwrap().subject.id.clone();
        app.att_log_cache.insert(id, (0..30).flat_map(|_| sample_log()).collect());
        app.att_log.as_mut().unwrap().selected = 89;
        let s = render(&app, 80, 24);
        assert!(s.contains("▸ Thu 10 Dec 2026"), "last row visible\n{s}");
    }

    #[test]
    fn od_modal_renders_with_a_focused_reason() {
        let mut app = app_with_od_modal();
        app.handle_paste("Smart India Hackathon\nfinals");
        for (w, h) in SIZES {
            let (s, cursor) = render_with_cursor(&app, w, h);
            for want in [
                "apply OD · period-wise",
                "Operating Systems",
                "Thu, 10 Dec 2026",
                "11:00 – 11:50 AM",
                "PERIODS",
                "1 of 5 selected · matched by time",
                "[✓] Period 3  11:00 – 11:50 AM   Operating Systems",
                "[ ] Period 2",
                "[ ]           9:00 – 9:50 AM",
                "Reason",
                "Smart India Hackathon finals",
                "╭",
                "╯",
            ] {
                assert!(s.contains(want), "missing {want:?} at {w}x{h}\n{s}");
            }
            assert!(s.contains("‹ OD ›"), "leave chip\n{s}");
            let (x, y) = cursor.expect("reason field has the cursor");
            let row: Vec<char> = s.lines().nth(y as usize).unwrap().chars().collect();
            let before: String = row[..x as usize].iter().collect();
            assert!(before.contains("Reason") && before.ends_with("finals"), "cursor after the reason: {before:?}");
            assert!(footer(&s).contains("apply") && footer(&s).contains("esc"), "{}", footer(&s));
            assert_eq!(s.lines().count(), h as usize);
        }

        // Leave types, period focus, errors and submitting.
        app.leave_types = Some(vec![
            crate::leave::LeaveType { code: "ML".into(), text: "Medical Leave".into() },
            crate::leave::LeaveType { code: "OD".into(), text: "On Duty".into() },
        ]);
        app.od.as_mut().unwrap().focus = crate::app::OdFocus::Periods;
        app.od.as_mut().unwrap().error = Some("Select at least one period (↑↓ then space).".into());
        for (w, h) in SIZES {
            let (s, cursor) = render_with_cursor(&app, w, h);
            assert!(s.contains("On Duty") && s.contains("tab change"), "{s}");
            assert!(s.contains("▸ [✓] Period 3"), "period cursor\n{s}");
            assert!(s.contains("Select at least one period"), "{s}");
            assert!(footer(&s).contains("toggle"), "{}", footer(&s));
            assert_eq!(cursor, None, "no text cursor while picking periods");
        }
        app.od.as_mut().unwrap().submitting = true;
        assert!(render(&app, 80, 24).contains("Applying OD for Thu, 10 Dec 2026"));

        // Loading and failed periods; empty reason placeholder.
        let mut app = app_with_od_modal();
        app.od_periods_cache.clear();
        app.od.as_mut().unwrap().matched = None;
        app.od.as_mut().unwrap().selected.clear();
        let (s, cursor) = render_with_cursor(&app, 80, 24);
        assert!(s.contains("Loading the day's periods") && s.contains("type or paste why"), "{s}");
        assert!(cursor.is_some());
        app.od_periods_errors.insert(NaiveDate::from_ymd_opt(2026, 12, 10).unwrap(), "HTTP 500".into());
        assert!(render(&app, 120, 36).contains("Couldn't load periods: HTTP 500"));
    }

    #[test]
    fn leave_view_renders_each_scope_at_both_sizes() {
        for scope in LeaveScope::ALL {
            let mut app = leave_view(scope);
            app.handle_paste("Smart India Hackathon\nfinals");
            for (w, h) in SIZES {
                let (s, cursor) = render_with_cursor(&app, w, h);
                assert_eq!(s.lines().count(), h as usize);
                for want in [
                    "APPLY LEAVE / OD",
                    "ctrl+s apply",
                    "‹ OD ›",
                    "Scope",
                    scope.label(),
                    "Start",
                    "Thu, 17 December 2026",
                    "Fri, 18 December 2026",
                    "2 days",
                    "Reason",
                    "Smart India Hackathon finals",
                    "▶ Apply OD",
                    "RECENT LEAVES & ODS",
                    "Fri 18 Dec",
                    "● Submitted",
                    "● Rejected",
                ] {
                    assert!(s.contains(want), "{scope:?} {w}x{h}: missing {want:?}\n{s}");
                }
                match scope {
                    LeaveScope::FullDay => assert!(!s.contains("Session") && !s.contains("Periods"), "{s}"),
                    LeaveScope::HalfDay => {
                        assert!(s.contains("Half on") && s.contains("‹ AM ›") && s.contains("AM half · Fri 18 Dec"), "{s}")
                    }
                    LeaveScope::PeriodWise => {
                        for want in ["1 of 5 selected", "[✓] Period 3  11:00 – 11:50 AM  Operating Systems", "[ ] Period 2", "1 period"] {
                            assert!(s.contains(want), "{w}x{h}: missing {want:?}\n{s}");
                        }
                    }
                }
                // Reason is focused after the paste: a real cursor right after the text.
                let (x, y) = cursor.expect("reason has the cursor");
                let row: Vec<char> = s.lines().nth(y as usize).unwrap().chars().collect();
                let before: String = row[..x as usize].iter().collect();
                assert!(before.contains("Reason") && before.ends_with("finals"), "{before:?}");
                assert!(footer(&s).contains("paste") && footer(&s).contains("apply"), "{}", footer(&s));
            }
            // At 120 cols the form and Recent sit side by side on the same rows.
            let s = render(&app, 120, 36);
            let row = s.lines().find(|l| l.contains("APPLY LEAVE / OD")).unwrap();
            assert!(row.contains("RECENT LEAVES & ODS"), "{row}");
            // At 80 cols Recent stacks below the form.
            let s = render(&app, 80, 24);
            let (form_y, recent_y) = (
                s.lines().position(|l| l.contains("APPLY LEAVE / OD")).unwrap(),
                s.lines().position(|l| l.contains("RECENT LEAVES & ODS")).unwrap(),
            );
            assert!(recent_y > form_y + 8, "{s}");
        }
    }

    #[test]
    fn leave_view_states_focus_and_cancel_modal() {
        let mut app = leave_view(LeaveScope::PeriodWise);
        // Period focus: marker on the cursor row, period footer, no text cursor.
        app.lv.field = LeaveField::Periods;
        app.lv.cursor = 1;
        for (w, h) in SIZES {
            let (s, cursor) = render_with_cursor(&app, w, h);
            assert!(s.contains("▸ [ ] Period 2") && s.contains("▸ Periods"), "{s}");
            assert!(footer(&s).contains("toggle") && footer(&s).contains("all"), "{}", footer(&s));
            assert_eq!(cursor, None);
        }
        // Loading / failed periods; empty reason placeholder.
        app.lv_periods_cache.clear();
        assert!(render(&app, 80, 24).contains("loading periods"));
        app.lv_periods_errors.insert(app.lv.range(), "HTTP 500".into());
        let s = render(&app, 120, 36);
        assert!(s.contains("couldn't load · r retries") && s.contains("HTTP 500"), "{s}");
        app.lv.field = LeaveField::Reason;
        assert!(render(&app, 80, 24).contains("type or paste why"));
        // Errors show inline above Apply; submitting shows a spinner.
        app.lv.field = LeaveField::Submit;
        app.lv.error = Some("Select at least one period (space toggles, a selects all).".into());
        assert!(render(&app, 80, 24).contains("Select at least one period"));
        app.lv.submitting = true;
        assert!(render(&app, 80, 24).contains("Applying OD…"));
        app.lv.submitting = false;
        // Institute leave types: code chip + label.
        app.leave_types = Some(vec![crate::leave::LeaveType { code: "ML".into(), text: "Medical Leave".into() }]);
        let s = render(&app, 80, 24);
        assert!(s.contains("‹ ML ›  Medical Leave") && s.contains("▶ Apply ML"), "{s}");

        // Recent focus: highlighted row, detail line, cancel footer.
        app.lv.field = LeaveField::Recent;
        app.lv.recent_idx = 1;
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("▸ Tue 08 Dec") && s.contains("2/3"), "{w}x{h}\n{s}");
            assert!(footer(&s).contains("cancel leave"), "{}", footer(&s));
        }
        assert!(render(&app, 120, 36).contains("rejected: No proof attached"));
        app.lv.recent_idx = 0;
        assert!(render(&app, 120, 36).contains("c cancels this leave"));
        // The confirmation is a tui-popup modal.
        app.confirm_leave_cancel = Some(app.leaves[0].clone());
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("cancel leave") && s.contains("Cancel OD for Fri 18 Dec?"), "{s}");
            assert!(s.contains("y cancel leave") && s.contains("any key keep it") && s.contains("╭"));
            assert!(footer(&s).contains("cancel leave"));
        }
        // Empty / signed-out Recent.
        app.confirm_leave_cancel = None;
        app.leaves.clear();
        app.lv.field = LeaveField::Type;
        assert!(render(&app, 80, 24).contains("No leaves or ODs yet."));
        app.ctx = None;
        assert!(render(&app, 80, 24).contains("Not signed in — press ctrl+l."));
    }

    #[test]
    fn leave_view_date_editing_uses_an_input_field() {
        let mut app = leave_view(LeaveScope::FullDay);
        app.lv.field = LeaveField::Start;
        app.editing = Some(crate::app::Editing {
            target: EditTarget::Leave(LeaveField::Start),
            input: Input::new("Wed, 30 Dec 20".into()),
        });
        for (w, h) in SIZES {
            let (s, cursor) = render_with_cursor(&app, w, h);
            assert!(s.contains("Wed, 30 Dec 20") && s.contains("17 Dec 2026 · 2026-12-17"), "{s}");
            assert!(cursor.is_some());
            assert!(footer(&s).contains("save"));
        }
    }

    /// The Leave view with periods cached for the form's range and three recent leaves.
    fn leave_view(scope: LeaveScope) -> App {
        let mut app = populated();
        app.status.text = "Ready.".into();
        app.view = View::Leave;
        app.lv.scope = scope;
        app.lv.end = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        app.lv.partial = app.lv.end;
        let periods = DayTimetable::from_output(&crate::leave::tests::uniq_periods_output()).unwrap().periods;
        app.lv_periods_cache.insert(app.lv.range(), periods);
        app.lv.selected = vec!["P3".into()];
        app.leaves = vec![
            leave_rec("S", "2026-12-18", "Submitted", true),
            leave_rec("R", "2026-12-08", "Rejected", false),
            leave_rec("A", "2026-12-01", "Approved", false),
        ];
        app.leaves[1].reject_reason = "No proof attached".into();
        app.leaves[2].leave_type = "Medical Leave".into();
        app
    }

    /// `cargo test dump_screens -- --ignored --nocapture` prints every view for eyeballing.
    #[test]
    #[ignore]
    fn dump_screens() {
        let mut app = with_attendance(with_timetable(populated()));
        app.status.text = "Signed in as Jane Doe · 1 pending approval.".into();
        app.status.tone = Tone::Success;
        for (w, h) in SIZES {
            for v in View::ALL {
                app.view = v;
                println!("── {v:?} {w}x{h} ──\n{}", render(&app, w, h));
            }
            app.view = View::Defaults;
            app.defaults_field = DefaultsField::FromTime;
            println!("── Defaults/time {w}x{h} ──\n{}", render(&app, w, h));
            app.defaults_field = DefaultsField::PassType;
            app.view = View::Attendance;
            open_log(&mut app, LogFilter::All);
            println!("── Attendance log {w}x{h} ──\n{}", render(&app, w, h));
            app.att_log = None;
            let (mut login, _) = test_app();
            login.email = "parent@example.com".into();
            login.password = "hunter2".into();
            println!("── Login {w}x{h} ──\n{}", render(&login, w, h));
            login.cookie_mode = true;
            login.login_field = LoginField::Cookie;
            println!("── Cookie {w}x{h} ──\n{}", render(&login, w, h));
        }
        app.view = View::Run;
        app.show_help = true;
        println!("── Help ──\n{}", render(&app, 80, 24));
        app.show_help = false;
        app.view = View::Passes;
        app.confirm_cancel = Some(app.passes[1].clone());
        app.toast(Tone::Success, "Approved Sat 19 Dec.");
        println!("── Cancel modal + toast ──\n{}", render(&app, 120, 36));
        app.confirm_cancel = None;
        app.view = View::Defaults;
        app.defaults_field = DefaultsField::RangeDays;
        println!("── Defaults/range 120x36 ──\n{}", render(&app, 120, 36));
        let mut pal = with_attendance(populated());
        open_palette(&mut pal, "");
        for (w, h) in SIZES {
            println!("── Palette {w}x{h} ──\n{}", render(&pal, w, h));
        }
        open_palette(&mut pal, "");
        open_palette(&mut pal, "os");
        println!("── Palette `os` 80x24 ──\n{}", render(&pal, 80, 24));
        let mut od = app_with_od_modal();
        od.handle_paste("Smart India Hackathon finals at IIT Delhi");
        for (w, h) in SIZES {
            println!("── Apply OD {w}x{h} ──\n{}", render(&od, w, h));
        }
        od.od = None;
        println!("── Log selection 80x24 ──\n{}", render(&od, 80, 24));
        for scope in LeaveScope::ALL {
            let mut lv = leave_view(scope);
            lv.handle_paste("Smart India Hackathon finals at IIT Delhi");
            for (w, h) in SIZES {
                println!("── Leave {scope:?} {w}x{h} ──\n{}", render(&lv, w, h));
            }
        }
        let mut lv = leave_view(LeaveScope::PeriodWise);
        lv.lv.field = LeaveField::Periods;
        lv.lv.cursor = 2;
        println!("── Leave periods focus 80x24 ──\n{}", render(&lv, 80, 24));
        lv.lv.field = LeaveField::Recent;
        lv.lv.recent_idx = 1;
        println!("── Leave recent focus 80x24 ──\n{}", render(&lv, 80, 24));
        println!("── Leave recent focus 120x36 ──\n{}", render(&lv, 120, 36));
        lv.confirm_leave_cancel = Some(lv.leaves[0].clone());
        println!("── Leave cancel modal 80x24 ──\n{}", render(&lv, 80, 24));
        lv.confirm_leave_cancel = None;
        lv.show_help = true;
        println!("── Leave help 80x24 ──\n{}", render(&lv, 80, 24));
    }

    #[test]
    fn truncate_helpers() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 6), "hello…");
        assert_eq!(truncate("abc", 0), "");
    }

    // ───────────────────────────── command palette & mouse ─────────────────────────────

    use crate::hitmap::{ScrollZone, Target};
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    fn open_palette(app: &mut App, query: &str) {
        app.handle_key(crossterm::event::KeyEvent::new(crossterm::event::KeyCode::Char('p'), KeyModifiers::CONTROL));
        for c in query.chars() {
            app.handle_key(crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char(c)));
        }
    }

    fn mouse(app: &mut App, kind: MouseEventKind, x: u16, y: u16) {
        app.handle_mouse(MouseEvent { kind, column: x, row: y, modifiers: KeyModifiers::NONE });
    }

    /// Draws a frame (which rebuilds the hit map) and returns where `target` was drawn.
    fn rect_of(app: &App, w: u16, h: u16, target: Target) -> Rect {
        render_buf(app, w, h);
        app.hits.borrow().find(target).unwrap_or_else(|| panic!("{target:?} not drawn at {w}x{h}\n{}", render(app, w, h)))
    }

    /// Draws a frame, then left-clicks the centre of `target`.
    fn click(app: &mut App, w: u16, h: u16, target: Target) {
        let r = rect_of(app, w, h, target);
        mouse(app, MouseEventKind::Down(MouseButton::Left), r.x + r.width / 2, r.y + r.height / 2);
    }

    /// Draws a frame, then scrolls the wheel over the centre of the frame's `zone`.
    fn wheel(app: &mut App, w: u16, h: u16, zone: ScrollZone, down: bool) {
        let r = rect_of(app, w, h, Target::Scroll(zone));
        let kind = if down { MouseEventKind::ScrollDown } else { MouseEventKind::ScrollUp };
        mouse(app, kind, r.x + r.width / 2, r.y + r.height / 2);
    }

    #[test]
    fn palette_renders_at_both_sizes_with_highlights() {
        let mut app = with_attendance(populated());
        open_palette(&mut app, "tokyo");
        for (w, h) in SIZES {
            let buf = render_buf(&app, w, h);
            let s = text(&buf);
            assert!(s.contains("commands") && s.contains("›"), "{w}x{h}\n{s}");
            assert!(s.contains("THEME") && s.contains("Theme: Tokyo Night"), "{w}x{h}\n{s}");
            assert!(s.contains(" of 31"), "match count\n{s}");
            assert!(s.contains("esc close"), "legend\n{s}");
            // `Tokyo` is drawn in the accent colour; the rest of the title isn't.
            let (x, y) = find(&buf, "Tokyo Night").unwrap();
            assert_eq!(buf[(x, y)].fg, Theme::Default.palette().accent);
            assert_ne!(buf[(x + 6, y)].fg, Theme::Default.palette().accent, "`Night` isn't matched");
            assert!(!s.lines().any(|l| l.chars().count() > w as usize));
            let (_, cursor) = render_with_cursor(&app, w, h);
            assert!(cursor.is_some(), "the query has a real cursor");
            assert!(footer(&s).contains("esc"), "footer follows the palette\n{s}");
        }
        // Every command fits and the list scrolls at both sizes.
        let mut app = with_attendance(populated());
        open_palette(&mut app, "");
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("VIEW") && s.contains("Go to Run") && s.contains("commands"), "{w}x{h}\n{s}");
            assert!(s.contains("ctrl+s") || w < 100, "key hints on the right\n{s}");
            assert!(s.contains("✓ current"), "active view / theme marked\n{s}");
        }
    }

    #[test]
    fn palette_shows_no_matching_commands() {
        let mut app = populated();
        open_palette(&mut app, "qqqqzz");
        for (w, h) in SIZES {
            let s = render(&app, w, h);
            assert!(s.contains("No matching commands"), "{w}x{h}\n{s}");
            assert!(s.contains("0 of"), "{s}");
        }
    }

    #[test]
    fn palette_mouse_rows_scroll_and_outside_click() {
        let mut app = with_attendance(populated());
        open_palette(&mut app, "");
        wheel(&mut app, 80, 24, ScrollZone::Palette, true);
        wheel(&mut app, 80, 24, ScrollZone::Palette, true);
        assert_eq!(app.palette.as_ref().unwrap().selected, 2, "the wheel moves the highlight");
        wheel(&mut app, 80, 24, ScrollZone::Palette, false);
        assert_eq!(app.palette.as_ref().unwrap().selected, 1);
        // Clicking the query or the frame does nothing; outside closes.
        click(&mut app, 80, 24, Target::PaletteInput);
        assert!(app.palette.is_some());
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 0, 0);
        assert!(app.palette.is_none(), "click outside dismisses");
        assert_eq!(app.view, View::Attendance, "…without switching tabs under it");

        // A result row runs its command.
        open_palette(&mut app, "go to time");
        click(&mut app, 120, 36, Target::PaletteRow(0));
        assert!(app.palette.is_none());
        assert_eq!(app.view, View::Timetable);
    }

    #[test]
    fn clicking_tabs_and_the_cron_pill() {
        let mut app = populated();
        for (w, h) in SIZES {
            for v in View::ALL {
                click(&mut app, w, h, Target::Tab(v));
                assert_eq!(app.view, v, "{w}x{h}");
            }
            click(&mut app, w, h, Target::Tab(View::Run));
            click(&mut app, w, h, Target::CronPill);
            assert_eq!((app.view, app.defaults_field), (View::Defaults, DefaultsField::Cron));
        }
        // Tab labels sit where they are drawn: the `4 Timetable` region holds that text.
        let buf = render_buf(&app, 120, 36);
        let r = app.hits.borrow().find(Target::Tab(View::Timetable)).unwrap();
        let label: String = (r.x..r.right()).map(|x| buf[(x, r.y)].symbol().to_string()).collect();
        assert_eq!(label, "4 Timetable");
    }

    #[test]
    fn run_view_mouse_steps_dates_and_runs() {
        let mut app = populated();
        click(&mut app, 120, 36, Target::RunStep(RunField::Start, -1));
        assert_eq!((app.run_field, app.start_date.as_str()), (RunField::Start, "2026-12-16"));
        click(&mut app, 80, 24, Target::RunStep(RunField::End, 1));
        assert_eq!((app.run_field, app.end_date.as_str()), (RunField::End, "2026-12-25"));
        // The `›` region covers the `›` glyph.
        let buf = render_buf(&app, 80, 24);
        let r = app.hits.borrow().find(Target::RunStep(RunField::End, 1)).unwrap();
        assert!((r.x..r.right()).any(|x| buf[(x, r.y)].symbol() == "›"));
        let r = app.hits.borrow().find(Target::RunStep(RunField::End, -1)).unwrap();
        assert!((r.x..r.right()).any(|x| buf[(x, r.y)].symbol() == "‹"));
        click(&mut app, 80, 24, Target::RunField(RunField::Start));
        assert_eq!(app.run_field, RunField::Start);
        click(&mut app, 80, 24, Target::RunButton);
        assert_eq!(app.run_field, RunField::Run);
        assert!(!app.busy, "no client → nothing runs, no network");
        click(&mut app, 80, 24, Target::RunEditDefaults);
        assert_eq!(app.view, View::Defaults);
    }

    #[test]
    fn run_plan_and_log_scroll_with_the_wheel() {
        let mut app = populated();
        app.end_date = "2027-01-20".into();
        let s = render(&app, 80, 24);
        assert!(s.contains("more"), "{s}");
        wheel(&mut app, 80, 24, ScrollZone::RunPlan, true);
        wheel(&mut app, 80, 24, ScrollZone::RunPlan, true);
        assert_eq!(app.plan_scroll, 2);
        assert!(render(&app, 80, 24).contains("2 above"));
        for _ in 0..100 {
            wheel(&mut app, 80, 24, ScrollZone::RunPlan, true);
        }
        let cap = app.plan_capacity.get();
        assert_eq!(app.plan_scroll, 35 - cap, "clamped to the last page");

        app.show_run_log = true;
        app.run_log = (0..40).map(|i| LogEntry { kind: LogKind::Info, text: format!("line {i}") }).collect();
        assert!(render(&app, 80, 24).contains("line 39"), "newest pinned");
        wheel(&mut app, 80, 24, ScrollZone::RunLog, false);
        wheel(&mut app, 80, 24, ScrollZone::RunLog, false);
        assert_eq!(app.run_log_scroll, 2);
        let s = render(&app, 80, 24);
        assert!(s.contains("line 37") && !s.contains("line 39"), "{s}");
        click(&mut app, 80, 24, Target::RunBackToPlan);
        assert!(!app.show_run_log);
    }

    #[test]
    fn passes_rows_click_and_scroll() {
        let mut app = populated();
        app.view = View::Passes;
        click(&mut app, 120, 36, Target::PassRow(2));
        assert_eq!(app.pass_idx, 2);
        wheel(&mut app, 120, 36, ScrollZone::Passes, false);
        assert_eq!(app.pass_idx, 1);
        // Cancel confirmation: inside does nothing, `y` would cancel, outside keeps the pass.
        app.confirm_cancel = Some(app.passes[1].clone());
        click(&mut app, 80, 24, Target::ModalBody);
        assert!(app.confirm_cancel.is_some());
        click(&mut app, 80, 24, Target::ConfirmNo);
        assert!(app.confirm_cancel.is_none());
        assert_eq!(app.status.text, "Kept the pass.");
        app.confirm_cancel = Some(app.passes[1].clone());
        let buf = render_buf(&app, 80, 24);
        let r = app.hits.borrow().find(Target::ConfirmYes).unwrap();
        assert_eq!(buf[(r.x, r.y)].symbol(), "y", "the y button sits on the y");
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 1, 1);
        assert!(app.confirm_cancel.is_none(), "click outside dismisses");
        assert_eq!(app.view, View::Passes);
    }

    #[test]
    fn defaults_checkboxes_cyclers_and_time_stepper() {
        let (mut app, dir) = test_app();
        signed_in(&mut app);
        app.view = View::Defaults;
        assert!(app.config.auto_approve);
        click(&mut app, 120, 36, Target::DefaultsToggle(DefaultsField::AutoApprove));
        assert!(!app.config.auto_approve, "checkbox toggles");
        assert!(!crate::config::load_from(&dir).0.auto_approve, "and saves");
        click(&mut app, 80, 24, Target::DefaultsToggle(DefaultsField::SkipExisting));
        assert_eq!(app.defaults_field, DefaultsField::SkipExisting);
        // A row click focuses; the arrows then step.
        click(&mut app, 120, 36, Target::DefaultsRow(DefaultsField::Theme));
        assert_eq!((app.defaults_field, app.config.theme), (DefaultsField::Theme, Theme::Default));
        click(&mut app, 120, 36, Target::DefaultsStep(DefaultsField::Theme, 1));
        assert_eq!(app.config.theme, Theme::TokyoNight);
        click(&mut app, 120, 36, Target::DefaultsStep(DefaultsField::Theme, -1));
        click(&mut app, 120, 36, Target::DefaultsStep(DefaultsField::Theme, -1));
        assert_eq!(app.config.theme, Theme::MinimalMono);
        click(&mut app, 80, 24, Target::DefaultsRow(DefaultsField::MinAttendance));
        click(&mut app, 80, 24, Target::DefaultsStep(DefaultsField::MinAttendance, 1));
        assert_eq!(app.config.min_attendance_pct, 76);
        click(&mut app, 80, 24, Target::DefaultsRow(DefaultsField::FromTime));
        let from = app.config.from_time.clone();
        click(&mut app, 80, 24, Target::DefaultsStep(DefaultsField::FromTime, 1));
        assert_ne!(app.config.from_time, from, "▸ steps the time");
        click(&mut app, 80, 24, Target::DefaultsStep(DefaultsField::FromTime, -1));
        assert_eq!(app.config.from_time, from);
        click(&mut app, 80, 24, Target::DefaultsMeridiem(DefaultsField::FromTime));
        assert_ne!(app.config.from_time, from, "AM/PM chip flips");
        // Clicking the selected text row opens its editor; clicking elsewhere drops the edit.
        click(&mut app, 120, 36, Target::DefaultsRow(DefaultsField::Reason));
        click(&mut app, 120, 36, Target::DefaultsRow(DefaultsField::Reason));
        assert!(app.editing.is_some());
        click(&mut app, 120, 36, Target::EditInput);
        assert!(app.editing.is_some(), "clicking the editor keeps it");
        click(&mut app, 120, 36, Target::DefaultsRow(DefaultsField::Mode));
        assert!(app.editing.is_none());
        // The wheel walks the rows.
        wheel(&mut app, 120, 36, ScrollZone::Defaults, true);
        assert_eq!(app.defaults_field, DefaultsField::AutoApprove);
    }

    #[test]
    fn leave_form_mouse() {
        let mut app = leave_view(LeaveScope::PeriodWise);
        for (w, h) in SIZES {
            click(&mut app, w, h, Target::LeaveRow(LeaveField::Scope));
            assert_eq!(app.lv.field, LeaveField::Scope);
        }
        click(&mut app, 120, 36, Target::LeaveStep(LeaveField::Type, 1));
        assert_eq!((app.lv.field, app.lv_leave().label()), (LeaveField::Type, "Medical Leave"));
        click(&mut app, 120, 36, Target::LeaveStep(LeaveField::End, 1));
        assert_eq!(app.lv.end, NaiveDate::from_ymd_opt(2026, 12, 19).unwrap());
        click(&mut app, 120, 36, Target::LeaveStep(LeaveField::End, -1));
        assert_eq!(app.lv.end, NaiveDate::from_ymd_opt(2026, 12, 18).unwrap());
        // Period checkboxes toggle.
        let before = app.lv.selected.clone();
        click(&mut app, 120, 36, Target::LeavePeriod(0));
        assert_eq!(app.lv.field, LeaveField::Periods);
        assert_ne!(app.lv.selected, before);
        click(&mut app, 120, 36, Target::LeavePeriod(0));
        assert_eq!(app.lv.selected, before);
        wheel(&mut app, 120, 36, ScrollZone::LeavePeriods, true);
        assert_eq!(app.lv.cursor, 1);
        // Reason input, Apply, recent rows.
        click(&mut app, 80, 24, Target::LeaveRow(LeaveField::Reason));
        assert_eq!(app.lv.field, LeaveField::Reason);
        click(&mut app, 80, 24, Target::LeaveSubmit);
        assert_eq!(app.lv.field, LeaveField::Submit);
        assert!(app.lv.error.is_some(), "validation runs (no reason yet)");
        click(&mut app, 120, 36, Target::LeaveRecent(2));
        assert_eq!((app.lv.field, app.lv.recent_idx), (LeaveField::Recent, 2));
        wheel(&mut app, 120, 36, ScrollZone::LeaveRecent, false);
        assert_eq!(app.lv.recent_idx, 1);
        // Half day: the Session cycler.
        let mut app = leave_view(LeaveScope::HalfDay);
        click(&mut app, 80, 24, Target::LeaveStep(LeaveField::Session, 1));
        assert_eq!(app.lv.session, crate::leave::Session::Pm);
    }

    #[test]
    fn timetable_mouse_steps_switches_and_picks_days() {
        let mut app = with_timetable(populated());
        click(&mut app, 120, 36, Target::TtStep(1));
        assert_eq!(app.tt_date, thu() + chrono::Duration::days(1));
        click(&mut app, 80, 24, Target::TtStep(-1));
        assert_eq!(app.tt_date, thu());
        click(&mut app, 120, 36, Target::TtMode(TtMode::Week));
        assert_eq!(app.tt_mode, TtMode::Week);
        let mut app = with_week(app);
        click(&mut app, 120, 36, Target::TtStep(1));
        assert_eq!(app.tt_date, thu() + chrono::Duration::days(7), "the week arrows step a week");
        click(&mut app, 120, 36, Target::TtStep(-1));
        let mon = week_monday(thu());
        click(&mut app, 120, 36, Target::WeekDay(mon));
        assert_eq!((app.tt_date, app.tt_mode), (mon, TtMode::Week), "a column selects its day");
        click(&mut app, 80, 24, Target::WeekDay(mon));
        assert_eq!(app.tt_mode, TtMode::Day, "clicking the selected day opens it");
        click(&mut app, 80, 24, Target::TtToggle);
        assert_eq!(app.tt_mode, TtMode::Week);
        click(&mut app, 80, 24, Target::TtMode(TtMode::Week));
        assert_eq!(app.tt_mode, TtMode::Day, "clicking the active pill toggles");
        click(&mut app, 80, 24, Target::TtMode(TtMode::Week));
        click(&mut app, 80, 24, Target::TtOpenDay);
        assert_eq!(app.tt_mode, TtMode::Day);
    }

    #[test]
    fn timetable_wheel_scrolls_day_and_week() {
        let mut app = with_timetable(populated());
        app.now_override = thu().and_hms_opt(7, 0, 0);
        let day = app.tt_cache.get_mut(&thu()).unwrap();
        let extra = day.periods.clone();
        for _ in 0..4 {
            day.periods.extend(extra.clone());
        }
        wheel(&mut app, 80, 24, ScrollZone::Timetable, true);
        assert_eq!(app.tt_scroll, 1);
        wheel(&mut app, 80, 24, ScrollZone::Timetable, false);
        assert_eq!(app.tt_scroll, 0);
        let mut app = with_week(populated());
        let mon = week_monday(thu());
        let classes: Vec<Value> = (0..14u32)
            .map(|i| {
                json!({
                    "_id": format!("x{i}"), "title": format!("Subject {i}"),
                    "start": format!("2026-12-15T{:02}:{:02}:00Z", 7 + i / 2, (i % 2) * 30),
                    "end": format!("2026-12-15T{:02}:{:02}:00Z", 7 + i / 2, (i % 2) * 30 + 25)
                })
            })
            .collect();
        app.wk_cache.insert(mon, WeekTimetable::from_output(&json!({"data": [classes, null, null]}), mon).unwrap());
        app.now_override = thu().and_hms_opt(6, 0, 0);
        wheel(&mut app, 80, 16, ScrollZone::Timetable, true);
        wheel(&mut app, 80, 16, ScrollZone::Timetable, true);
        assert_eq!(app.wk_scroll, 2, "{}", render(&app, 80, 16));
        wheel(&mut app, 80, 16, ScrollZone::Timetable, false);
        assert_eq!(app.wk_scroll, 1);
    }

    #[test]
    fn attendance_mouse_selects_opens_filters_and_backs_out() {
        let mut app = with_attendance(populated());
        click(&mut app, 120, 36, Target::Subject(2));
        assert_eq!((app.att_idx, app.att_log.is_none()), (2, true), "first click selects");
        wheel(&mut app, 120, 36, ScrollZone::Subjects, false);
        assert_eq!(app.att_idx, 1);
        app.att_log_cache.insert("sub-os".into(), sample_log());
        click(&mut app, 80, 24, Target::Subject(1));
        assert_eq!(app.att_log.as_ref().map(|l| l.subject.id.as_str()), Some("sub-os"), "second click opens the log");
        click(&mut app, 120, 36, Target::LogFilter(LogFilter::All));
        assert_eq!(app.att_log.as_ref().unwrap().filter, LogFilter::All);
        assert_eq!(app.visible_log().len(), 3);
        click(&mut app, 120, 36, Target::LogRow(2));
        assert_eq!(app.att_log.as_ref().unwrap().selected, 2);
        wheel(&mut app, 120, 36, ScrollZone::AttendanceLog, false);
        assert_eq!(app.att_log.as_ref().unwrap().selected, 1);
        click(&mut app, 80, 24, Target::LogFilter(LogFilter::Absent));
        assert_eq!(app.att_log.as_ref().unwrap().filter, LogFilter::Absent);
        click(&mut app, 80, 24, Target::LogBack);
        assert!(app.att_log.is_none());
    }

    #[test]
    fn clicking_the_selected_absent_row_opens_the_od_modal() {
        let mut app = with_attendance(populated());
        open_log(&mut app, LogFilter::Absent);
        let periods = DayTimetable::from_output(&crate::leave::tests::uniq_periods_output()).unwrap().periods;
        app.od_periods_cache.insert(NaiveDate::from_ymd_opt(2026, 12, 10).unwrap(), periods);
        click(&mut app, 120, 36, Target::LogRow(1));
        assert!(app.od.is_none(), "first click selects");
        click(&mut app, 120, 36, Target::LogRow(1));
        assert!(app.od.is_some(), "second click opens the quick OD");
        // Inside the modal: leave type, periods, reason, apply; outside closes it.
        let leave = app.od_leave().code;
        click(&mut app, 120, 36, Target::OdLeaveStep(1));
        assert_ne!(app.od_leave().code, leave);
        let selected = app.od.as_ref().unwrap().selected.clone();
        click(&mut app, 120, 36, Target::OdPeriod(0));
        assert_ne!(app.od.as_ref().unwrap().selected, selected);
        assert_eq!(app.od.as_ref().unwrap().focus, OdFocus::Periods);
        click(&mut app, 120, 36, Target::OdReason);
        assert_eq!(app.od.as_ref().unwrap().focus, OdFocus::Reason);
        click(&mut app, 80, 24, Target::OdApply);
        assert!(app.od.as_ref().unwrap().error.is_some(), "apply validates (no reason)");
        click(&mut app, 80, 24, Target::ModalBody);
        assert!(app.od.is_some());
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 0, 0);
        assert!(app.od.is_none(), "click outside closes");
        assert_eq!(app.view, View::Attendance);
    }

    #[test]
    fn help_and_login_mouse() {
        let mut app = populated();
        app.show_help = true;
        click(&mut app, 80, 24, Target::ModalBody);
        assert!(app.show_help, "inside keeps it open");
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 0, 0);
        assert!(!app.show_help, "outside closes");

        let (mut app, _) = test_app();
        assert_eq!(app.screen, Screen::Login);
        click(&mut app, 80, 24, Target::LoginField(LoginField::BaseUrl));
        assert_eq!(app.login_field, LoginField::BaseUrl);
        click(&mut app, 80, 24, Target::LoginField(LoginField::Password));
        assert_eq!(app.login_field, LoginField::Password);
        assert!(app.remember_creds);
        click(&mut app, 80, 24, Target::LoginField(LoginField::Remember));
        assert!(!app.remember_creds, "the checkbox toggles");
        click(&mut app, 80, 24, Target::LoginField(LoginField::Submit));
        assert!(app.login_error.is_some(), "sign in validates (empty fields), no network");
        app.login_error = None;
        click(&mut app, 120, 36, Target::LoginCookieToggle);
        assert!(app.cookie_mode);
        assert_eq!(app.login_field, LoginField::Cookie);
        click(&mut app, 120, 36, Target::LoginField(LoginField::BaseUrl));
        assert_eq!(app.login_field, LoginField::BaseUrl);
        click(&mut app, 120, 36, Target::LoginCookieToggle);
        assert!(!app.cookie_mode);
    }

    #[test]
    fn hit_regions_stay_inside_the_frame_for_every_view() {
        let mut app = with_attendance(with_timetable(populated()));
        for (w, h) in [(80, 24), (120, 36), (60, 16)] {
            for v in View::ALL {
                app.view = v;
                render_buf(&app, w, h);
                let frame = Rect::new(0, 0, w, h);
                for (r, t) in app.hits.borrow().regions() {
                    assert!(frame.contains(Position::new(r.x, r.y)) && r.right() <= w && r.bottom() <= h, "{t:?} {r:?} at {w}x{h}");
                }
            }
        }
        render_buf(&app, 40, 10);
        assert!(app.hits.borrow().regions().is_empty(), "too small: nothing clickable");
    }
}
