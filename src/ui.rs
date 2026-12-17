use crate::app::{App, FormField, LogKind, LoginField, MainTab, Screen};
use crate::cron;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Gauge, List, ListItem, Paragraph, Row, Table, TableState, Tabs, Wrap};

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn draw(frame: &mut Frame, app: &App) {
    match app.screen {
        Screen::Login => draw_login(frame, app),
        Screen::Main => draw_main(frame, app),
    }
}

fn draw_login(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let popup = centered_rect(66, 20, area);
    frame.render_widget(Clear, popup);

    let outer = Block::default()
        .title(" Camu TUI — Parent Sign In ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));
    let inner = outer.inner(popup);
    frame.render_widget(outer, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(2), // Intro
            Constraint::Length(3), // Base URL
            Constraint::Length(3), // Email
            Constraint::Length(3), // Password
            Constraint::Length(1), // Remember checkbox
            Constraint::Length(2), // Button
            Constraint::Min(2),    // Error / status
        ])
        .split(inner);

    let intro = Paragraph::new("Enter your MyCamu parent email & password (or press Enter if pre-filled).")
        .style(Style::default().fg(Color::Gray))
        .wrap(Wrap { trim: true });
    frame.render_widget(intro, chunks[0]);

    render_input_box(
        frame,
        chunks[1],
        "Portal URL",
        &app.base_url,
        app.login_field == LoginField::BaseUrl,
        false,
    );
    render_input_box(
        frame,
        chunks[2],
        "Parent Email / Username",
        &app.email,
        app.login_field == LoginField::Email,
        false,
    );
    render_input_box(
        frame,
        chunks[3],
        "Parent Password",
        &app.password,
        app.login_field == LoginField::Password,
        true,
    );

    let remember_text = if app.remember_creds {
        "[x] Remember credentials (0600 ~/.config/camu-gatepass-tui/cron.env)"
    } else {
        "[ ] Do not save credentials to disk"
    };
    let remember_style = if app.login_field == LoginField::RememberCreds {
        Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Gray)
    };
    frame.render_widget(Paragraph::new(remember_text).style(remember_style), chunks[4]);

    let btn_text = if app.busy {
        format!(" {} Signing in... ", SPINNER[app.spinner_tick % SPINNER.len()])
    } else {
        " [ Sign In (Enter) ] ".to_string()
    };
    let btn_style = if app.login_field == LoginField::Submit {
        Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
    };
    let btn = Paragraph::new(btn_text).alignment(Alignment::Center).style(btn_style);
    frame.render_widget(btn, chunks[5]);

    let status_line = if let Some(err) = &app.login_error {
        Line::from(Span::styled(err.clone(), Style::default().fg(Color::Red)))
    } else {
        Line::from(Span::styled(
            "Tab/↑↓: move • Ctrl+U: clear field • Space: toggle • Enter: sign in • Esc/Ctrl+C: quit",
            Style::default().fg(Color::DarkGray),
        ))
    };
    frame.render_widget(Paragraph::new(status_line).wrap(Wrap { trim: true }), chunks[6]);
}

fn draw_main(frame: &mut Frame, app: &App) {
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Header + tabs
            Constraint::Min(12),   // Body
            Constraint::Length(2), // Footer status + keybinds
        ])
        .split(frame.area());

    draw_header(frame, root[0], app);

    match app.tab {
        MainTab::ApplyRange => draw_apply_tab(frame, root[1], app),
        MainTab::ExistingPasses => draw_passes_tab(frame, root[1], app),
        MainTab::WeeklyCron => draw_cron_tab(frame, root[1], app),
    }

    draw_footer(frame, root[2], app);
}

fn draw_header(frame: &mut Frame, area: Rect, app: &App) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(64), Constraint::Min(20)])
        .split(area);

    let selected = match app.tab {
        MainTab::ApplyRange => 0,
        MainTab::ExistingPasses => 1,
        MainTab::WeeklyCron => 2,
    };
    let cron_pill = if app.cron_status.enabled { "ON" } else { "OFF" };
    let tabs = Tabs::new(vec![
        Line::from(" [F1] Apply Range "),
        Line::from(format!(" [F2] Passes ({}) ", app.existing_passes.len())),
        Line::from(format!(" [F3] Cron: {cron_pill} ")),
    ])
    .block(Block::default().borders(Borders::ALL).title(" MyCamu Gate Pass "))
    .select(selected)
    .style(Style::default().fg(Color::Gray))
    .highlight_style(Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD));
    frame.render_widget(tabs, cols[0]);

    let session_text = if let Some(ctx) = &app.ctx {
        format!(
            " {}  •  role: {}  •  tz: UTC+{}:{:02}",
            ctx.student_name,
            ctx.user_type,
            ctx.tz_offset / 60,
            (ctx.tz_offset % 60).abs()
        )
    } else {
        " Not signed in".to_string()
    };
    let session_block = Paragraph::new(session_text)
        .alignment(Alignment::Right)
        .style(Style::default().fg(Color::Green))
        .block(Block::default().borders(Borders::ALL).title(" Account "));
    frame.render_widget(session_block, cols[1]);
}

fn draw_apply_tab(frame: &mut Frame, area: Rect, app: &App) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(48), Constraint::Percentage(52)])
        .split(area);

    draw_apply_form(frame, cols[0], app);

    let right = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(cols[1]);

    draw_plan_preview(frame, right[0], app);
    draw_progress_and_logs(frame, right[1], app);
}

fn draw_apply_form(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::default()
        .title(" Gate Pass Range Form ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let pass_type_name = app
        .selected_pass_type()
        .map(|t| format!("{} ({})", t.display_name(), t.pass_cd))
        .unwrap_or_else(|| "(none)".to_string());

    let is_parent = app.ctx.as_ref().is_some_and(|c| c.user_type == "parent");
    let auto_approve_val = if !is_parent {
        "[ ] Parent login required".to_string()
    } else if app.auto_approve {
        "[x] Auto-approve immediately (parent)".to_string()
    } else {
        "[ ] Apply only (leave pending)".to_string()
    };

    let skip_val = if app.skip_existing {
        "[x] Skip dates with an active pass".to_string()
    } else {
        "[ ] Submit even if pass exists".to_string()
    };

    let rows: Vec<(FormField, &str, String, &str)> = vec![
        (FormField::PassType, "Gate Pass Type", pass_type_name, "←/→"),
        (FormField::StartDate, "Start Date", app.start_date.clone(), "type or ←/→"),
        (FormField::EndDate, "End Date", app.end_date.clone(), "type or ←/→"),
        (FormField::DayFilter, "Day Filter", app.day_filter.label().to_string(), "←/→"),
        (FormField::ApplyMode, "Apply Mode", app.apply_mode.label().to_string(), "←/→"),
        (FormField::FromTime, "From Time", app.from_time.clone(), "e.g. 1:00 AM"),
        (FormField::ToTime, "To Time", app.to_time.clone(), "e.g. 11:00 PM"),
        (FormField::Reason, "Reason", app.reason.clone(), "type text"),
        (FormField::SkipExisting, "Duplicates", skip_val, "Space/Enter"),
        (FormField::AutoApprove, "Approval", auto_approve_val, "Space/Enter"),
    ];

    let mut lines: Vec<Line> = Vec::with_capacity(rows.len() * 2 + 4);
    for (field, label, value, hint) in rows {
        let active = app.form_field == field;
        let marker = if active { "▸ " } else { "  " };
        let label_style = if active {
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        let val_display = if active && field.is_text_input() {
            format!("{value}▌")
        } else {
            value
        };
        let val_style = if active {
            Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White)
        };

        lines.push(Line::from(vec![
            Span::styled(format!("{marker}{label:<15} "), label_style),
            Span::styled(format!(" {val_display} "), val_style),
            Span::styled(format!("  ({hint})"), Style::default().fg(Color::DarkGray)),
        ]));
        lines.push(Line::from(""));
    }

    let submit_active = app.form_field == FormField::Submit;
    let plan_count = app
        .planned_passes()
        .map(|p| {
            p.iter()
                .filter(|item| {
                    (app.auto_approve && is_parent && item.pending_approval_id.is_some())
                        || !(app.skip_existing && item.already_exists)
                })
                .count()
        })
        .unwrap_or(0);
    let submit_label = if app.busy {
        format!(
            " {} Running ({}/{})... ",
            SPINNER[app.spinner_tick % SPINNER.len()],
            app.progress_done,
            app.progress_total
        )
    } else if app.auto_approve && is_parent {
        format!(" ▶ Submit & Auto-Approve {plan_count} Pass(es)  [Enter / Ctrl+S] ")
    } else {
        format!(" ▶ Submit {plan_count} Pass(es)  [Enter / Ctrl+S] ")
    };

    let submit_style = if app.busy {
        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
    } else if submit_active {
        Style::default().fg(Color::Black).bg(Color::Green).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)
    };
    lines.push(Line::from(Span::styled(submit_label, submit_style)));

    let p = Paragraph::new(lines).wrap(Wrap { trim: false });
    frame.render_widget(p, inner);
}

fn draw_plan_preview(frame: &mut Frame, area: Rect, app: &App) {
    let is_parent = app.ctx.as_ref().is_some_and(|c| c.user_type == "parent");
    match app.planned_passes() {
        Ok(plan) => {
            let to_act = plan
                .iter()
                .filter(|p| {
                    (app.auto_approve && is_parent && p.pending_approval_id.is_some())
                        || !(app.skip_existing && p.already_exists)
                })
                .count();
            let title = format!(" Planned Passes ({} total, {} action(s)) ", plan.len(), to_act);

            let items: Vec<ListItem> = if plan.is_empty() {
                vec![ListItem::new(Line::from(Span::styled(
                    "No dates match the current range and day filter.",
                    Style::default().fg(Color::Yellow),
                )))]
            } else {
                plan.iter()
                    .map(|p| {
                        let (badge, badge_style) = if app.auto_approve && is_parent && p.pending_approval_id.is_some() {
                            ("APPROVE (SUB)", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD))
                        } else if p.already_exists && app.skip_existing {
                            ("SKIP (APPRVD)", Style::default().fg(Color::Yellow))
                        } else if p.already_exists {
                            ("EXISTS", Style::default().fg(Color::LightRed))
                        } else {
                            ("READY", Style::default().fg(Color::Green))
                        };
                        ListItem::new(Line::from(vec![
                            Span::styled(format!("[{badge:<13}] "), badge_style),
                            Span::raw(p.label.clone()),
                        ]))
                    })
                    .collect()
            };

            let list = List::new(items).block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Blue)),
            );
            frame.render_widget(list, area);
        }
        Err(err) => {
            let p = Paragraph::new(Line::from(Span::styled(err, Style::default().fg(Color::Red))))
                .wrap(Wrap { trim: true })
                .block(
                    Block::default()
                        .title(" Planned Passes (Invalid Input) ")
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Red)),
                );
            frame.render_widget(p, area);
        }
    }
}

fn draw_progress_and_logs(frame: &mut Frame, area: Rect, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(4)])
        .split(area);

    let ratio = if app.progress_total > 0 {
        (app.progress_done as f64 / app.progress_total as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let label = if app.progress_total > 0 {
        format!("{}/{}", app.progress_done, app.progress_total)
    } else {
        "Idle".to_string()
    };
    let gauge = Gauge::default()
        .block(Block::default().title(" Batch Progress ").borders(Borders::ALL))
        .gauge_style(Style::default().fg(Color::Green).bg(Color::DarkGray))
        .ratio(ratio)
        .label(label);
    frame.render_widget(gauge, chunks[0]);

    let visible_height = chunks[1].height.saturating_sub(2) as usize;
    let skip = app.logs.len().saturating_sub(visible_height);
    let items: Vec<ListItem> = app
        .logs
        .iter()
        .skip(skip)
        .map(|entry| {
            let color = match entry.kind {
                LogKind::Info => Color::Cyan,
                LogKind::Success => Color::Green,
                LogKind::Skipped => Color::Yellow,
                LogKind::Error => Color::Red,
            };
            ListItem::new(Line::from(Span::styled(entry.text.clone(), Style::default().fg(color))))
        })
        .collect();

    let log_list = List::new(items).block(Block::default().title(" Activity Log ").borders(Borders::ALL));
    frame.render_widget(log_list, chunks[1]);
}

fn draw_passes_tab(frame: &mut Frame, area: Rect, app: &App) {
    let header = Row::new(vec!["From", "To", "Type", "Reason", "Parent", "Status", "ID"])
        .style(Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD))
        .bottom_margin(1);

    let rows: Vec<Row> = app
        .existing_passes
        .iter()
        .map(|r| {
            let status_color = match r.status.as_str() {
                "APPRVD" | "CMPT" => Color::Green,
                "SUB" => Color::Yellow,
                "CNCL" | "EXP" => Color::DarkGray,
                "REJ" => Color::Red,
                _ => Color::White,
            };
            let pass_name = if !r.pass_ty_nme.is_empty() {
                r.pass_ty_nme.as_str()
            } else {
                r.pass_ty_code.as_str()
            };
            Row::new(vec![
                Cell::from(r.frdt.get(..16).unwrap_or(&r.frdt).replace('T', " ")),
                Cell::from(r.todt.get(..16).unwrap_or(&r.todt).replace('T', " ")),
                Cell::from(pass_name.to_string()),
                Cell::from(r.rson.clone()),
                Cell::from(r.prnt_ap.clone()),
                Cell::from(Span::styled(r.status.clone(), Style::default().fg(status_color))),
                Cell::from(r.id.clone()),
            ])
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Length(18),
            Constraint::Length(18),
            Constraint::Length(20),
            Constraint::Min(14),
            Constraint::Length(8),
            Constraint::Length(8),
            Constraint::Length(25),
        ],
    )
    .header(header)
    .block(
        Block::default()
            .title(" Existing Gate Passes — ↑/↓: select • a: Approve (or all pending) • A: Approve all • c: Cancel • r: Refresh ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan)),
    )
    .row_highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD))
    .highlight_symbol("▸ ");

    let mut state = TableState::default();
    if !app.existing_passes.is_empty() {
        state.select(Some(app.pass_table_idx.min(app.existing_passes.len() - 1)));
    }
    frame.render_stateful_widget(table, area, &mut state);
}

fn draw_cron_tab(frame: &mut Frame, area: Rect, app: &App) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
        .split(area);

    let st = &app.cron_status;
    let cfg = &st.config;

    let (badge, badge_style, toggle_hint) = if st.enabled {
        (
            " ● ENABLED ",
            Style::default().fg(Color::Black).bg(Color::Green).add_modifier(Modifier::BOLD),
            "Press [Space / Enter / t] to DISABLE weekly cron",
        )
    } else {
        (
            " ○ DISABLED ",
            Style::default().fg(Color::Black).bg(Color::Yellow).add_modifier(Modifier::BOLD),
            "Press [Space / Enter / t] to ENABLE weekly cron",
        )
    };

    let creds_line = if st.has_saved_creds {
        Span::styled("Saved (~/.config/camu-gatepass-tui/cron.env, 0600)", Style::default().fg(Color::Green))
    } else {
        Span::styled(
            "Will be saved from active session when enabled",
            Style::default().fg(Color::Yellow),
        )
    };

    let crontab_display = st
        .crontab_line
        .clone()
        .unwrap_or_else(|| "(not currently installed in crontab)".to_string());

    let lines = vec![
        Line::from(vec![
            Span::styled("Status:          ", Style::default().fg(Color::Gray)),
            Span::styled(badge, badge_style),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Schedule:        ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!("{}  (Every Thursday at 2:00 PM IST)", cron::CRON_SCHEDULE),
                Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("Next Run:        ", Style::default().fg(Color::Gray)),
            Span::styled(cron::next_thursday_2pm_label(), Style::default().fg(Color::White)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Pass Type:       ", Style::default().fg(Color::Gray)),
            Span::raw(format!("{} ({})", cfg.pass_name, cfg.pass_cd)),
        ]),
        Line::from(vec![
            Span::styled("Window:          ", Style::default().fg(Color::Gray)),
            Span::raw(format!(
                "{} day(s) starting +{} day ({} → {})",
                cfg.num_days, cfg.start_offset_days, cfg.from_time, cfg.to_time
            )),
        ]),
        Line::from(vec![
            Span::styled("Day Filter:      ", Style::default().fg(Color::Gray)),
            Span::raw(cfg.day_filter.label()),
        ]),
        Line::from(vec![
            Span::styled("Reason:          ", Style::default().fg(Color::Gray)),
            Span::raw(cfg.reason.clone()),
        ]),
        Line::from(vec![
            Span::styled("Auto-Approve:    ", Style::default().fg(Color::Gray)),
            Span::styled(
                if cfg.auto_approve { "Yes (parent)" } else { "No" },
                Style::default().fg(if cfg.auto_approve { Color::Green } else { Color::Yellow }),
            ),
        ]),
        Line::from(vec![
            Span::styled("Skip Duplicates: ", Style::default().fg(Color::Gray)),
            Span::raw(if cfg.skip_existing { "Yes" } else { "No" }),
        ]),
        Line::from(vec![
            Span::styled("Credentials:     ", Style::default().fg(Color::Gray)),
            creds_line,
        ]),
        Line::from(""),
        Line::from(Span::styled("Crontab Entry:", Style::default().fg(Color::Gray))),
        Line::from(Span::styled(crontab_display, Style::default().fg(Color::DarkGray))),
        Line::from(""),
        Line::from(Span::styled(
            toggle_hint,
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "[s] Sync form settings to cron.json   •   [x] Dry-run weekly batch   •   [r] Reload",
            Style::default().fg(Color::Gray),
        )),
    ];

    let left = Paragraph::new(lines).wrap(Wrap { trim: false }).block(
        Block::default()
            .title(" Weekly Auto-Apply Cron (Thu 2:00 PM IST) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(if st.enabled { Color::Green } else { Color::Cyan })),
    );
    frame.render_widget(left, cols[0]);

    let right_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
        .split(cols[1]);

    let preview_items: Vec<ListItem> = if app.cron_preview_lines.is_empty() {
        vec![ListItem::new(Span::styled(
            "Press [x] to dry-run the weekly batch against your live account.",
            Style::default().fg(Color::DarkGray),
        ))]
    } else {
        app.cron_preview_lines
            .iter()
            .map(|l| {
                let color = if l.contains("ERROR") || l.contains("FAIL") {
                    Color::Red
                } else if l.contains("SKIP") {
                    Color::Yellow
                } else if l.contains("WOULD APPLY") || l.contains("OK") {
                    Color::Green
                } else {
                    Color::Cyan
                };
                ListItem::new(Span::styled(l.clone(), Style::default().fg(color)))
            })
            .collect()
    };
    frame.render_widget(
        List::new(preview_items).block(Block::default().title(" Dry-Run Output [x] ").borders(Borders::ALL)),
        right_chunks[0],
    );

    let log_items: Vec<ListItem> = if st.log_tail.is_empty() {
        vec![ListItem::new(Span::styled(
            "No cron runs recorded yet (~/.config/camu-gatepass-tui/cron.log).",
            Style::default().fg(Color::DarkGray),
        ))]
    } else {
        st.log_tail
            .iter()
            .map(|l| ListItem::new(Span::raw(l.clone())))
            .collect()
    };
    frame.render_widget(
        List::new(log_items).block(Block::default().title(" Recent cron.log ").borders(Borders::ALL)),
        right_chunks[1],
    );
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);

    let status_prefix = if app.busy {
        format!("{} ", SPINNER[app.spinner_tick % SPINNER.len()])
    } else {
        "● ".to_string()
    };
    let status_color = if app.confirm_cancel_id.is_some() {
        Color::Yellow
    } else if app.busy {
        Color::Cyan
    } else {
        Color::Green
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(status_prefix, Style::default().fg(status_color)),
            Span::styled(app.status_banner.clone(), Style::default().fg(Color::White)),
        ])),
        chunks[0],
    );

    let keys = match app.tab {
        MainTab::ApplyRange => {
            "↑/↓: field • ←/→: value/date • Ctrl+S: submit • F1/F2/F3: tabs • Ctrl+L: login • Ctrl+R: refresh • Esc: quit"
        }
        MainTab::ExistingPasses => {
            "↑/↓ or j/k: select • a/A: approve pending • c: cancel • r: refresh • Ctrl+L: login • F1/F2/F3: tabs • q: quit"
        }
        MainTab::WeeklyCron => {
            "Space/Enter/t: toggle cron • s: sync form • x: dry-run • r: reload • Ctrl+L: login • F1/F2/F3: tabs • q: quit"
        }
    };
    frame.render_widget(
        Paragraph::new(Span::styled(keys, Style::default().fg(Color::DarkGray))),
        chunks[1],
    );
}

fn render_input_box(frame: &mut Frame, area: Rect, title: &str, value: &str, active: bool, masked: bool) {
    let mut display = if masked {
        "•".repeat(value.chars().count())
    } else {
        value.to_string()
    };
    if active {
        display.push('▌');
    }
    let border_style = if active {
        Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let widget = Paragraph::new(display)
        .style(Style::default().fg(Color::White))
        .block(
            Block::default()
                .title(format!(" {title} "))
                .borders(Borders::ALL)
                .border_style(border_style),
        );
    frame.render_widget(widget, area);
}

fn centered_rect(percent_x: u16, height: u16, area: Rect) -> Rect {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(height.min(area.height)),
            Constraint::Min(0),
        ])
        .split(area);
    let horiz = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vert[1]);
    horiz[1]
}
