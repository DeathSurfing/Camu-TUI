use crate::api::{
    CamuClient, DEFAULT_BASE_URL, GatepassRecord, GatepassType, SessionContext, build_payload,
    find_new_gatepass_id, format_camu_iso, parse_flexible_date, parse_flexible_time,
};
use crate::cron::{self, CronConfig, CronDayFilter, CronStatus};
use chrono::{Datelike, Duration, Local, NaiveDate, Weekday};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Login,
    Main,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainTab {
    ApplyRange,
    ExistingPasses,
    WeeklyCron,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginField {
    BaseUrl,
    Email,
    Password,
    RememberCreds,
    Submit,
}

impl LoginField {
    const ALL: [LoginField; 5] = [
        LoginField::BaseUrl,
        LoginField::Email,
        LoginField::Password,
        LoginField::RememberCreds,
        LoginField::Submit,
    ];

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&f| f == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&f| f == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormField {
    PassType,
    StartDate,
    EndDate,
    DayFilter,
    ApplyMode,
    FromTime,
    ToTime,
    Reason,
    SkipExisting,
    AutoApprove,
    Submit,
}

impl FormField {
    pub const ALL: [FormField; 11] = [
        FormField::PassType,
        FormField::StartDate,
        FormField::EndDate,
        FormField::DayFilter,
        FormField::ApplyMode,
        FormField::FromTime,
        FormField::ToTime,
        FormField::Reason,
        FormField::SkipExisting,
        FormField::AutoApprove,
        FormField::Submit,
    ];

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&f| f == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&f| f == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    pub fn is_text_input(self) -> bool {
        matches!(
            self,
            FormField::StartDate | FormField::EndDate | FormField::FromTime | FormField::ToTime | FormField::Reason
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayFilter {
    EveryDay,
    WeekendsOnly,
    WeekdaysOnly,
}

impl DayFilter {
    pub fn label(self) -> &'static str {
        match self {
            DayFilter::EveryDay => "Every day",
            DayFilter::WeekendsOnly => "Weekends only (Sat & Sun)",
            DayFilter::WeekdaysOnly => "Weekdays only (Mon–Fri)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            DayFilter::EveryDay => DayFilter::WeekendsOnly,
            DayFilter::WeekendsOnly => DayFilter::WeekdaysOnly,
            DayFilter::WeekdaysOnly => DayFilter::EveryDay,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            DayFilter::EveryDay => DayFilter::WeekdaysOnly,
            DayFilter::WeekendsOnly => DayFilter::EveryDay,
            DayFilter::WeekdaysOnly => DayFilter::WeekendsOnly,
        }
    }

    pub fn matches(self, date: NaiveDate) -> bool {
        let is_weekend = matches!(date.weekday(), Weekday::Sat | Weekday::Sun);
        match self {
            DayFilter::EveryDay => true,
            DayFilter::WeekendsOnly => is_weekend,
            DayFilter::WeekdaysOnly => !is_weekend,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyMode {
    PerDay,
    SingleSpan,
}

impl ApplyMode {
    pub fn label(self) -> &'static str {
        match self {
            ApplyMode::PerDay => "One pass per day",
            ApplyMode::SingleSpan => "Single spanning pass",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            ApplyMode::PerDay => ApplyMode::SingleSpan,
            ApplyMode::SingleSpan => ApplyMode::PerDay,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlannedPass {
    pub label: String,
    pub frdt_iso: String,
    pub todt_iso: String,
    pub start_date_iso: String,
    pub already_exists: bool,
    pub pending_approval_id: Option<String>,
}

#[derive(Debug, Clone)]
pub enum LogKind {
    Info,
    Success,
    Skipped,
    Error,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub kind: LogKind,
    pub text: String,
}

#[derive(Debug)]
pub enum WorkerEvent {
    LoginOk {
        client: CamuClient,
        ctx: SessionContext,
        types: Vec<GatepassType>,
        passes: Vec<GatepassRecord>,
    },
    LoginErr(String),
    PassesLoaded(Result<Vec<GatepassRecord>, String>),
    BatchLog {
        done: usize,
        total: usize,
        entry: LogEntry,
    },
    BatchDone {
        created: usize,
        approved: usize,
        skipped: usize,
        failed: usize,
        refreshed_passes: Option<Vec<GatepassRecord>>,
    },
    ActionDone {
        entry: LogEntry,
        refreshed_passes: Option<Vec<GatepassRecord>>,
    },
    CronUpdated {
        status: CronStatus,
        entry: LogEntry,
    },
    CronDryRunDone(Result<Vec<String>, String>),
}

pub struct App {
    pub should_quit: bool,
    pub screen: Screen,
    pub tab: MainTab,
    pub busy: bool,
    pub spinner_tick: usize,

    // Login state
    pub base_url: String,
    pub email: String,
    pub password: String,
    pub remember_creds: bool,
    pub login_field: LoginField,
    pub login_error: Option<String>,

    // Authenticated session
    pub client: Option<CamuClient>,
    pub ctx: Option<SessionContext>,
    pub pass_types: Vec<GatepassType>,
    pub existing_passes: Vec<GatepassRecord>,

    // Apply Range form state
    pub form_field: FormField,
    pub selected_type_idx: usize,
    pub start_date: String,
    pub end_date: String,
    pub day_filter: DayFilter,
    pub apply_mode: ApplyMode,
    pub from_time: String,
    pub to_time: String,
    pub reason: String,
    pub skip_existing: bool,
    pub auto_approve: bool,

    // Batch progress & logs
    pub progress_done: usize,
    pub progress_total: usize,
    pub logs: Vec<LogEntry>,
    pub status_banner: String,

    // Existing passes tab state
    pub pass_table_idx: usize,
    pub confirm_cancel_id: Option<String>,

    // Weekly cron tab state
    pub cron_status: CronStatus,
    pub cron_preview_lines: Vec<String>,

    // Background worker channel
    tx: Sender<WorkerEvent>,
    rx: Receiver<WorkerEvent>,
}

impl App {
    pub fn new(force_login: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let base_url = std::env::var("CAMU_BASE_URL").unwrap_or_else(|_| DEFAULT_BASE_URL.to_string());
        let email = std::env::var("CAMU_EMAIL")
            .or_else(|_| std::env::var("CAMU_PARENT_EMAIL"))
            .unwrap_or_default();
        let password = std::env::var("CAMU_PASSWORD")
            .or_else(|_| std::env::var("CAMU_PARENT_PASSWORD"))
            .unwrap_or_default();

        let (default_start, default_end) = default_weekend_range();
        let login_field = if email.is_empty() {
            LoginField::Email
        } else if password.is_empty() {
            LoginField::Password
        } else {
            LoginField::Submit
        };

        let mut app = Self {
            should_quit: false,
            screen: Screen::Login,
            tab: MainTab::ApplyRange,
            busy: false,
            spinner_tick: 0,
            base_url,
            email,
            password,
            remember_creds: true,
            login_field,
            login_error: None,
            client: None,
            ctx: None,
            pass_types: Vec::new(),
            existing_passes: Vec::new(),
            form_field: FormField::StartDate,
            selected_type_idx: 0,
            start_date: default_start.format("%Y-%m-%d").to_string(),
            end_date: default_end.format("%Y-%m-%d").to_string(),
            day_filter: DayFilter::EveryDay,
            apply_mode: ApplyMode::PerDay,
            from_time: "1:00 AM".to_string(),
            to_time: "11:00 PM".to_string(),
            reason: "outing".to_string(),
            skip_existing: true,
            auto_approve: true,
            progress_done: 0,
            progress_total: 0,
            logs: Vec::new(),
            status_banner: "Enter your MyCamu parent email & password, then press Enter.".to_string(),
            pass_table_idx: 0,
            confirm_cancel_id: None,
            cron_status: cron::get_status(),
            cron_preview_lines: Vec::new(),
            tx,
            rx,
        };

        if !force_login && !app.email.trim().is_empty() && !app.password.is_empty() {
            app.start_login();
        }
        app
    }

    pub fn on_tick(&mut self) {
        self.spinner_tick = self.spinner_tick.wrapping_add(1);
        while let Ok(ev) = self.rx.try_recv() {
            self.handle_worker_event(ev);
        }
    }

    fn handle_worker_event(&mut self, ev: WorkerEvent) {
        match ev {
            WorkerEvent::LoginOk {
                client,
                ctx,
                types,
                passes,
            } => {
                self.busy = false;
                self.login_error = None;
                self.auto_approve = ctx.user_type == "parent";
                self.selected_type_idx = types
                    .iter()
                    .position(|t| {
                        t.pass_cd.eq_ignore_ascii_case("WEEK_END_PASS")
                            || t.code.to_lowercase().contains("week end")
                    })
                    .unwrap_or(0);
                self.status_banner = format!(
                    "Signed in as {} ({}) — {} existing gate passes loaded.",
                    ctx.student_name,
                    ctx.user_type,
                    passes.len()
                );
                self.logs.push(LogEntry {
                    kind: LogKind::Success,
                    text: format!(
                        "Authenticated ({}) for {} [{} pass type(s) available]",
                        ctx.user_type,
                        ctx.student_name,
                        types.len()
                    ),
                });
                self.client = Some(client);
                self.ctx = Some(ctx);
                self.pass_types = types;
                self.existing_passes = passes;
                if self.remember_creds && !self.email.trim().is_empty() && !self.password.is_empty() {
                    let _ = cron::save_credentials(&self.base_url, &self.email, &self.password);
                    self.cron_status = cron::get_status();
                }
                self.screen = Screen::Main;
            }
            WorkerEvent::LoginErr(err) => {
                self.busy = false;
                self.login_error = Some(err.clone());
                self.status_banner = format!("Login failed: {err}");
            }
            WorkerEvent::PassesLoaded(res) => {
                self.busy = false;
                match res {
                    Ok(passes) => {
                        self.status_banner = format!("Refreshed: {} gate passes.", passes.len());
                        self.existing_passes = passes;
                        if self.pass_table_idx >= self.existing_passes.len() && !self.existing_passes.is_empty() {
                            self.pass_table_idx = self.existing_passes.len() - 1;
                        }
                    }
                    Err(e) => {
                        self.status_banner = format!("Refresh failed: {e}");
                        self.logs.push(LogEntry {
                            kind: LogKind::Error,
                            text: format!("Refresh failed: {e}"),
                        });
                    }
                }
            }
            WorkerEvent::BatchLog { done, total, entry } => {
                self.progress_done = done;
                self.progress_total = total;
                self.logs.push(entry);
            }
            WorkerEvent::BatchDone {
                created,
                approved,
                skipped,
                failed,
                refreshed_passes,
            } => {
                self.busy = false;
                if let Some(passes) = refreshed_passes {
                    self.existing_passes = passes;
                }
                let summary = format!(
                    "Batch finished — created: {created}, approved: {approved}, skipped: {skipped}, failed: {failed}."
                );
                self.status_banner = summary.clone();
                self.logs.push(LogEntry {
                    kind: if failed == 0 { LogKind::Success } else { LogKind::Error },
                    text: summary,
                });
            }
            WorkerEvent::ActionDone {
                entry,
                refreshed_passes,
            } => {
                self.busy = false;
                if let Some(passes) = refreshed_passes {
                    self.existing_passes = passes;
                    if self.pass_table_idx >= self.existing_passes.len() && !self.existing_passes.is_empty() {
                        self.pass_table_idx = self.existing_passes.len() - 1;
                    }
                }
                self.status_banner = entry.text.clone();
                self.logs.push(entry);
            }
            WorkerEvent::CronUpdated { status, entry } => {
                self.busy = false;
                self.cron_status = status;
                self.status_banner = entry.text.clone();
                self.logs.push(entry);
            }
            WorkerEvent::CronDryRunDone(res) => {
                self.busy = false;
                match res {
                    Ok(lines) => {
                        self.status_banner = format!("Weekly cron dry-run complete ({} line(s)).", lines.len());
                        self.cron_preview_lines = lines;
                    }
                    Err(e) => {
                        self.status_banner = format!("Weekly cron dry-run failed: {e}");
                        self.cron_preview_lines = vec![format!("ERROR: {e}")];
                    }
                }
            }
        }
    }

    pub fn planned_passes(&self) -> Result<Vec<PlannedPass>, String> {
        let start = parse_flexible_date(&self.start_date)?;
        let end = parse_flexible_date(&self.end_date)?;
        if start > end {
            return Err("Start date must be on or before End date.".to_string());
        }
        let span_days = (end - start).num_days();
        if span_days > 90 {
            return Err("Date range is capped at 90 days at a time for safety.".to_string());
        }

        let from_t = parse_flexible_time(&self.from_time)?;
        let to_t = parse_flexible_time(&self.to_time)?;

        let active_dates: HashSet<&str> = self
            .existing_passes
            .iter()
            .filter(|r| r.is_active())
            .filter_map(|r| r.from_date_prefix())
            .collect();

        let pending_by_date = |date_iso: &str| -> Option<String> {
            self.existing_passes
                .iter()
                .find(|r| r.needs_parent_approval() && r.from_date_prefix() == Some(date_iso))
                .map(|r| r.id.clone())
        };

        match self.apply_mode {
            ApplyMode::SingleSpan => {
                if start == end && from_t >= to_t {
                    return Err("From time must be earlier than To time on the same day.".to_string());
                }
                let start_iso = start.format("%Y-%m-%d").to_string();
                let already_exists = active_dates.contains(start_iso.as_str());
                let pending_approval_id = pending_by_date(&start_iso);
                Ok(vec![PlannedPass {
                    label: format!(
                        "{} ({}) {} → {} ({}) {}",
                        start.format("%d-%b-%Y"),
                        start.format("%a"),
                        from_t.format("%-I:%M %p"),
                        end.format("%d-%b-%Y"),
                        end.format("%a"),
                        to_t.format("%-I:%M %p"),
                    ),
                    frdt_iso: format_camu_iso(start, from_t),
                    todt_iso: format_camu_iso(end, to_t),
                    start_date_iso: start_iso,
                    already_exists,
                    pending_approval_id,
                }])
            }
            ApplyMode::PerDay => {
                if from_t >= to_t {
                    return Err("From time must be earlier than To time for per-day passes.".to_string());
                }
                let mut items = Vec::new();
                let mut cur = start;
                while cur <= end {
                    if self.day_filter.matches(cur) {
                        let date_iso = cur.format("%Y-%m-%d").to_string();
                        let already_exists = active_dates.contains(date_iso.as_str());
                        let pending_approval_id = pending_by_date(&date_iso);
                        items.push(PlannedPass {
                            label: format!(
                                "{} ({})  {} → {}",
                                cur.format("%d-%b-%Y"),
                                cur.format("%a"),
                                from_t.format("%-I:%M %p"),
                                to_t.format("%-I:%M %p"),
                            ),
                            frdt_iso: format_camu_iso(cur, from_t),
                            todt_iso: format_camu_iso(cur, to_t),
                            start_date_iso: date_iso,
                            already_exists,
                            pending_approval_id,
                        });
                    }
                    cur += Duration::days(1);
                }
                Ok(items)
            }
        }
    }

    pub fn selected_pass_type(&self) -> Option<&GatepassType> {
        self.pass_types.get(self.selected_type_idx)
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }

        match self.screen {
            Screen::Login => self.handle_login_key(key),
            Screen::Main => self.handle_main_key(key),
        }
    }

    fn handle_login_key(&mut self, key: KeyEvent) {
        if self.busy {
            if key.code == KeyCode::Esc {
                self.should_quit = true;
            }
            return;
        }

        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('u') {
            match self.login_field {
                LoginField::BaseUrl => self.base_url.clear(),
                LoginField::Email => self.email.clear(),
                LoginField::Password => self.password.clear(),
                LoginField::RememberCreds | LoginField::Submit => {}
            }
            return;
        }

        match key.code {
            KeyCode::Esc => self.should_quit = true,
            KeyCode::Tab | KeyCode::Down => self.login_field = self.login_field.next(),
            KeyCode::BackTab | KeyCode::Up => self.login_field = self.login_field.prev(),
            KeyCode::Enter => match self.login_field {
                LoginField::Submit | LoginField::Password => self.start_login(),
                LoginField::RememberCreds => self.remember_creds = !self.remember_creds,
                _ => self.login_field = self.login_field.next(),
            },
            KeyCode::Backspace => match self.login_field {
                LoginField::BaseUrl => {
                    self.base_url.pop();
                }
                LoginField::Email => {
                    self.email.pop();
                }
                LoginField::Password => {
                    self.password.pop();
                }
                LoginField::RememberCreds | LoginField::Submit => {}
            },
            KeyCode::Char(c) => match self.login_field {
                LoginField::BaseUrl => self.base_url.push(c),
                LoginField::Email => self.email.push(c),
                LoginField::Password => self.password.push(c),
                LoginField::RememberCreds => {
                    if c == ' ' {
                        self.remember_creds = !self.remember_creds;
                    }
                }
                LoginField::Submit => {
                    if c == 'q' {
                        self.should_quit = true;
                    } else if c == ' ' {
                        self.start_login();
                    }
                }
            },
            _ => {}
        }
    }

    fn handle_main_key(&mut self, key: KeyEvent) {
        // Cancel confirmation bar takes priority
        if let Some(cancel_id) = self.confirm_cancel_id.clone() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.confirm_cancel_id = None;
                    self.start_cancel(cancel_id);
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.confirm_cancel_id = None;
                    self.status_banner = "Cancellation aborted.".to_string();
                }
                _ => {}
            }
            return;
        }

        // Global shortcuts when not busy
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('s') {
            if self.tab == MainTab::ApplyRange && !self.busy {
                self.start_batch_apply();
            }
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('r') {
            if !self.busy {
                self.start_refresh();
            }
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('l') {
            if !self.busy {
                self.screen = Screen::Login;
                self.login_field = LoginField::Email;
                self.login_error = None;
                self.status_banner = "Switch account or update credentials.".to_string();
            }
            return;
        }
        if key.code == KeyCode::F(1) {
            self.tab = MainTab::ApplyRange;
            return;
        }
        if key.code == KeyCode::F(2) {
            self.tab = MainTab::ExistingPasses;
            return;
        }
        if key.code == KeyCode::F(3) {
            self.tab = MainTab::WeeklyCron;
            self.cron_status = cron::get_status();
            return;
        }

        match self.tab {
            MainTab::ApplyRange => self.handle_apply_tab_key(key),
            MainTab::ExistingPasses => self.handle_passes_tab_key(key),
            MainTab::WeeklyCron => self.handle_cron_tab_key(key),
        }
    }

    fn handle_apply_tab_key(&mut self, key: KeyEvent) {
        if self.busy {
            return;
        }

        let in_text = self.form_field.is_text_input();

        match key.code {
            KeyCode::Esc => {
                self.should_quit = true;
            }
            KeyCode::Tab => {
                if !in_text {
                    self.tab = MainTab::ExistingPasses;
                } else {
                    self.form_field = self.form_field.next();
                }
            }
            KeyCode::BackTab | KeyCode::Up => self.form_field = self.form_field.prev(),
            KeyCode::Down => self.form_field = self.form_field.next(),
            KeyCode::Left => self.adjust_selected_field(-1),
            KeyCode::Right => self.adjust_selected_field(1),
            KeyCode::Enter => {
                if self.form_field == FormField::Submit {
                    self.start_batch_apply();
                } else if matches!(
                    self.form_field,
                    FormField::SkipExisting | FormField::AutoApprove | FormField::ApplyMode
                ) {
                    self.adjust_selected_field(1);
                } else {
                    self.form_field = self.form_field.next();
                }
            }
            KeyCode::Backspace if in_text => match self.form_field {
                FormField::StartDate => {
                    self.start_date.pop();
                }
                FormField::EndDate => {
                    self.end_date.pop();
                }
                FormField::FromTime => {
                    self.from_time.pop();
                }
                FormField::ToTime => {
                    self.to_time.pop();
                }
                FormField::Reason => {
                    self.reason.pop();
                }
                _ => {}
            },
            KeyCode::Char('[') if matches!(self.form_field, FormField::StartDate | FormField::EndDate) => {
                self.adjust_selected_field(-1);
            }
            KeyCode::Char(']') if matches!(self.form_field, FormField::StartDate | FormField::EndDate) => {
                self.adjust_selected_field(1);
            }
            KeyCode::Char(c) if in_text => match self.form_field {
                FormField::StartDate => self.start_date.push(c),
                FormField::EndDate => self.end_date.push(c),
                FormField::FromTime => self.from_time.push(c),
                FormField::ToTime => self.to_time.push(c),
                FormField::Reason => self.reason.push(c),
                _ => {}
            },
            KeyCode::Char(' ') => {
                if self.form_field == FormField::Submit {
                    self.start_batch_apply();
                } else {
                    self.adjust_selected_field(1);
                }
            }
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('2') => self.tab = MainTab::ExistingPasses,
            KeyCode::Char('3') => {
                self.tab = MainTab::WeeklyCron;
                self.cron_status = cron::get_status();
            }
            KeyCode::Char('r') => self.start_refresh(),
            _ => {}
        }
    }

    fn adjust_selected_field(&mut self, delta: i64) {
        match self.form_field {
            FormField::PassType => {
                if !self.pass_types.is_empty() {
                    let len = self.pass_types.len() as i64;
                    self.selected_type_idx = ((self.selected_type_idx as i64 + delta).rem_euclid(len)) as usize;
                }
            }
            FormField::StartDate => {
                if let Ok(d) = parse_flexible_date(&self.start_date) {
                    let next = d + Duration::days(delta);
                    self.start_date = next.format("%Y-%m-%d").to_string();
                    if let Ok(end) = parse_flexible_date(&self.end_date)
                        && next > end
                    {
                        self.end_date = next.format("%Y-%m-%d").to_string();
                    }
                }
            }
            FormField::EndDate => {
                if let Ok(d) = parse_flexible_date(&self.end_date) {
                    let next = d + Duration::days(delta);
                    self.end_date = next.format("%Y-%m-%d").to_string();
                    if let Ok(start) = parse_flexible_date(&self.start_date)
                        && next < start
                    {
                        self.start_date = next.format("%Y-%m-%d").to_string();
                    }
                }
            }
            FormField::DayFilter => {
                self.day_filter = if delta >= 0 {
                    self.day_filter.next()
                } else {
                    self.day_filter.prev()
                };
            }
            FormField::ApplyMode => {
                self.apply_mode = self.apply_mode.toggle();
            }
            FormField::SkipExisting => {
                self.skip_existing = !self.skip_existing;
            }
            FormField::AutoApprove => {
                if self.ctx.as_ref().is_some_and(|c| c.user_type == "parent") {
                    self.auto_approve = !self.auto_approve;
                }
            }
            _ => {}
        }
    }

    fn handle_passes_tab_key(&mut self, key: KeyEvent) {
        if self.busy {
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Tab => {
                self.tab = MainTab::WeeklyCron;
                self.cron_status = cron::get_status();
            }
            KeyCode::Char('1') => self.tab = MainTab::ApplyRange,
            KeyCode::Char('3') => {
                self.tab = MainTab::WeeklyCron;
                self.cron_status = cron::get_status();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !self.existing_passes.is_empty() {
                    self.pass_table_idx = (self.pass_table_idx + 1).min(self.existing_passes.len() - 1);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.pass_table_idx = self.pass_table_idx.saturating_sub(1);
            }
            KeyCode::Char('r') => self.start_refresh(),
            KeyCode::Char('a') => {
                if let Some(rec) = self.existing_passes.get(self.pass_table_idx).cloned()
                    && rec.needs_parent_approval()
                {
                    self.start_approve_single(rec);
                } else {
                    // If user forgot to select the pending row, auto-approve all pending passes
                    self.start_approve_all_pending();
                }
            }
            KeyCode::Char('A') => self.start_approve_all_pending(),
            KeyCode::Char('c') => {
                if let Some(rec) = self.existing_passes.get(self.pass_table_idx)
                    && rec.is_active()
                    && !rec.id.is_empty()
                {
                    self.confirm_cancel_id = Some(rec.id.clone());
                    self.status_banner = format!(
                        "Cancel gate pass {} ({} -> {})? Press [y] to confirm or [n] to keep.",
                        rec.id,
                        rec.frdt.get(..16).unwrap_or(&rec.frdt),
                        rec.todt.get(..16).unwrap_or(&rec.todt),
                    );
                }
            }
            _ => {}
        }
    }

    fn handle_cron_tab_key(&mut self, key: KeyEvent) {
        if self.busy {
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Tab | KeyCode::Char('1') => self.tab = MainTab::ApplyRange,
            KeyCode::Char('2') => self.tab = MainTab::ExistingPasses,
            KeyCode::Char(' ') | KeyCode::Enter | KeyCode::Char('t') => self.toggle_cron(),
            KeyCode::Char('s') => self.sync_cron_config_from_form(),
            KeyCode::Char('x') => self.start_cron_dry_run(),
            KeyCode::Char('r') => {
                self.cron_status = cron::get_status();
                self.status_banner = "Reloaded crontab status and cron.log.".to_string();
            }
            _ => {}
        }
    }

    fn build_cron_config_from_form(&self) -> CronConfig {
        let (pass_cd, pass_name) = self
            .selected_pass_type()
            .map(|t| (t.pass_cd.clone(), t.display_name().to_string()))
            .unwrap_or_else(|| ("WEEK_END_PASS".to_string(), "Week End Gate Pass".to_string()));
        let day_filter = match self.day_filter {
            DayFilter::EveryDay => CronDayFilter::EveryDay,
            DayFilter::WeekendsOnly => CronDayFilter::WeekendsOnly,
            DayFilter::WeekdaysOnly => CronDayFilter::WeekdaysOnly,
        };
        CronConfig {
            base_url: self.base_url.trim().to_string(),
            pass_cd,
            pass_name,
            from_time: self.from_time.trim().to_string(),
            to_time: self.to_time.trim().to_string(),
            reason: if self.reason.trim().is_empty() {
                "outing".to_string()
            } else {
                self.reason.trim().to_string()
            },
            day_filter,
            auto_approve: self.auto_approve,
            skip_existing: self.skip_existing,
            start_offset_days: 1,
            num_days: 7,
        }
    }

    pub fn toggle_cron(&mut self) {
        let currently_enabled = self.cron_status.enabled;
        let cfg = self.build_cron_config_from_form();
        let email = self.email.clone();
        let password = self.password.clone();
        let tx = self.tx.clone();

        self.busy = true;
        self.status_banner = if currently_enabled {
            "Disabling weekly cron job...".to_string()
        } else {
            "Enabling weekly cron job (Every Thu 2:00 PM IST)...".to_string()
        };

        thread::spawn(move || {
            let res = if currently_enabled {
                cron::disable_cron().map(|st| {
                    (
                        st,
                        LogEntry {
                            kind: LogKind::Skipped,
                            text: "Weekly cron DISABLED (removed from crontab).".to_string(),
                        },
                    )
                })
            } else {
                let creds = (!email.trim().is_empty() && !password.is_empty())
                    .then_some((email.as_str(), password.as_str()));
                cron::enable_cron(&cfg, creds).map(|st| {
                    (
                        st,
                        LogEntry {
                            kind: LogKind::Success,
                            text: "Weekly cron ENABLED: Every Thu 2:00 PM IST (next 7 days, auto-approve)."
                                .to_string(),
                        },
                    )
                })
            };

            match res {
                Ok((status, entry)) => {
                    let _ = tx.send(WorkerEvent::CronUpdated { status, entry });
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::CronUpdated {
                        status: cron::get_status(),
                        entry: LogEntry {
                            kind: LogKind::Error,
                            text: format!("Cron update failed: {e}"),
                        },
                    });
                }
            }
        });
    }

    fn sync_cron_config_from_form(&mut self) {
        let cfg = self.build_cron_config_from_form();
        match cron::save_config(&cfg) {
            Ok(()) => {
                if !self.email.trim().is_empty() && !self.password.is_empty() {
                    let _ = cron::save_credentials(&cfg.base_url, &self.email, &self.password);
                }
                self.cron_status = cron::get_status();
                self.status_banner =
                    "Saved current form settings (type, times, reason, filter) to cron.json.".to_string();
            }
            Err(e) => {
                self.status_banner = format!("Failed saving cron config: {e}");
            }
        }
    }

    fn start_cron_dry_run(&mut self) {
        self.busy = true;
        self.status_banner = "Running weekly cron dry-run...".to_string();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = cron::run_weekly_batch(true);
            let _ = tx.send(WorkerEvent::CronDryRunDone(res));
        });
    }

    pub fn start_login(&mut self) {
        if self.busy {
            return;
        }
        let base_url = self.base_url.trim().to_string();
        let email = self.email.trim().to_string();
        let password = self.password.clone();
        if base_url.is_empty() || email.is_empty() || password.is_empty() {
            self.login_error = Some("Base URL, email, and password are all required.".to_string());
            return;
        }
        self.busy = true;
        self.login_error = None;
        self.status_banner = "Signing in to MyCamu...".to_string();
        let tx = self.tx.clone();

        thread::spawn(move || {
            let result = (|| -> Result<(CamuClient, SessionContext, Vec<GatepassType>, Vec<GatepassRecord>), String> {
                let mut client = CamuClient::new(&base_url)?;
                let ctx = client.login(&email, &password)?;
                let types = client.get_gatepass_types()?;
                let passes = client.list_gatepasses(&ctx.stu_id)?;
                Ok((client, ctx, types, passes))
            })();

            match result {
                Ok((client, ctx, types, passes)) => {
                    let _ = tx.send(WorkerEvent::LoginOk {
                        client,
                        ctx,
                        types,
                        passes,
                    });
                }
                Err(err) => {
                    let _ = tx.send(WorkerEvent::LoginErr(err));
                }
            }
        });
    }

    pub fn start_refresh(&mut self) {
        let (Some(client), Some(ctx)) = (self.client.clone(), self.ctx.clone()) else {
            return;
        };
        self.busy = true;
        self.status_banner = "Refreshing existing gate passes...".to_string();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = client.list_gatepasses(&ctx.stu_id);
            let _ = tx.send(WorkerEvent::PassesLoaded(res));
        });
    }

    pub fn start_batch_apply(&mut self) {
        let (Some(client), Some(ctx)) = (self.client.clone(), self.ctx.clone()) else {
            return;
        };
        let Some(pass_type) = self.selected_pass_type().cloned() else {
            self.status_banner = "No gate pass type available on this account.".to_string();
            return;
        };
        if self.reason.trim().is_empty() {
            self.status_banner = "Reason cannot be empty.".to_string();
            return;
        }
        let plan = match self.planned_passes() {
            Ok(p) if !p.is_empty() => p,
            Ok(_) => {
                self.status_banner = "No dates match the selected range and day filter.".to_string();
                return;
            }
            Err(e) => {
                self.status_banner = e;
                return;
            }
        };

        let reason = self.reason.trim().to_string();
        let skip_existing = self.skip_existing;
        let auto_approve = self.auto_approve && ctx.user_type == "parent";
        let total = plan.len();

        self.busy = true;
        self.progress_done = 0;
        self.progress_total = total;
        self.status_banner = format!("Running batch for {total} pass(es)...");
        self.logs.push(LogEntry {
            kind: LogKind::Info,
            text: format!(
                "Starting batch: {total} pass(es), type={}, auto_approve={auto_approve}, skip_existing={skip_existing}",
                pass_type.display_name()
            ),
        });

        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut created = 0usize;
            let mut approved = 0usize;
            let mut skipped = 0usize;
            let mut failed = 0usize;

            let mut known_records = client.list_gatepasses(&ctx.stu_id).unwrap_or_default();
            let mut existing_ids: HashSet<String> = known_records
                .iter()
                .filter(|r| !r.id.is_empty())
                .map(|r| r.id.clone())
                .collect();

            for (idx, item) in plan.iter().enumerate() {
                let done = idx + 1;
                if auto_approve && let Some(ref pending_id) = item.pending_approval_id {
                    match client.approve_gatepass(&ctx, pending_id) {
                        Ok(_) => {
                            approved += 1;
                            let _ = tx.send(WorkerEvent::BatchLog {
                                done,
                                total,
                                entry: LogEntry {
                                    kind: LogKind::Success,
                                    text: format!(
                                        "APPR {} — approved existing pending pass ({pending_id})",
                                        item.start_date_iso
                                    ),
                                },
                            });
                        }
                        Err(err) => {
                            failed += 1;
                            let _ = tx.send(WorkerEvent::BatchLog {
                                done,
                                total,
                                entry: LogEntry {
                                    kind: LogKind::Error,
                                    text: format!(
                                        "FAIL {} — approve existing pass ({pending_id}) failed: {err}",
                                        item.start_date_iso
                                    ),
                                },
                            });
                        }
                    }
                    continue;
                }
                if skip_existing && item.already_exists {
                    skipped += 1;
                    let _ = tx.send(WorkerEvent::BatchLog {
                        done,
                        total,
                        entry: LogEntry {
                            kind: LogKind::Skipped,
                            text: format!("SKIP {} — approved pass already exists", item.start_date_iso),
                        },
                    });
                    continue;
                }

                let payload = build_payload(
                    &ctx,
                    &pass_type.pass_cd,
                    item.frdt_iso.clone(),
                    item.todt_iso.clone(),
                    &reason,
                );

                match client.create_gatepass(&payload) {
                    Ok(crt_data) => {
                        created += 1;
                        if auto_approve {
                            match client.list_gatepasses(&ctx.stu_id) {
                                Ok(after) => {
                                    let new_id = find_new_gatepass_id(
                                        &crt_data,
                                        &after,
                                        &existing_ids,
                                        &item.frdt_iso,
                                        &item.todt_iso,
                                        &reason,
                                    );
                                    known_records = after;
                                    for r in &known_records {
                                        if !r.id.is_empty() {
                                            existing_ids.insert(r.id.clone());
                                        }
                                    }
                                    if let Some(id) = new_id {
                                        match client.approve_gatepass(&ctx, &id) {
                                            Ok(_) => {
                                                approved += 1;
                                                let _ = tx.send(WorkerEvent::BatchLog {
                                                    done,
                                                    total,
                                                    entry: LogEntry {
                                                        kind: LogKind::Success,
                                                        text: format!(
                                                            "OK   {} — created & parent-approved ({id})",
                                                            item.label
                                                        ),
                                                    },
                                                });
                                            }
                                            Err(err) => {
                                                failed += 1;
                                                let _ = tx.send(WorkerEvent::BatchLog {
                                                    done,
                                                    total,
                                                    entry: LogEntry {
                                                        kind: LogKind::Error,
                                                        text: format!(
                                                            "WARN {} — created ({id}), approve failed: {err}",
                                                            item.label
                                                        ),
                                                    },
                                                });
                                            }
                                        }
                                    } else {
                                        failed += 1;
                                        let _ = tx.send(WorkerEvent::BatchLog {
                                            done,
                                            total,
                                            entry: LogEntry {
                                                kind: LogKind::Error,
                                                text: format!(
                                                    "WARN {} — created, but could not locate _id for approval",
                                                    item.label
                                                ),
                                            },
                                        });
                                    }
                                }
                                Err(err) => {
                                    failed += 1;
                                    let _ = tx.send(WorkerEvent::BatchLog {
                                        done,
                                        total,
                                        entry: LogEntry {
                                            kind: LogKind::Error,
                                            text: format!(
                                                "WARN {} — created, failed listing passes to approve: {err}",
                                                item.label
                                            ),
                                        },
                                    });
                                }
                            }
                        } else {
                            let _ = tx.send(WorkerEvent::BatchLog {
                                done,
                                total,
                                entry: LogEntry {
                                    kind: LogKind::Success,
                                    text: format!("OK   {} — created (pending approval)", item.label),
                                },
                            });
                        }
                    }
                    Err(err) => {
                        failed += 1;
                        let _ = tx.send(WorkerEvent::BatchLog {
                            done,
                            total,
                            entry: LogEntry {
                                kind: LogKind::Error,
                                text: format!("FAIL {} — {err}", item.label),
                            },
                        });
                    }
                }
            }

            let refreshed = client.list_gatepasses(&ctx.stu_id).ok();
            let _ = tx.send(WorkerEvent::BatchDone {
                created,
                approved,
                skipped,
                failed,
                refreshed_passes: refreshed,
            });
        });
    }

    fn start_approve_single(&mut self, rec: GatepassRecord) {
        let (Some(client), Some(ctx)) = (self.client.clone(), self.ctx.clone()) else {
            return;
        };
        if ctx.user_type != "parent" {
            self.status_banner = "Parent login is required to approve gate passes.".to_string();
            return;
        }
        if !rec.needs_parent_approval() {
            self.status_banner = format!("Gate pass {} is already '{}'.", rec.id, rec.status);
            return;
        }
        self.busy = true;
        self.status_banner = format!("Approving gate pass {}...", rec.id);
        let tx = self.tx.clone();
        thread::spawn(move || {
            let entry = match client.approve_gatepass(&ctx, &rec.id) {
                Ok(_) => LogEntry {
                    kind: LogKind::Success,
                    text: format!("Approved gate pass {} ({})", rec.id, rec.frdt.get(..10).unwrap_or("")),
                },
                Err(e) => LogEntry {
                    kind: LogKind::Error,
                    text: format!("Failed approving {}: {e}", rec.id),
                },
            };
            let refreshed = client.list_gatepasses(&ctx.stu_id).ok();
            let _ = tx.send(WorkerEvent::ActionDone {
                entry,
                refreshed_passes: refreshed,
            });
        });
    }

    fn start_approve_all_pending(&mut self) {
        let (Some(client), Some(ctx)) = (self.client.clone(), self.ctx.clone()) else {
            return;
        };
        if ctx.user_type != "parent" {
            self.status_banner = "Parent login is required to approve gate passes.".to_string();
            return;
        }
        let pending: Vec<GatepassRecord> = self
            .existing_passes
            .iter()
            .filter(|r| r.needs_parent_approval())
            .cloned()
            .collect();
        if pending.is_empty() {
            self.status_banner = "No pending gate passes awaiting parent approval.".to_string();
            return;
        }
        let count = pending.len();
        self.busy = true;
        self.status_banner = format!("Approving {count} pending gate pass(es)...");
        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut ok_count = 0usize;
            let mut fail_count = 0usize;
            for rec in pending {
                match client.approve_gatepass(&ctx, &rec.id) {
                    Ok(_) => ok_count += 1,
                    Err(_) => fail_count += 1,
                }
            }
            let entry = if fail_count == 0 {
                LogEntry {
                    kind: LogKind::Success,
                    text: format!("Approved all {ok_count} pending gate pass(es)."),
                }
            } else {
                LogEntry {
                    kind: LogKind::Error,
                    text: format!("Approved {ok_count} pending pass(es), {fail_count} failed."),
                }
            };
            let refreshed = client.list_gatepasses(&ctx.stu_id).ok();
            let _ = tx.send(WorkerEvent::ActionDone {
                entry,
                refreshed_passes: refreshed,
            });
        });
    }

    fn start_cancel(&mut self, gatepass_id: String) {
        let (Some(client), Some(ctx)) = (self.client.clone(), self.ctx.clone()) else {
            return;
        };
        self.busy = true;
        self.status_banner = format!("Cancelling gate pass {gatepass_id}...");
        let tx = self.tx.clone();
        thread::spawn(move || {
            let entry = match client.cancel_gatepass(&gatepass_id) {
                Ok(()) => LogEntry {
                    kind: LogKind::Success,
                    text: format!("Cancelled gate pass {gatepass_id}."),
                },
                Err(e) => LogEntry {
                    kind: LogKind::Error,
                    text: format!("Failed cancelling {gatepass_id}: {e}"),
                },
            };
            let refreshed = client.list_gatepasses(&ctx.stu_id).ok();
            let _ = tx.send(WorkerEvent::ActionDone {
                entry,
                refreshed_passes: refreshed,
            });
        });
    }
}

fn default_weekend_range() -> (NaiveDate, NaiveDate) {
    let today = Local::now().date_naive();
    let weekday_num = today.weekday().num_days_from_monday() as i64; // Mon=0 .. Sun=6
    let mut days_to_sat = (5 - weekday_num).rem_euclid(7);
    if days_to_sat == 0 {
        days_to_sat = 7;
    }
    let sat = today + Duration::days(days_to_sat);
    let sun = sat + Duration::days(1);
    (sat, sun)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_range_weekends_filter() {
        let mut app = App::new(true);
        app.start_date = "2026-12-18".into(); // Fri
        app.end_date = "2026-12-21".into(); // Mon
        app.day_filter = DayFilter::WeekendsOnly;
        app.apply_mode = ApplyMode::PerDay;
        let plan = app.planned_passes().unwrap();
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].start_date_iso, "2026-12-19");
        assert_eq!(plan[1].start_date_iso, "2026-12-20");
        assert_eq!(plan[0].frdt_iso, "2026-12-19T01:00:00Z");
        assert_eq!(plan[0].todt_iso, "2026-12-19T23:00:00Z");
    }

    #[test]
    fn single_span_mode_produces_one_pass() {
        let mut app = App::new(true);
        app.start_date = "2026-12-19".into();
        app.end_date = "2026-12-21".into();
        app.apply_mode = ApplyMode::SingleSpan;
        let plan = app.planned_passes().unwrap();
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].frdt_iso, "2026-12-19T01:00:00Z");
        assert_eq!(plan[0].todt_iso, "2026-12-21T23:00:00Z");
    }
}
