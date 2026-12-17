//! Calm, minimal rendering: one top bar, one view, one footer line.

use crate::academics::{
    AttendanceSummary, DayTimetable, Highlight, LogFilter, Margin, Period, fmt_clock, fmt_minutes, fmt_range,
};
use crate::api::parse_flexible_time;
use crate::app::{
    App, DefaultsField, EditTarget, Fetch, LogKind, LoginField, PlanAction, RunField, Screen, Tone, View,
    count_plan, pass_date_label,
};
use crate::config::MAX_RANGE_DAYS;
use crate::cron;
use chrono::{Datelike, NaiveDate, Timelike, Weekday};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Position, Rect, Size};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Clear, LineGauge, Padding, Paragraph, Row, Table, TableState, Wrap,
};
use ratatui_toaster::{ToastBuilder, ToastConstraint, ToastEngineBuilder, ToastPosition, ToastType};
use tui_checkbox::Checkbox;
use tui_input::Input;
use tui_piechart::{PieChart, PieSlice};
use tui_popup::{KnownSizeWrapper, Popup};
use tui_scrollview::{ScrollView, ScrollViewState, ScrollbarVisibility};
use tui_slider::Slider;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::DarkGray;
const SOFT: Color = Color::Gray;
const OK: Color = Color::Green;
const WARN: Color = Color::Yellow;
const ERR: Color = Color::Red;

pub const MIN_WIDTH: u16 = 60;
pub const MIN_HEIGHT: u16 = 16;

fn muted() -> Style {
    Style::default().fg(MUTED)
}
fn soft() -> Style {
    Style::default().fg(SOFT)
}
fn accent() -> Style {
    Style::default().fg(ACCENT)
}
fn strong() -> Style {
    Style::default().add_modifier(Modifier::BOLD)
}

fn tone_color(t: Tone) -> Color {
    match t {
        Tone::Info => SOFT,
        Tone::Success => OK,
        Tone::Warn => WARN,
        Tone::Error => ERR,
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
    Span::styled(format!(" {text} "), Style::default().fg(Color::Black).bg(bg).add_modifier(Modifier::BOLD))
}

fn section(title: &str) -> Span<'static> {
    Span::styled(title.to_uppercase(), Style::default().fg(SOFT).add_modifier(Modifier::BOLD))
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
    let style = if focused { Style::default().bg(Color::Indexed(236)) } else { Style::default() };
    frame.render_widget(Paragraph::new(text).style(style).scroll((0, scroll as u16)), area);
    if focused {
        frame.set_cursor_position(Position::new(area.x + (cursor - scroll) as u16, area.y));
    }
}

/// `[✓] On` / `[ ] Off` styled checkbox.
fn checkbox(label: Line<'static>, checked: bool, focused: bool) -> Checkbox<'static> {
    let mark = match (checked, focused) {
        (true, _) => Style::default().fg(OK).add_modifier(Modifier::BOLD),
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
        .filled_color(ACCENT)
        .empty_color(Color::Indexed(238))
        .handle_color(ACCENT)
}

/// A centred `tui-popup` modal: rounded border, `title`, the body padded one cell left/right
/// and at least `min_width` wide.
fn draw_modal(frame: &mut Frame, area: Rect, title: Line<'static>, border: Style, lines: Vec<Line<'static>>, min_width: usize) {
    let width = lines.iter().map(Line::width).max().unwrap_or(0).max(title.width()).max(min_width) + 2;
    let width = width.min(area.width.saturating_sub(2) as usize);
    let height = lines.len().min(area.height.saturating_sub(2) as usize);
    let body = Paragraph::new(lines).block(Block::new().padding(Padding::horizontal(1)));
    let popup = Popup::new(KnownSizeWrapper { inner: body, width, height })
        .title(title)
        .border_set(border::ROUNDED)
        .border_style(border);
    frame.render_widget(popup, area);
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

/// Long logs: newest line pinned to the bottom, scrollbar when there is more above.
fn draw_log_tail(frame: &mut Frame, area: Rect, entries: Vec<(Span<'static>, String, Style)>) {
    let (mut view, width) = scroll_view(area, entries.len());
    let lines: Vec<Line> = entries
        .into_iter()
        .map(|(icon, text, style)| {
            let room = (width as usize).saturating_sub(icon.width());
            Line::from(vec![icon, Span::styled(truncate(&text, room), style)])
        })
        .collect();
    let content = view.area();
    view.render_widget(Paragraph::new(lines), content);
    let mut state = ScrollViewState::default();
    state.scroll_to_bottom();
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
}

// ───────────────────────────── entry ─────────────────────────────

pub fn draw(frame: &mut Frame, app: &App) {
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
        View::Timetable => draw_timetable(frame, app, inner),
        View::Attendance => draw_attendance(frame, app, inner),
        View::Defaults => draw_defaults(frame, app, inner),
    }
    if let Some(rec) = &app.confirm_cancel {
        draw_cancel_confirm(frame, rec, body);
    }
    draw_toast(frame, app, inner);
    draw_footer(frame, app, footer);
}

// ───────────────────────────── chrome ─────────────────────────────

fn draw_top_bar(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::new().borders(Borders::BOTTOM).border_style(muted());
    let line_area = block.inner(area);
    frame.render_widget(block, area);
    let line_area = Rect {
        x: line_area.x + 1,
        width: line_area.width.saturating_sub(2),
        ..line_area
    };

    let (cron_txt, cron_bg) = if app.cron_status.enabled { ("CRON ON", OK) } else { ("CRON OFF", MUTED) };
    let cron_pill = pill(cron_txt, cron_bg);
    let cron_w = cron_pill.width() as u16;

    // Full tab labels when they fit next to the cron pill, short ones otherwise.
    let full = tab_line(app, false);
    let left_line = if full.width() as u16 + cron_w + 2 <= line_area.width { full } else { tab_line(app, true) };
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

    frame.render_widget(Paragraph::new(left_line), line_area);
    frame.render_widget(Paragraph::new(Line::from(right)).alignment(Alignment::Right), line_area);
}

/// `camu   1 Run  2 Passes  3 Timetable  4 Attendance  5 Defaults`.
fn tab_line(app: &App, short: bool) -> Line<'static> {
    let mut spans = vec![Span::styled("camu", accent().add_modifier(Modifier::BOLD)), Span::raw("   ")];
    for (i, v) in View::ALL.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw(if short { " " } else { "  " }));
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

fn footer_hints(app: &App) -> Vec<(&'static str, &'static str)> {
    if app.confirm_cancel.is_some() {
        return vec![("y", "cancel pass"), ("any key", "keep")];
    }
    if app.editing.is_some() {
        return vec![("↵", "save"), ("esc", "cancel"), ("ctrl+u", "clear")];
    }
    match app.view {
        View::Run => vec![("↵", "run"), ("←→", "date"), ("↑↓", "field"), ("?", "help"), ("q", "quit")],
        View::Passes => vec![("a", "approve"), ("c", "cancel"), ("r", "refresh"), ("?", "help"), ("q", "quit")],
        View::Timetable => {
            vec![("←→", "day"), ("[ ]", "week"), ("t", "today"), ("r", "refresh"), ("?", "help"), ("q", "quit")]
        }
        View::Attendance if app.att_log.is_some() => {
            vec![("esc", "back"), ("f", "filter"), ("↑↓", "scroll"), ("?", "help"), ("q", "quit")]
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
            Span::styled("✓", Style::default().fg(OK))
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
        spans.push(Span::styled("  invalid", Style::default().fg(ERR)));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn run_button(app: &App) -> Line<'static> {
    let focused = app.run_field == RunField::Run;
    if app.busy && app.show_run_log {
        return Line::from(vec![
            Span::raw("  "),
            Span::styled(
                format!(" {} Running {}/{} ", spinner(app), app.progress_done, app.progress_total),
                Style::default().fg(WARN).add_modifier(Modifier::BOLD),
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
        Style::default().fg(Color::Black).bg(OK).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(OK).add_modifier(Modifier::BOLD)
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
        Line::from(vec![Span::styled("5", soft().add_modifier(Modifier::BOLD)), Span::styled(" edit", muted())]),
    );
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
}

fn badge(action: PlanAction) -> Span<'static> {
    match action {
        PlanAction::Create => Span::styled("READY", Style::default().fg(OK).add_modifier(Modifier::BOLD)),
        PlanAction::Approve => Span::styled("APPROVE", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)),
        PlanAction::Done => Span::styled("DONE", muted()),
        PlanAction::Duplicate => Span::styled("AGAIN", Style::default().fg(WARN)),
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
            frame.render_widget(Paragraph::new(Span::styled(e, Style::default().fg(ERR))), r[1]);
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
    push(c.create, "ready", OK);
    push(c.approve, "approve", ACCENT);
    push(c.done, "done", MUTED);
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
    let capacity = list_area.height as usize;
    let overflow = plan.len() > capacity;
    let shown = if overflow { capacity.saturating_sub(1) } else { plan.len() };

    let rows_vec: Vec<Row> = plan
        .iter()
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
        frame.render_widget(
            Paragraph::new(Span::styled(format!("+ {} more", plan.len() - shown), muted())),
            more,
        );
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
            .filled_style(Style::default().fg(if app.busy { ACCENT } else { OK }))
            .unfilled_style(muted()),
        r[2],
    );
    let entries = app
        .run_log
        .iter()
        .map(|e| {
            let (icon, color) = match e.kind {
                LogKind::Info => ("·", SOFT),
                LogKind::Success => ("✓", OK),
                LogKind::Skipped => ("↷", MUTED),
                LogKind::Error => ("✗", ERR),
            };
            let style = if e.kind == LogKind::Error { Style::default().fg(ERR) } else { Style::default() };
            (Span::styled(format!("{icon} "), Style::default().fg(color)), e.text.clone(), style)
        })
        .collect();
    draw_log_tail(frame, r[4], entries);
}

// ───────────────────────────── passes view ─────────────────────────────

fn status_badge(rec: &crate::api::GatepassRecord) -> Span<'static> {
    if rec.needs_parent_approval() {
        return Span::styled("● Pending", Style::default().fg(WARN).add_modifier(Modifier::BOLD));
    }
    let (txt, style) = match rec.status.as_str() {
        "APPRVD" => ("● Approved", Style::default().fg(OK)),
        "CMPT" => ("● Completed", soft()),
        "SUB" => ("● Submitted", Style::default().fg(WARN)),
        "CNCL" => ("○ Cancelled", muted()),
        "EXP" => ("○ Expired", muted()),
        "REJ" => ("● Rejected", Style::default().fg(ERR)),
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
        right.push(Span::styled(format!("{pending} pending"), Style::default().fg(WARN).add_modifier(Modifier::BOLD)));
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
        .row_highlight_style(Style::default().bg(Color::Indexed(236)).add_modifier(Modifier::BOLD))
        .highlight_symbol(Span::styled("▸ ", accent()));
    let mut state = TableState::default();
    state.select(Some(app.pass_idx.min(app.passes.len() - 1)));
    frame.render_stateful_widget(table, table_area, &mut state);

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

/// `Cancel the pass for Sat 19 Dec?` — the confirmation modal over the Passes view.
fn draw_cancel_confirm(frame: &mut Frame, rec: &crate::api::GatepassRecord, area: Rect) {
    let detail = format!("{}  ·  {}", time_span(rec), truncate(&rec.rson, 28));
    let lines = vec![
        Line::from(Span::styled(format!("Cancel the pass for {}?", pass_date_label(rec)), strong())),
        Line::from(Span::styled(detail, muted())),
        Line::default(),
        Line::from(vec![
            Span::styled("y", Style::default().fg(ERR).add_modifier(Modifier::BOLD)),
            Span::styled(" cancel pass     ", muted()),
            Span::styled("any key", soft().add_modifier(Modifier::BOLD)),
            Span::styled(" keep it", muted()),
        ]),
    ];
    draw_modal(frame, area, Line::from(Span::styled(" cancel pass ", soft())), Style::default().fg(WARN), lines, 0);
}

// ───────────────────────────── defaults view ─────────────────────────────

/// The selected From/To time: `◂  1:00 AM ▸`, followed by a time-of-day track.
fn draw_time_stepper(frame: &mut Frame, area: Rect, t: chrono::NaiveTime) {
    let chip = Style::default().bg(Color::Indexed(236)).add_modifier(Modifier::BOLD);
    let spans = vec![
        Span::styled("◂ ", accent()),
        Span::styled(format!(" {:>5} ", t.format("%-I:%M")), chip),
        Span::styled(format!("{} ", t.format("%p")), chip.fg(ACCENT)),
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
                Span::styled("‹ ", accent()),
                Span::styled(text, strong()),
                Span::styled(" ›", accent()),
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
                return vec![Span::styled(format!("{raw}  invalid"), Style::default().fg(ERR))];
            };
            let mut v = vec![Span::raw(t.format("%-I:%M %p").to_string())];
            if f == DefaultsField::ToTime
                && let Ok(from) = parse_flexible_time(&cfg.from_time)
            {
                let mins = (t - from).num_minutes();
                if mins > 0 {
                    v.push(Span::styled(format!("  ·  {} window", fmt_minutes(mins)), muted()));
                } else if cfg.apply_mode == crate::config::ApplyMode::PerDay {
                    v.push(Span::styled("  ·  before From time", Style::default().fg(WARN)));
                }
            }
            v
        }
        DefaultsField::Reason => vec![Span::raw(format!("“{}”", truncate(&cfg.reason, 28)))],
        DefaultsField::DayFilter => cycler(cfg.day_filter.label().to_string()),
        DefaultsField::Mode => cycler(cfg.apply_mode.label().to_string()),
        DefaultsField::AutoApprove | DefaultsField::SkipExisting | DefaultsField::Cron => Vec::new(),
        DefaultsField::DryRun => vec![Span::styled("preview the next weekly run", muted())],
        DefaultsField::CronLog => {
            let shown = app.show_cron_output && !app.cron_output_is_dry_run;
            vec![Span::styled(if shown { "hide" } else { "show" }, soft())]
        }
    }
}

fn draw_defaults_row(frame: &mut Frame, app: &App, f: DefaultsField, area: Rect) {
    let cfg = &app.config;
    let selected = app.defaults_field == f;
    let label_style = if selected { accent().add_modifier(Modifier::BOLD) } else { soft() };
    let label = vec![
        Span::styled(if selected { "▸ " } else { "  " }, accent()),
        Span::styled(format!("{:<17}", f.label()), label_style),
    ];
    let value = spans_then(frame, area, label, 0);
    if let Some(e) = app.editing.as_ref().filter(|e| e.target == EditTarget::Setting(f)) {
        draw_input(frame, &e.input, Rect { width: value.width.min(30), ..value }, false, true);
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
                Ok(t) => draw_time_stepper(frame, value, t),
                Err(_) => frame.render_widget(Paragraph::new(Line::from(defaults_value(app, f, selected))), value),
            }
            return;
        }
        _ => {
            let rest = spans_then(frame, value, defaults_value(app, f, selected), 2);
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
                ERR
            } else if l.contains("SKIP") {
                MUTED
            } else if l.contains(" OK ") || l.contains("APPR") || l.contains("WOULD") {
                OK
            } else {
                SOFT
            };
            (Span::raw(""), l.trim().to_string(), Style::default().fg(color))
        })
        .collect();
    draw_log_tail(frame, inner, entries);
}

fn draw_defaults(frame: &mut Frame, app: &App, area: Rect) {
    let wide = area.width >= 110;
    let settings_h = 2 + DefaultsField::SETTINGS.len() as u16;
    let cron_h = 7;
    let (left, right) = if wide {
        let [l, _, r] =
            Layout::horizontal([Constraint::Length(58), Constraint::Length(3), Constraint::Min(30)]).areas(area);
        (l, r)
    } else {
        let [l, _, r] =
            Layout::vertical([Constraint::Length(settings_h), Constraint::Length(1), Constraint::Min(0)]).areas(area);
        (l, r)
    };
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
        let r = rows(body_below(left, 2), &[1; DefaultsField::SETTINGS.len()]);
        for (&f, &area) in DefaultsField::SETTINGS.iter().zip(&r) {
            draw_defaults_row(frame, app, f, area);
        }
    }

    // Weekly auto-run
    let r = rows(right, &[1, 1, 1, 1, 1, 1, 1]);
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
            Line::from(Span::styled(format!("Couldn't load {noun}"), Style::default().fg(ERR).add_modifier(Modifier::BOLD))),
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
        spans.push(Span::styled("CANCELLED", Style::default().fg(ERR)));
        return Line::from(spans);
    }
    match hl {
        Some(Highlight::Now(_)) => spans.push(pill("NOW", ACCENT)),
        Some(Highlight::Next(_)) => spans.push(Span::styled("NEXT", accent().add_modifier(Modifier::BOLD))),
        None => {}
    }
    if p.attendance_saved {
        if !spans.is_empty() {
            spans.push(Span::raw(" "));
        }
        spans.push(pill("✓ Attended", OK));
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
    let mut spans = vec![pill("HOLIDAY", WARN), Span::raw("  ")];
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
                Line::from(vec![pill("HOLIDAY", WARN), Span::raw("  "), Span::styled(title, strong())]),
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

fn draw_timetable(frame: &mut Frame, app: &App, area: Rect) {
    let date = app.tt_date;
    let today = app.now().date();
    let wide = area.width >= 100;
    let mut bar = vec![
        Span::styled("◂  ", accent()),
        Span::styled(date.format("%a, %-d %b %Y").to_string(), strong()),
        Span::styled("  ▸", accent()),
        Span::raw("   "),
        day_tag(date, today),
    ];
    if matches!(date.weekday(), Weekday::Sat | Weekday::Sun) && (date - today).num_days().abs() > 1 {
        bar.push(Span::styled("  ·  weekend", muted()));
    }
    let state = app.timetable_state();
    let refreshing = app.tt_inflight.contains(&date) && matches!(state, Fetch::Ready(_));
    let right = match &state {
        _ if refreshing => Line::from(vec![
            Span::styled(format!("{} ", spinner(app)), accent()),
            Span::styled("refreshing", muted()),
        ]),
        Fetch::Ready(day) => timetable_summary(day, wide),
        _ => Line::default(),
    };
    let top = Rect { height: 1, ..area };
    frame.render_widget(Paragraph::new(Line::from(bar)), top);
    frame.render_widget(Paragraph::new(right).alignment(Alignment::Right), top);

    let body = body_below(area, 2);
    match &state {
        Fetch::Ready(day) => draw_day(frame, app, day, body),
        other => draw_fetch_state(frame, app, body, other, "the timetable"),
    }
}

// ───────────────────────────── attendance view ─────────────────────────────

/// Green ≥ target + 5, yellow within 5 points above target, red below.
pub fn attendance_color(pct: f64, min: f64) -> Color {
    if pct >= min + 5.0 {
        OK
    } else if pct >= min {
        WARN
    } else {
        ERR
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
        Margin::CanSkip(0) => Span::styled("on edge", Style::default().fg(WARN)),
        Margin::CanSkip(k) => Span::styled(format!("can skip +{k}"), Style::default().fg(OK)),
        Margin::Attend(k) => Span::styled(format!("attend +{k}"), Style::default().fg(ERR).add_modifier(Modifier::BOLD)),
        Margin::Unreachable => Span::styled("can't recover", Style::default().fg(ERR)),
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
        PieSlice::new("missed", f64::from(total.saturating_sub(present)), Color::Indexed(238)),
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
    let color = if total == 0 && pct == 0.0 { MUTED } else { attendance_color(pct, min) };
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
            Style::default().fg(ERR),
        ))
    } else {
        Line::from(Span::styled("✓ all on track", Style::default().fg(OK)))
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
            let color = if sub.all == 0 { MUTED } else { attendance_color(pct, min) };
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
        .row_highlight_style(Style::default().bg(Color::Indexed(236)).add_modifier(Modifier::BOLD))
        .highlight_symbol(Span::styled("▸ ", accent()));
    let mut state = TableState::default();
    state.select(Some(app.att_idx.min(a.subjects.len() - 1)));
    frame.render_stateful_widget(table, table_area, &mut state);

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
            LogFilter::Absent => Span::styled("No absences — every class attended.", Style::default().fg(OK)),
            LogFilter::Present => Span::styled("No classes marked present yet.", soft()),
            LogFilter::All => Span::styled("No attendance recorded for this subject yet.", soft()),
        };
        empty_state(frame, body, vec![Line::from(msg)]);
        return;
    }
    let rows_area = body_below(body, 1);
    let cap = visible.len().min(rows_area.height as usize).max(1);
    app.att_log_capacity.set(cap);
    let scroll = log.scroll.min(visible.len().saturating_sub(cap));
    let show_leave = body.width >= 60;
    let header = {
        let mut h = vec!["DATE", "TIME", "STATUS"];
        if show_leave {
            h.push("LEAVE");
        }
        Row::new(h.into_iter().map(|x| Cell::from(Span::styled(x, muted()))))
    };
    let rows_vec: Vec<Row> = visible
        .iter()
        .map(|e| {
            let date = e.date().map(|d| d.format("%a %d %b %Y").to_string()).unwrap_or_else(|| e.for_date.clone());
            let status = if e.present {
                Span::styled("● Present", Style::default().fg(OK))
            } else {
                Span::styled("○ Absent", Style::default().fg(ERR).add_modifier(Modifier::BOLD))
            };
            let mut cells = vec![
                Cell::from(Span::raw(date)),
                Cell::from(Span::styled(e.time_label(), soft())),
                Cell::from(status),
            ];
            if show_leave {
                cells.push(Cell::from(Span::styled(e.leave_label(), muted())));
            }
            Row::new(cells)
        })
        .collect();
    let mut widths = vec![Constraint::Length(15), Constraint::Length(19), Constraint::Length(10)];
    if show_leave {
        widths.push(Constraint::Min(6));
    }
    frame.render_widget(Table::new(Vec::<Row>::new(), widths.clone()).header(header).column_spacing(3), body);
    let (mut view, _) = scroll_view(rows_area, visible.len());
    let content = view.area();
    view.render_widget(Table::new(rows_vec, widths).column_spacing(3), content);
    let mut state = ScrollViewState::with_offset(Position::new(0, scroll as u16));
    frame.render_stateful_widget(view, rows_area, &mut state);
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

// ───────────────────────────── login ─────────────────────────────

/// `▸ Email     you@example.com` — the label, then a `tui-input` field (masked for secrets).
fn draw_login_field(frame: &mut Frame, app: &App, area: Rect, field: LoginField, label: &str, input: &Input) {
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
        Style::default().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD)
    } else {
        accent().add_modifier(Modifier::BOLD)
    };
    let submit_row = if app.cookie_mode { r[7] } else { r[8] };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(if submit_focused { "▸ " } else { "  " }, accent()),
            Span::styled(label, style),
            Span::styled("  ↵", muted()),
        ])),
        submit_row,
    );

    let hint = if let Some(err) = &app.login_error {
        Line::from(Span::styled(truncate(err, inner.width as usize * 2), Style::default().fg(ERR)))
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
        View::Timetable => (
            "Timetable",
            &[
                ("← →", "previous / next day"),
                ("[ ]  shift ← →", "back / ahead a week"),
                ("t", "jump to today"),
                ("↑ ↓", "scroll the day"),
                ("r", "refresh this day"),
            ],
        ),
        View::Attendance => (
            "Attendance",
            &[
                ("↑ ↓", "select subject"),
                ("↵", "open its attendance log"),
                ("f", "log: absent · present · all"),
                ("esc / ⌫", "back to subjects"),
                ("r", "refresh"),
            ],
        ),
        View::Defaults => (
            "Defaults",
            &[
                ("← → ↵", "change (auto-saves)"),
                ("time  ← → / [ ]", "±30 / ±15 minutes"),
                ("time  h H · space", "±1 hour · AM/PM"),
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
            ("1–5 / tab", "switch view"),
            ("ctrl+s", "run now"),
            ("ctrl+r", "refresh passes"),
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
    draw_modal(frame, area, Line::from(Span::styled(" keys ", soft())), muted(), lines, 56);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::academics::tests::{sample_attendance_output, sample_timetable_output};
    use crate::academics::{AttendanceLogEntry, Holiday};
    use crate::app::tests::{record, signed_in, test_app, thu};
    use crate::app::{AttendanceLogView, LogEntry, View};
    use serde_json::json;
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
        app.att_log = Some(AttendanceLogView { subject, filter, scroll: 0, loading: false, error: None });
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
            assert!(s.contains("1 Run") && s.contains("5 Def"), "numbered tabs\n{s}");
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
        for label in ["1 Run", "2 Passes 1", "3 Timetable", "4 Attendance", "5 Defaults", "Jane Doe", "CRON OFF"] {
            assert!(top.contains(label), "missing {label}: {top}");
        }
        let narrow = render(&app, 80, 24);
        let top = narrow.lines().next().unwrap();
        assert!(top.contains("CRON OFF") && top.contains("3 ") && top.contains("5 "), "{top}");
        let tight = render(&app, 64, 20);
        let top = tight.lines().next().unwrap();
        for label in ["1 Run", "2 Pass", "3 Time", "4 Att", "5 Def", "CRON OFF"] {
            assert!(top.contains(label), "short labels at 64 cols: {top}");
        }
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
        assert_eq!(attendance_color(80.0, 75.0), OK);
        assert_eq!(attendance_color(79.9, 75.0), WARN);
        assert_eq!(attendance_color(75.0, 75.0), WARN);
        assert_eq!(attendance_color(74.9, 75.0), ERR);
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
    }

    #[test]
    fn truncate_helpers() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 6), "hello…");
        assert_eq!(truncate("abc", 0), "");
    }
}
