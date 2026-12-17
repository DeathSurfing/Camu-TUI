use crate::academics::{
    AttendanceLogEntry, AttendanceSummary, DayTimetable, Highlight, LogFilter, SubjectAttendance,
};
use crate::api::{
    self, CamuClient, GatepassRecord, GatepassType, SessionContext, build_payload, find_new_gatepass_id,
    format_camu_iso, login_or_restore, parse_flexible_date, parse_flexible_time,
};
use crate::config::{self, ApplyMode, Config, MAX_RANGE_DAYS};
use crate::cron::{self, CronStatus};
use chrono::{Duration, Local, NaiveDate, NaiveDateTime, NaiveTime};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Instant;
use tui_input::backend::crossterm::EventHandler;
use tui_input::{Input, InputRequest};

const DATE_FMT: &str = "%Y-%m-%d";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Login,
    Main,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Run,
    Passes,
    Timetable,
    Attendance,
    Defaults,
}

impl View {
    pub const ALL: [View; 5] = [View::Run, View::Passes, View::Timetable, View::Attendance, View::Defaults];

    pub fn title(self) -> &'static str {
        match self {
            View::Run => "Run",
            View::Passes => "Passes",
            View::Timetable => "Timetable",
            View::Attendance => "Attendance",
            View::Defaults => "Defaults",
        }
    }

    /// Tab label for narrow terminals.
    pub fn short_title(self) -> &'static str {
        match self {
            View::Run => "Run",
            View::Passes => "Pass",
            View::Timetable => "Time",
            View::Attendance => "Att",
            View::Defaults => "Def",
        }
    }

    /// `1`–`5` / `F1`–`F5`.
    pub fn number(self) -> usize {
        self.index() + 1
    }

    fn from_number(n: usize) -> Option<Self> {
        n.checked_sub(1).and_then(|i| Self::ALL.get(i).copied())
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|&v| v == self).unwrap_or(0)
    }

    fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginField {
    BaseUrl,
    Email,
    Password,
    Remember,
    Cookie,
    Submit,
}

impl LoginField {
    pub fn fields(cookie_mode: bool) -> &'static [LoginField] {
        if cookie_mode {
            &[LoginField::BaseUrl, LoginField::Cookie, LoginField::Submit]
        } else {
            &[
                LoginField::BaseUrl,
                LoginField::Email,
                LoginField::Password,
                LoginField::Remember,
                LoginField::Submit,
            ]
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunField {
    Start,
    End,
    Run,
}

impl RunField {
    const ALL: [RunField; 3] = [RunField::Start, RunField::End, RunField::Run];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultsField {
    PassType,
    RangeDays,
    FromTime,
    ToTime,
    Reason,
    DayFilter,
    Mode,
    AutoApprove,
    SkipExisting,
    MinAttendance,
    Cron,
    DryRun,
    CronLog,
}

impl DefaultsField {
    pub const SETTINGS: [DefaultsField; 10] = [
        DefaultsField::PassType,
        DefaultsField::RangeDays,
        DefaultsField::FromTime,
        DefaultsField::ToTime,
        DefaultsField::Reason,
        DefaultsField::DayFilter,
        DefaultsField::Mode,
        DefaultsField::AutoApprove,
        DefaultsField::SkipExisting,
        DefaultsField::MinAttendance,
    ];
    pub const CRON: [DefaultsField; 3] = [DefaultsField::Cron, DefaultsField::DryRun, DefaultsField::CronLog];

    pub fn all() -> impl Iterator<Item = DefaultsField> {
        Self::SETTINGS.into_iter().chain(Self::CRON)
    }

    pub fn label(self) -> &'static str {
        match self {
            DefaultsField::PassType => "Gate pass type",
            DefaultsField::RangeDays => "Default range",
            DefaultsField::FromTime => "From time",
            DefaultsField::ToTime => "To time",
            DefaultsField::Reason => "Reason",
            DefaultsField::DayFilter => "Day filter",
            DefaultsField::Mode => "Mode",
            DefaultsField::AutoApprove => "Auto-approve",
            DefaultsField::SkipExisting => "Skip duplicates",
            DefaultsField::MinAttendance => "Min attendance",
            DefaultsField::Cron => "Cron job",
            DefaultsField::DryRun => "Dry run",
            DefaultsField::CronLog => "Recent log",
        }
    }

    pub fn is_text(self) -> bool {
        matches!(
            self,
            DefaultsField::RangeDays | DefaultsField::Reason | DefaultsField::MinAttendance
        )
    }

    /// From/To time use the stepper instead of a text box.
    pub fn is_time(self) -> bool {
        matches!(self, DefaultsField::FromTime | DefaultsField::ToTime)
    }
}

/// Load state of something fetched lazily from MyCamu.
#[derive(Debug, Clone, PartialEq)]
pub enum Fetch<'a, T> {
    NotSignedIn,
    /// Signed in, but the cached session predates program metadata.
    NeedsResignIn,
    Loading,
    Failed(&'a str),
    Ready(&'a T),
}

/// The attendance drill-down for one subject.
#[derive(Debug, Clone)]
pub struct AttendanceLogView {
    pub subject: SubjectAttendance,
    pub filter: LogFilter,
    pub scroll: usize,
    pub loading: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditTarget {
    StartDate,
    EndDate,
    Setting(DefaultsField),
}

/// An inline text edit (dates, reason, range) backed by a cursor-aware `tui-input` field.
#[derive(Debug, Clone)]
pub struct Editing {
    pub target: EditTarget,
    pub input: Input,
}

/// Feeds a key to a `tui-input` field: ←/→, Home/End, ⌫/Del, ctrl+u/w/a/e/k, typing.
fn edit_input(input: &mut Input, key: KeyEvent) {
    input.handle_event(&Event::Key(key));
}

/// Inserts pasted text at the cursor.
fn insert_str(input: &mut Input, text: &str) {
    for c in text.chars() {
        input.handle(InputRequest::InsertChar(c));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Success,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
pub struct Status {
    pub text: String,
    pub tone: Tone,
}

/// How long a toast stays up before it dismisses itself.
pub const TOAST_SECS: u64 = 3;

/// A short, self-dismissing confirmation (save / approve / cancel / cron toggle).
#[derive(Debug, Clone)]
pub struct Toast {
    pub tone: Tone,
    pub text: String,
    pub shown_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanAction {
    /// Will create (and auto-approve, if enabled) a new pass.
    Create,
    /// An existing pending (`SUB`) pass will be parent-approved.
    Approve,
    /// An active pass already exists and duplicates are skipped.
    Done,
    /// An active pass exists but duplicates are allowed — a second one will be created.
    Duplicate,
}

#[derive(Debug, Clone)]
pub struct PlannedPass {
    pub date: NaiveDate,
    pub end_date: NaiveDate,
    pub frdt_iso: String,
    pub todt_iso: String,
    pub already_exists: bool,
    pub pending_approval_id: Option<String>,
}

impl PlannedPass {
    pub fn action(&self, auto_approve: bool, skip_existing: bool) -> PlanAction {
        if auto_approve && self.pending_approval_id.is_some() {
            PlanAction::Approve
        } else if self.already_exists && skip_existing {
            PlanAction::Done
        } else if self.already_exists {
            PlanAction::Duplicate
        } else {
            PlanAction::Create
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlanCounts {
    pub create: usize,
    pub approve: usize,
    pub done: usize,
}

impl PlanCounts {
    pub fn actionable(&self) -> usize {
        self.create + self.approve
    }
}

pub fn count_plan(plan: &[PlannedPass], auto_approve: bool, skip_existing: bool) -> PlanCounts {
    let mut c = PlanCounts::default();
    for p in plan {
        match p.action(auto_approve, skip_existing) {
            PlanAction::Create | PlanAction::Duplicate => c.create += 1,
            PlanAction::Approve => c.approve += 1,
            PlanAction::Done => c.done += 1,
        }
    }
    c
}

/// Builds the list of passes a run would touch, purely from config + dates + known passes.
pub fn build_plan(
    cfg: &Config,
    start_date: &str,
    end_date: &str,
    passes: &[GatepassRecord],
) -> Result<Vec<PlannedPass>, String> {
    let start = parse_flexible_date(start_date)?;
    let end = parse_flexible_date(end_date)?;
    if start > end {
        return Err("Start date must be on or before End date.".to_string());
    }
    if (end - start).num_days() > MAX_RANGE_DAYS {
        return Err(format!("Date range is capped at {MAX_RANGE_DAYS} days at a time."));
    }
    let from_t = parse_flexible_time(&cfg.from_time)?;
    let to_t = parse_flexible_time(&cfg.to_time)?;

    let active_dates: HashSet<&str> = passes
        .iter()
        .filter(|r| r.is_active())
        .filter_map(|r| r.start_date_prefix())
        .collect();
    let pending_for = |date_iso: &str| -> Option<String> {
        passes
            .iter()
            .find(|r| r.needs_parent_approval() && r.start_date_prefix() == Some(date_iso))
            .map(|r| r.id.clone())
    };
    let make = |from_date: NaiveDate, to_date: NaiveDate| {
        let iso = from_date.format(DATE_FMT).to_string();
        PlannedPass {
            date: from_date,
            end_date: to_date,
            frdt_iso: format_camu_iso(from_date, from_t),
            todt_iso: format_camu_iso(to_date, to_t),
            already_exists: active_dates.contains(iso.as_str()),
            pending_approval_id: pending_for(&iso),
        }
    };

    match cfg.apply_mode {
        ApplyMode::SingleSpan => {
            if start == end && from_t >= to_t {
                return Err("From time must be earlier than To time on the same day.".to_string());
            }
            Ok(vec![make(start, end)])
        }
        ApplyMode::PerDay => {
            if from_t >= to_t {
                return Err("From time must be earlier than To time (see Defaults).".to_string());
            }
            let mut items = Vec::new();
            let mut cur = start;
            while cur <= end {
                if cfg.day_filter.matches(cur) {
                    items.push(make(cur, cur));
                }
                cur += Duration::days(1);
            }
            Ok(items)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

impl LogEntry {
    fn new(kind: LogKind, text: impl Into<String>) -> Self {
        Self { kind, text: text.into() }
    }
}

#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // sent rarely, over a channel
pub enum WorkerEvent {
    LoginOk {
        client: CamuClient,
        ctx: SessionContext,
        types: Vec<GatepassType>,
        passes: Vec<GatepassRecord>,
        email: Option<String>,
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
    TimetableLoaded {
        date: NaiveDate,
        result: Result<DayTimetable, String>,
    },
    AttendanceLoaded(Result<AttendanceSummary, String>),
    AttendanceLogLoaded {
        subj_id: String,
        result: Result<Vec<AttendanceLogEntry>, String>,
    },
}

/// Wait this long after the last day-step before fetching, so holding ←/→ doesn't spam MyCamu.
const TIMETABLE_DEBOUNCE_MS: u128 = 250;

/// Everything `App` needs from the outside world; lets tests build an offline app.
pub struct AppInit {
    pub config: Config,
    pub config_dir: Option<PathBuf>,
    pub cron_status: CronStatus,
    pub base_url: String,
    pub email: String,
    pub password: String,
    pub force_login: bool,
    pub has_cached_session: bool,
    pub today: NaiveDate,
}

pub struct App {
    pub should_quit: bool,
    pub screen: Screen,
    pub view: View,
    pub busy: bool,
    pub spinner_tick: usize,
    pub show_help: bool,
    pub status: Status,
    pub toast: Option<Toast>,

    // Login (cursor-aware `tui-input` fields)
    pub base_url: Input,
    pub email: Input,
    pub password: Input,
    pub cookie: Input,
    pub cookie_mode: bool,
    pub remember_creds: bool,
    pub login_field: LoginField,
    pub login_error: Option<String>,

    // Session
    pub client: Option<CamuClient>,
    pub ctx: Option<SessionContext>,
    pub pass_types: Vec<GatepassType>,
    pub passes: Vec<GatepassRecord>,

    // Persistent defaults
    pub config: Config,
    pub config_dir: Option<PathBuf>,

    // Run view
    pub today: NaiveDate,
    pub start_date: String,
    pub end_date: String,
    pub dates_touched: bool,
    pub run_field: RunField,
    pub show_run_log: bool,
    pub progress_done: usize,
    pub progress_total: usize,
    pub run_log: Vec<LogEntry>,

    // Passes view
    pub pass_idx: usize,
    pub confirm_cancel: Option<GatepassRecord>,

    // Defaults view
    pub defaults_field: DefaultsField,
    pub editing: Option<Editing>,
    pub show_cron_output: bool,
    pub cron_output: Vec<String>,
    pub cron_output_is_dry_run: bool,
    pub cron_status: CronStatus,

    // Timetable view
    /// Fixed "now" for tests; `None` uses the local clock.
    pub now_override: Option<NaiveDateTime>,
    pub tt_date: NaiveDate,
    pub tt_cache: HashMap<NaiveDate, DayTimetable>,
    pub tt_inflight: HashSet<NaiveDate>,
    pub tt_errors: HashMap<NaiveDate, String>,
    pub tt_nav_at: Option<Instant>,
    pub tt_scroll: usize,
    /// Periods that fit on screen (written by the renderer, used to clamp scrolling).
    pub tt_capacity: Cell<usize>,

    // Attendance view
    pub att: Option<AttendanceSummary>,
    pub att_loading: bool,
    pub att_error: Option<String>,
    pub att_idx: usize,
    pub att_log: Option<AttendanceLogView>,
    pub att_log_cache: HashMap<String, Vec<AttendanceLogEntry>>,
    /// Log rows that fit on screen (written by the renderer).
    pub att_log_capacity: Cell<usize>,

    tx: Sender<WorkerEvent>,
    rx: Receiver<WorkerEvent>,
}

fn env_any(keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.trim().is_empty())
}

impl App {
    pub fn new(force_login: bool) -> Self {
        let config_dir = config::config_dir().ok();
        let config = config_dir
            .as_deref()
            .map(config::load_and_migrate)
            .unwrap_or_default();
        let base_url = env_any(&["CAMU_BASE_URL"]).unwrap_or_else(|| config.base_url.clone());
        let init = AppInit {
            base_url,
            email: env_any(&["CAMU_EMAIL", "CAMU_PARENT_EMAIL"]).unwrap_or_default(),
            password: env_any(&["CAMU_PASSWORD", "CAMU_PARENT_PASSWORD"]).unwrap_or_default(),
            cron_status: cron::get_status(),
            config,
            config_dir,
            force_login,
            has_cached_session: api::load_saved_session().is_some(),
            today: Local::now().date_naive(),
        };
        Self::from_init(init, true)
    }

    pub fn from_init(init: AppInit, connect: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let (start, end) = init.config.default_dates(init.today);
        let login_field = if init.email.is_empty() {
            LoginField::Email
        } else if init.password.is_empty() {
            LoginField::Password
        } else {
            LoginField::Submit
        };
        let mut app = Self {
            should_quit: false,
            screen: Screen::Login,
            view: View::Run,
            busy: false,
            spinner_tick: 0,
            show_help: false,
            status: Status {
                text: "Sign in with your MyCamu parent account.".to_string(),
                tone: Tone::Info,
            },
            toast: None,
            base_url: Input::new(init.base_url),
            email: Input::new(init.email),
            password: Input::new(init.password),
            cookie: Input::default(),
            cookie_mode: false,
            remember_creds: true,
            login_field,
            login_error: None,
            client: None,
            ctx: None,
            pass_types: Vec::new(),
            passes: Vec::new(),
            config: init.config,
            config_dir: init.config_dir,
            today: init.today,
            start_date: start.format(DATE_FMT).to_string(),
            end_date: end.format(DATE_FMT).to_string(),
            dates_touched: false,
            run_field: RunField::Run,
            show_run_log: false,
            progress_done: 0,
            progress_total: 0,
            run_log: Vec::new(),
            pass_idx: 0,
            confirm_cancel: None,
            defaults_field: DefaultsField::PassType,
            editing: None,
            show_cron_output: false,
            cron_output: Vec::new(),
            cron_output_is_dry_run: false,
            cron_status: init.cron_status,
            now_override: None,
            tt_date: init.today,
            tt_cache: HashMap::new(),
            tt_inflight: HashSet::new(),
            tt_errors: HashMap::new(),
            tt_nav_at: None,
            tt_scroll: 0,
            tt_capacity: Cell::new(usize::MAX),
            att: None,
            att_loading: false,
            att_error: None,
            att_idx: 0,
            att_log: None,
            att_log_cache: HashMap::new(),
            att_log_capacity: Cell::new(usize::MAX),
            tx,
            rx,
        };

        if connect && !init.force_login {
            if app.has_password_creds() {
                app.start_login();
            } else if init.has_cached_session {
                app.start_session_restore();
            }
        }
        app
    }

    // ───────────────────────────── helpers ─────────────────────────────

    fn set_status(&mut self, tone: Tone, text: impl Into<String>) {
        self.status = Status { text: text.into(), tone };
    }

    pub fn is_parent(&self) -> bool {
        self.ctx.as_ref().is_none_or(|c| c.user_type == "parent")
    }

    /// Auto-approve as it will actually apply (needs a parent login).
    pub fn effective_auto_approve(&self) -> bool {
        self.config.auto_approve && self.is_parent()
    }

    pub fn pending_count(&self) -> usize {
        self.passes.iter().filter(|r| r.needs_parent_approval()).count()
    }

    pub fn planned_passes(&self) -> Result<Vec<PlannedPass>, String> {
        build_plan(&self.config, &self.start_date, &self.end_date, &self.passes)
    }

    pub fn plan_counts(&self) -> Option<PlanCounts> {
        self.planned_passes()
            .ok()
            .map(|p| count_plan(&p, self.effective_auto_approve(), self.config.skip_existing))
    }

    /// Pass type used for runs: the configured one if the account offers it,
    /// else Week End / the first available type.
    pub fn effective_pass_type(&self) -> (String, String) {
        if self.pass_types.is_empty() {
            return (self.config.pass_cd.clone(), self.config.pass_name.clone());
        }
        let found = self
            .pass_types
            .iter()
            .find(|t| t.pass_cd.eq_ignore_ascii_case(&self.config.pass_cd))
            .or_else(|| {
                self.pass_types.iter().find(|t| {
                    t.pass_cd.eq_ignore_ascii_case("WEEK_END_PASS") || t.code.to_lowercase().contains("week end")
                })
            })
            .unwrap_or(&self.pass_types[0]);
        (found.pass_cd.clone(), found.display_name().to_string())
    }

    /// Email and password are both filled in.
    fn has_password_creds(&self) -> bool {
        !self.email.value().trim().is_empty() && !self.password.value().is_empty()
    }

    /// Shows a toast; it replaces any current one and dismisses itself after `TOAST_SECS`.
    pub fn toast(&mut self, tone: Tone, text: impl Into<String>) {
        self.toast = Some(Toast { tone, text: text.into(), shown_at: Instant::now() });
    }

    fn persist_config(&mut self, what: &str) {
        self.config = self.config.clone().sanitized();
        self.cron_status.config = self.config.clone();
        let Some(dir) = self.config_dir.clone() else {
            self.set_status(Tone::Warn, format!("{what} updated for this session (no config dir)."));
            return;
        };
        match config::save_to(&dir, &self.config) {
            Ok(_) => {
                self.toast(Tone::Success, format!("Saved {what}"));
                match self.config.validate() {
                    Ok(()) => {
                        let suffix = if self.cron_status.enabled { " · weekly run uses it too" } else { "" };
                        self.set_status(Tone::Success, format!("Saved {what}{suffix}."));
                    }
                    Err(e) => self.set_status(Tone::Warn, format!("Saved {what}, but: {e}")),
                }
            }
            Err(e) => self.set_status(Tone::Error, format!("Could not save defaults: {e}")),
        }
    }

    fn reset_dates(&mut self) {
        let (s, e) = self.config.default_dates(self.today);
        self.start_date = s.format(DATE_FMT).to_string();
        self.end_date = e.format(DATE_FMT).to_string();
        self.dates_touched = false;
    }

    fn sort_passes(passes: &mut [GatepassRecord]) {
        passes.sort_by(|a, b| b.frdt.cmp(&a.frdt));
    }

    fn set_passes(&mut self, mut passes: Vec<GatepassRecord>) {
        Self::sort_passes(&mut passes);
        self.passes = passes;
        if self.pass_idx >= self.passes.len() {
            self.pass_idx = self.passes.len().saturating_sub(1);
        }
    }

    fn switch_view(&mut self, view: View) {
        self.view = view;
        self.confirm_cancel = None;
        match view {
            // Refresh crontab state when opening Defaults (skipped in unit tests: no `crontab` calls).
            View::Defaults if cfg!(not(test)) => {
                self.cron_status = cron::get_status();
                self.cron_status.config = self.config.clone();
            }
            View::Timetable => {
                self.tt_nav_at = None;
                self.request_timetable(false);
            }
            View::Attendance if self.att.is_none() && self.att_error.is_none() => self.request_attendance(),
            _ => {}
        }
    }

    /// Local wall-clock time (or the test override).
    pub fn now(&self) -> NaiveDateTime {
        self.now_override.unwrap_or_else(|| Local::now().naive_local())
    }

    pub fn has_program_meta(&self) -> bool {
        self.ctx.as_ref().is_some_and(SessionContext::has_program_meta)
    }

    fn clear_academics(&mut self) {
        self.tt_cache.clear();
        self.tt_errors.clear();
        self.tt_inflight.clear();
        self.att = None;
        self.att_error = None;
        self.att_loading = false;
        self.att_log = None;
        self.att_log_cache.clear();
        self.att_idx = 0;
    }

    // ───────────────────────────── events ─────────────────────────────

    pub fn on_tick(&mut self) {
        self.spinner_tick = self.spinner_tick.wrapping_add(1);
        if self.toast.as_ref().is_some_and(|t| t.shown_at.elapsed().as_secs() >= TOAST_SECS) {
            self.toast = None;
        }
        while let Ok(ev) = self.rx.try_recv() {
            self.handle_worker_event(ev);
        }
        if self.view == View::Timetable
            && self.screen == Screen::Main
            && self.tt_nav_at.is_none_or(|t| t.elapsed().as_millis() >= TIMETABLE_DEBOUNCE_MS)
        {
            self.request_timetable(false);
        }
    }

    fn handle_worker_event(&mut self, ev: WorkerEvent) {
        match ev {
            WorkerEvent::LoginOk {
                client,
                ctx,
                types,
                passes,
                email,
            } => {
                self.busy = false;
                self.login_error = None;
                if let Some(e) = email {
                    self.email = Input::new(e);
                }
                if self.remember_creds && self.has_password_creds() {
                    let _ = cron::save_credentials(self.base_url.value(), self.email.value(), self.password.value());
                    self.cron_status.has_saved_creds = true;
                }
                let pending = passes.iter().filter(|r| r.needs_parent_approval()).count();
                let msg = if pending > 0 {
                    format!("Signed in as {} · {pending} pending approval.", ctx.student_name)
                } else {
                    format!("Signed in as {} · {} passes loaded.", ctx.student_name, passes.len())
                };
                self.client = Some(client);
                self.ctx = Some(ctx);
                self.clear_academics();
                self.pass_types = types;
                self.set_passes(passes);
                self.screen = Screen::Main;
                self.cookie.reset();
                let base = self.base_url.value().trim().trim_end_matches('/').to_string();
                if !base.is_empty() && base != self.config.base_url {
                    self.config.base_url = base;
                    self.persist_config("portal URL");
                }
                self.set_status(Tone::Success, msg);
                if matches!(self.view, View::Timetable | View::Attendance) {
                    self.switch_view(self.view);
                }
            }
            WorkerEvent::LoginErr(err) => {
                self.busy = false;
                self.screen = Screen::Login;
                if err.contains("HTTP 429") && !self.cookie_mode {
                    self.login_error = Some(format!("{err} Tip: ctrl+k imports a browser session cookie."));
                } else {
                    self.login_error = Some(err.clone());
                }
                self.set_status(Tone::Error, "Sign-in failed.");
            }
            WorkerEvent::PassesLoaded(res) => {
                self.busy = false;
                match res {
                    Ok(passes) => {
                        let n = passes.len();
                        self.set_passes(passes);
                        self.set_status(Tone::Success, format!("Refreshed · {n} passes."));
                    }
                    Err(e) => self.set_status(Tone::Error, format!("Refresh failed: {e}")),
                }
            }
            WorkerEvent::BatchLog { done, total, entry } => {
                self.progress_done = done;
                self.progress_total = total;
                self.run_log.push(entry);
            }
            WorkerEvent::BatchDone {
                created,
                approved,
                skipped,
                failed,
                refreshed_passes,
            } => {
                self.busy = false;
                if let Some(p) = refreshed_passes {
                    self.set_passes(p);
                }
                let summary =
                    format!("Done · {created} created · {approved} approved · {skipped} skipped · {failed} failed");
                self.run_log.push(LogEntry::new(
                    if failed == 0 { LogKind::Success } else { LogKind::Error },
                    summary.clone(),
                ));
                self.set_status(if failed == 0 { Tone::Success } else { Tone::Warn }, summary);
            }
            WorkerEvent::ActionDone {
                entry,
                refreshed_passes,
            } => {
                self.busy = false;
                if let Some(p) = refreshed_passes {
                    self.set_passes(p);
                }
                let tone = if entry.kind == LogKind::Error { Tone::Error } else { Tone::Success };
                self.toast(tone, entry.text.clone());
                self.set_status(tone, entry.text);
            }
            WorkerEvent::CronUpdated { status, entry } => {
                self.busy = false;
                self.cron_status = status;
                self.cron_status.config = self.config.clone();
                let tone = if entry.kind == LogKind::Error { Tone::Error } else { Tone::Success };
                self.toast(tone, entry.text.clone());
                self.set_status(tone, entry.text);
            }
            WorkerEvent::CronDryRunDone(res) => {
                self.busy = false;
                self.show_cron_output = true;
                self.cron_output_is_dry_run = true;
                match res {
                    Ok(lines) => {
                        self.set_status(Tone::Success, "Dry run finished — nothing was submitted.");
                        self.cron_output = lines;
                    }
                    Err(e) => {
                        self.set_status(Tone::Error, "Dry run failed.");
                        self.cron_output = vec![format!("ERROR: {e}")];
                    }
                }
            }
            WorkerEvent::TimetableLoaded { date, result } => {
                self.tt_inflight.remove(&date);
                match result {
                    Ok(day) => {
                        self.tt_errors.remove(&date);
                        self.tt_cache.insert(date, day);
                        if date == self.tt_date {
                            self.tt_autoscroll();
                        }
                    }
                    Err(e) => {
                        if date == self.tt_date && self.view == View::Timetable {
                            self.set_status(Tone::Error, "Couldn't load the timetable.");
                        }
                        self.tt_errors.insert(date, e);
                    }
                }
            }
            WorkerEvent::AttendanceLoaded(res) => {
                self.att_loading = false;
                match res {
                    Ok(summary) => {
                        self.att_error = None;
                        self.att_idx = self.att_idx.min(summary.subjects.len().saturating_sub(1));
                        self.att = Some(summary);
                    }
                    Err(e) => {
                        self.att_error = Some(e);
                        self.set_status(Tone::Error, "Couldn't load attendance.");
                    }
                }
            }
            WorkerEvent::AttendanceLogLoaded { subj_id, result } => {
                let open = self.att_log.as_mut().filter(|l| l.subject.id == subj_id);
                match result {
                    Ok(list) => {
                        self.att_log_cache.insert(subj_id, list);
                        if let Some(log) = open {
                            log.loading = false;
                            log.error = None;
                        }
                    }
                    Err(e) => {
                        if let Some(log) = open {
                            log.loading = false;
                            log.error = Some(e);
                        }
                    }
                }
            }
        }
    }

    pub fn handle_paste(&mut self, text: &str) {
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if let Some(edit) = self.editing.as_mut() {
            insert_str(&mut edit.input, &clean);
            return;
        }
        if self.screen == Screen::Login
            && let Some(input) = self.login_input()
        {
            insert_str(input, clean.trim());
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }
        if self.show_help {
            self.show_help = false;
            return;
        }
        match self.screen {
            Screen::Login => self.handle_login_key(key),
            Screen::Main => self.handle_main_key(key),
        }
    }

    // ───────────────────────────── login ─────────────────────────────

    fn login_input(&mut self) -> Option<&mut Input> {
        match self.login_field {
            LoginField::BaseUrl => Some(&mut self.base_url),
            LoginField::Email => Some(&mut self.email),
            LoginField::Password => Some(&mut self.password),
            LoginField::Cookie => Some(&mut self.cookie),
            LoginField::Remember | LoginField::Submit => None,
        }
    }

    fn move_login_field(&mut self, delta: isize) {
        let fields = LoginField::fields(self.cookie_mode);
        let idx = fields.iter().position(|&f| f == self.login_field).unwrap_or(0) as isize;
        let len = fields.len() as isize;
        self.login_field = fields[(idx + delta).rem_euclid(len) as usize];
    }

    fn handle_login_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if self.busy {
            if key.code == KeyCode::Esc {
                self.should_quit = true;
            }
            return;
        }
        if ctrl && key.code == KeyCode::Char('k') {
            self.cookie_mode = !self.cookie_mode;
            self.login_error = None;
            self.login_field = if self.cookie_mode { LoginField::Cookie } else { LoginField::Email };
            return;
        }
        match key.code {
            KeyCode::Esc => {
                if self.client.is_some() {
                    self.screen = Screen::Main;
                    self.login_error = None;
                } else {
                    self.should_quit = true;
                }
            }
            KeyCode::Tab | KeyCode::Down => self.move_login_field(1),
            KeyCode::BackTab | KeyCode::Up => self.move_login_field(-1),
            KeyCode::Enter => match self.login_field {
                LoginField::Remember => self.remember_creds = !self.remember_creds,
                LoginField::Submit | LoginField::Password | LoginField::Cookie => self.submit_login(),
                _ => self.move_login_field(1),
            },
            KeyCode::Char(' ') if self.login_field == LoginField::Remember => {
                self.remember_creds = !self.remember_creds;
            }
            KeyCode::Char(' ') if self.login_field == LoginField::Submit => self.submit_login(),
            _ => {
                if let Some(input) = self.login_input() {
                    edit_input(input, key);
                }
            }
        }
    }

    fn submit_login(&mut self) {
        if self.cookie_mode {
            self.start_cookie_login();
        } else {
            self.start_login();
        }
    }

    // ───────────────────────────── main ─────────────────────────────

    fn handle_main_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        if let Some(rec) = self.confirm_cancel.clone() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.confirm_cancel = None;
                    self.start_cancel(rec.id);
                }
                _ => {
                    self.confirm_cancel = None;
                    self.set_status(Tone::Info, "Kept the pass.");
                }
            }
            return;
        }

        if self.editing.is_some() {
            self.handle_edit_key(key);
            return;
        }

        if ctrl {
            match key.code {
                KeyCode::Char('l') if !self.busy => {
                    self.screen = Screen::Login;
                    self.login_error = None;
                    self.login_field = if self.cookie_mode { LoginField::Cookie } else { LoginField::Email };
                }
                KeyCode::Char('r') if !self.busy => self.start_refresh(),
                KeyCode::Char('s') if !self.busy => {
                    self.view = View::Run;
                    self.start_batch_apply();
                }
                _ => {}
            }
            return;
        }

        // Esc / ⌫ step back out of the attendance log instead of quitting.
        if self.view == View::Attendance
            && self.att_log.is_some()
            && matches!(key.code, KeyCode::Esc | KeyCode::Backspace)
        {
            self.att_log = None;
            return;
        }

        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                return;
            }
            KeyCode::Char('?') => {
                self.show_help = true;
                return;
            }
            KeyCode::Tab => {
                self.switch_view(self.view.next());
                return;
            }
            KeyCode::BackTab => {
                self.switch_view(self.view.prev());
                return;
            }
            KeyCode::F(n) if View::from_number(n as usize).is_some() => {
                if let Some(v) = View::from_number(n as usize) {
                    self.switch_view(v);
                }
                return;
            }
            KeyCode::Char(c @ '1'..='9') if View::from_number(c as usize - '0' as usize).is_some() => {
                if let Some(v) = View::from_number(c as usize - '0' as usize) {
                    self.switch_view(v);
                }
                return;
            }
            _ => {}
        }

        // Read-only views keep working while a pass action runs in the background.
        match self.view {
            View::Timetable => return self.handle_timetable_key(key),
            View::Attendance => return self.handle_attendance_key(key),
            _ => {}
        }
        if self.busy {
            return;
        }
        match self.view {
            View::Run => self.handle_run_key(key),
            View::Passes => self.handle_passes_key(key),
            View::Defaults => self.handle_defaults_key(key),
            View::Timetable | View::Attendance => {}
        }
    }

    // ───────────────────────────── timetable ─────────────────────────────

    fn handle_timetable_key(&mut self, key: KeyEvent) {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Left | KeyCode::Char('h') => self.tt_step(if shift { -7 } else { -1 }),
            KeyCode::Right | KeyCode::Char('l') => self.tt_step(if shift { 7 } else { 1 }),
            KeyCode::Char('[') | KeyCode::PageUp => self.tt_step(-7),
            KeyCode::Char(']') | KeyCode::PageDown => self.tt_step(7),
            KeyCode::Char('t') => {
                let today = self.now().date();
                if self.tt_date != today {
                    self.tt_date = today;
                    self.tt_nav_at = None;
                    self.tt_autoscroll();
                    self.request_timetable(false);
                }
            }
            KeyCode::Char('r') => self.request_timetable(true),
            KeyCode::Down | KeyCode::Char('j') => {
                let len = self.tt_cache.get(&self.tt_date).map_or(0, |d| d.periods.len());
                let max = len.saturating_sub(self.tt_capacity.get().max(1));
                self.tt_scroll = (self.tt_scroll + 1).min(max);
            }
            KeyCode::Up | KeyCode::Char('k') => self.tt_scroll = self.tt_scroll.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => self.tt_scroll = 0,
            _ => {}
        }
    }

    fn tt_step(&mut self, days: i64) {
        self.tt_date += Duration::days(days);
        self.tt_nav_at = Some(Instant::now());
        self.tt_autoscroll();
    }

    /// Scrolls today's schedule so the running/next class is in view; other days start at the top.
    fn tt_autoscroll(&mut self) {
        self.tt_scroll = 0;
        if self.tt_date != self.now().date() {
            return;
        }
        if let Some(day) = self.tt_cache.get(&self.tt_date)
            && let Some(Highlight::Now(i) | Highlight::Next(i)) = day.highlight(self.now().time())
        {
            let cap = self.tt_capacity.get().max(1);
            if i >= cap {
                self.tt_scroll = (i + 1).saturating_sub(cap).min(day.periods.len().saturating_sub(cap));
            }
        }
    }

    /// The running/next class when viewing today.
    pub fn tt_highlight(&self) -> Option<Highlight> {
        if self.tt_date != self.now().date() {
            return None;
        }
        self.tt_cache.get(&self.tt_date)?.highlight(self.now().time())
    }

    /// Load state of the selected day.
    pub fn timetable_state(&self) -> Fetch<'_, DayTimetable> {
        if let Some(day) = self.tt_cache.get(&self.tt_date) {
            return Fetch::Ready(day);
        }
        if self.ctx.is_none() {
            return Fetch::NotSignedIn;
        }
        if !self.has_program_meta() {
            return Fetch::NeedsResignIn;
        }
        match self.tt_errors.get(&self.tt_date) {
            Some(e) => Fetch::Failed(e),
            None => Fetch::Loading,
        }
    }

    /// Fetches the selected day unless it's cached, loading or failed (`force` refetches).
    pub fn request_timetable(&mut self, force: bool) {
        let date = self.tt_date;
        if self.tt_inflight.contains(&date) {
            return;
        }
        if !force && (self.tt_cache.contains_key(&date) || self.tt_errors.contains_key(&date)) {
            return;
        }
        let (Some(client), Some(ctx)) = (self.client.clone(), self.ctx.clone()) else {
            return;
        };
        if !ctx.has_program_meta() {
            return;
        }
        if force {
            self.tt_errors.remove(&date);
            self.set_status(Tone::Info, format!("Refreshing {}…", date.format("%a %d %b")));
        }
        self.tt_inflight.insert(date);
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(WorkerEvent::TimetableLoaded {
                date,
                result: client.get_timetable(&ctx, date),
            });
        });
    }

    // ───────────────────────────── attendance ─────────────────────────────

    fn handle_attendance_key(&mut self, key: KeyEvent) {
        if self.att_log.is_some() {
            self.handle_attendance_log_key(key);
            return;
        }
        let len = self.att.as_ref().map_or(0, |a| a.subjects.len());
        match key.code {
            KeyCode::Down | KeyCode::Char('j') if len > 0 => self.att_idx = (self.att_idx + 1).min(len - 1),
            KeyCode::Up | KeyCode::Char('k') => self.att_idx = self.att_idx.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => self.att_idx = 0,
            KeyCode::End | KeyCode::Char('G') => self.att_idx = len.saturating_sub(1),
            KeyCode::Char('r') => {
                self.att_log_cache.clear();
                self.request_attendance();
            }
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.open_attendance_log(),
            _ => {}
        }
    }

    fn handle_attendance_log_key(&mut self, key: KeyEvent) {
        let visible = self.visible_log().len();
        let Some(log) = self.att_log.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Left | KeyCode::Char('h') => self.att_log = None,
            KeyCode::Char('f') | KeyCode::Tab => {
                log.filter = log.filter.next();
                log.scroll = 0;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let max = visible.saturating_sub(self.att_log_capacity.get().max(1));
                log.scroll = (log.scroll + 1).min(max);
            }
            KeyCode::Up | KeyCode::Char('k') => log.scroll = log.scroll.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => log.scroll = 0,
            KeyCode::Char('r') => {
                let id = log.subject.id.clone();
                self.att_log_cache.remove(&id);
                self.request_attendance_log();
            }
            _ => {}
        }
    }

    /// Load state of the attendance summary.
    pub fn attendance_state(&self) -> Fetch<'_, AttendanceSummary> {
        // Stale data stays on screen while a refresh runs.
        if let Some(a) = &self.att {
            return Fetch::Ready(a);
        }
        if self.ctx.is_none() {
            return Fetch::NotSignedIn;
        }
        if !self.has_program_meta() {
            return Fetch::NeedsResignIn;
        }
        match (&self.att_error, self.att_loading) {
            (Some(e), false) => Fetch::Failed(e),
            _ => Fetch::Loading,
        }
    }

    pub fn request_attendance(&mut self) {
        if self.att_loading {
            return;
        }
        let (Some(client), Some(ctx)) = (self.client.clone(), self.ctx.clone()) else {
            return;
        };
        if !ctx.has_program_meta() {
            return;
        }
        self.att_loading = true;
        self.att_error = None;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(WorkerEvent::AttendanceLoaded(client.get_attendance(&ctx)));
        });
    }

    fn open_attendance_log(&mut self) {
        let Some(subject) = self.att.as_ref().and_then(|a| a.subjects.get(self.att_idx)).cloned() else {
            return;
        };
        if subject.id.is_empty() {
            self.set_status(Tone::Warn, format!("No subject id for {} — can't open its log.", subject.label()));
            return;
        }
        self.att_log = Some(AttendanceLogView {
            subject,
            filter: LogFilter::default(),
            scroll: 0,
            loading: false,
            error: None,
        });
        self.request_attendance_log();
    }

    fn request_attendance_log(&mut self) {
        let Some(log) = self.att_log.as_mut() else {
            return;
        };
        let id = log.subject.id.clone();
        if self.att_log_cache.contains_key(&id) || log.loading {
            return;
        }
        let (Some(client), Some(ctx)) = (self.client.clone(), self.ctx.clone()) else {
            return;
        };
        log.loading = true;
        log.error = None;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = client.get_attendance_log(&ctx, &id);
            let _ = tx.send(WorkerEvent::AttendanceLogLoaded { subj_id: id, result });
        });
    }

    /// The open log's entries after the filter.
    pub fn visible_log(&self) -> Vec<&AttendanceLogEntry> {
        let Some(log) = &self.att_log else {
            return Vec::new();
        };
        self.att_log_cache
            .get(&log.subject.id)
            .map(|list| list.iter().filter(|e| log.filter.keeps(e)).collect())
            .unwrap_or_default()
    }

    /// All cached entries for the open log (unfiltered).
    pub fn open_log_entries(&self) -> Option<&Vec<AttendanceLogEntry>> {
        self.att_log_cache.get(&self.att_log.as_ref()?.subject.id)
    }

    fn handle_run_key(&mut self, key: KeyEvent) {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let idx = RunField::ALL.iter().position(|&f| f == self.run_field).unwrap_or(0);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.run_field = RunField::ALL[idx.saturating_sub(1)],
            KeyCode::Down | KeyCode::Char('j') => self.run_field = RunField::ALL[(idx + 1).min(2)],
            KeyCode::Left => self.step_date(if shift { -7 } else { -1 }),
            KeyCode::Right => self.step_date(if shift { 7 } else { 1 }),
            KeyCode::PageUp => self.step_date(-7),
            KeyCode::PageDown => self.step_date(7),
            KeyCode::Enter | KeyCode::Char('r') => self.start_batch_apply(),
            KeyCode::Char('e') | KeyCode::Backspace => {
                let (target, raw) = match self.run_field {
                    RunField::Start => (EditTarget::StartDate, self.start_date.clone()),
                    RunField::End | RunField::Run => {
                        self.run_field = RunField::End;
                        (EditTarget::EndDate, self.end_date.clone())
                    }
                };
                let value = parse_flexible_date(&raw)
                    .map(|d| d.format("%-d %b %Y").to_string())
                    .unwrap_or(raw);
                let mut input = Input::new(value);
                if key.code == KeyCode::Backspace {
                    input.handle(InputRequest::DeletePrevChar);
                }
                self.editing = Some(Editing { target, input });
            }
            KeyCode::Char('d') => {
                self.reset_dates();
                self.show_run_log = false;
                self.set_status(Tone::Info, "Dates reset to your defaults.");
            }
            KeyCode::Char('l') if !self.run_log.is_empty() => self.show_run_log = !self.show_run_log,
            _ => {}
        }
    }

    fn step_date(&mut self, delta: i64) {
        let field = match self.run_field {
            RunField::Run => {
                self.run_field = RunField::End;
                RunField::End
            }
            f => f,
        };
        let (Ok(start), Ok(end)) = (parse_flexible_date(&self.start_date), parse_flexible_date(&self.end_date)) else {
            self.set_status(Tone::Error, "Fix the date first (e.g. 17 Dec 2026) or press d to reset.");
            return;
        };
        let (mut start, mut end) = (start, end);
        if field == RunField::Start {
            start += Duration::days(delta);
            if start > end {
                end = start;
            }
        } else {
            end += Duration::days(delta);
            if end < start {
                start = end;
            }
        }
        self.start_date = start.format(DATE_FMT).to_string();
        self.end_date = end.format(DATE_FMT).to_string();
        self.dates_touched = true;
        self.show_run_log = false;
    }

    fn handle_passes_key(&mut self, key: KeyEvent) {
        let len = self.passes.len();
        match key.code {
            KeyCode::Down | KeyCode::Char('j') if len > 0 => self.pass_idx = (self.pass_idx + 1).min(len - 1),
            KeyCode::Up | KeyCode::Char('k') => self.pass_idx = self.pass_idx.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => self.pass_idx = 0,
            KeyCode::End | KeyCode::Char('G') => self.pass_idx = len.saturating_sub(1),
            KeyCode::Char('r') => self.start_refresh(),
            KeyCode::Char('a') => {
                if let Some(rec) = self.passes.get(self.pass_idx).cloned()
                    && rec.needs_parent_approval()
                {
                    self.start_approve_single(rec);
                } else {
                    self.start_approve_all_pending();
                }
            }
            KeyCode::Char('A') => self.start_approve_all_pending(),
            KeyCode::Char('c') => {
                if let Some(rec) = self.passes.get(self.pass_idx).cloned()
                    && rec.is_active()
                    && !rec.id.is_empty()
                {
                    self.set_status(Tone::Warn, format!("Cancel the pass for {}?  y cancel · any key keeps it", pass_date_label(&rec)));
                    self.confirm_cancel = Some(rec);
                } else {
                    self.set_status(Tone::Info, "That pass is not active.");
                }
            }
            _ => {}
        }
    }

    fn handle_defaults_key(&mut self, key: KeyEvent) {
        let fields: Vec<DefaultsField> = DefaultsField::all().collect();
        let idx = fields.iter().position(|&f| f == self.defaults_field).unwrap_or(0);
        if self.defaults_field.is_time() && self.handle_time_key(key) {
            return;
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.defaults_field = fields[idx.saturating_sub(1)],
            KeyCode::Down | KeyCode::Char('j') => self.defaults_field = fields[(idx + 1).min(fields.len() - 1)],
            KeyCode::Left => self.adjust_default(-1),
            KeyCode::Right => self.adjust_default(1),
            KeyCode::Enter | KeyCode::Char(' ') => self.activate_default(),
            KeyCode::Char('x') => self.start_cron_dry_run(),
            KeyCode::Char('l') => self.toggle_cron_log(),
            KeyCode::Char('t') => self.toggle_cron(),
            _ => {}
        }
    }

    /// Time stepper keys. Returns whether the key was used.
    fn handle_time_key(&mut self, key: KeyEvent) -> bool {
        use config::{set_meridiem, shift_time, step_time};
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let change: Box<dyn Fn(NaiveTime) -> NaiveTime> = match key.code {
            KeyCode::Left => Box::new(move |t| step_time(t, if shift { 15 } else { 30 }, -1)),
            KeyCode::Right => Box::new(move |t| step_time(t, if shift { 15 } else { 30 }, 1)),
            KeyCode::Char('[') => Box::new(|t| step_time(t, 15, -1)),
            KeyCode::Char(']') => Box::new(|t| step_time(t, 15, 1)),
            KeyCode::Char('h' | '+' | '=') => Box::new(|t| shift_time(t, 60)),
            KeyCode::Char('H' | '-' | '_') => Box::new(|t| shift_time(t, -60)),
            KeyCode::Char('a' | 'A') => Box::new(|t| set_meridiem(t, Some(false))),
            KeyCode::Char('p' | 'P') => Box::new(|t| set_meridiem(t, Some(true))),
            KeyCode::Char(' ') | KeyCode::Enter => Box::new(|t| set_meridiem(t, None)),
            _ => return false,
        };
        self.adjust_time(self.defaults_field, change);
        true
    }

    /// Applies `change` to From/To time and saves `config.json` straight away.
    pub fn adjust_time(&mut self, field: DefaultsField, change: impl Fn(NaiveTime) -> NaiveTime) {
        let fallback = Config::default();
        let (current, default) = match field {
            DefaultsField::FromTime => (&self.config.from_time, &fallback.from_time),
            DefaultsField::ToTime => (&self.config.to_time, &fallback.to_time),
            _ => return,
        };
        let t = parse_flexible_time(current)
            .or_else(|_| parse_flexible_time(default))
            .unwrap_or(NaiveTime::MIN);
        let value = config::format_time(change(t));
        if field == DefaultsField::FromTime {
            self.config.from_time = value.clone();
            self.persist_config(&format!("from time · {value}"));
        } else {
            self.config.to_time = value.clone();
            self.persist_config(&format!("to time · {value}"));
        }
    }

    fn activate_default(&mut self) {
        let f = self.defaults_field;
        if f.is_text() {
            let value = match f {
                DefaultsField::RangeDays => self.config.default_range_days.to_string(),
                DefaultsField::Reason => self.config.reason.clone(),
                DefaultsField::MinAttendance => self.config.min_attendance_pct.to_string(),
                _ => String::new(),
            };
            self.editing = Some(Editing {
                target: EditTarget::Setting(f),
                input: Input::new(value),
            });
            return;
        }
        match f {
            DefaultsField::Cron => self.toggle_cron(),
            DefaultsField::DryRun => self.start_cron_dry_run(),
            DefaultsField::CronLog => self.toggle_cron_log(),
            _ => self.adjust_default(1),
        }
    }

    fn toggle_cron_log(&mut self) {
        if self.show_cron_output && self.cron_output_is_dry_run {
            self.cron_output_is_dry_run = false;
        } else {
            self.show_cron_output = !self.show_cron_output;
            self.cron_output_is_dry_run = false;
        }
        if self.show_cron_output && cfg!(not(test)) {
            self.cron_status.log_tail = cron::read_log_tail(20);
        }
    }

    fn adjust_default(&mut self, delta: i64) {
        match self.defaults_field {
            DefaultsField::PassType => {
                if self.pass_types.is_empty() {
                    self.set_status(Tone::Info, "Sign in to choose from your account's pass types.");
                    return;
                }
                let len = self.pass_types.len() as i64;
                let cur = self
                    .pass_types
                    .iter()
                    .position(|t| t.pass_cd.eq_ignore_ascii_case(&self.config.pass_cd))
                    .unwrap_or(0) as i64;
                let t = &self.pass_types[(cur + delta).rem_euclid(len) as usize];
                self.config.pass_cd = t.pass_cd.clone();
                self.config.pass_name = t.display_name().to_string();
                self.persist_config("pass type");
            }
            DefaultsField::RangeDays => {
                self.config.default_range_days = (self.config.default_range_days + delta).clamp(0, MAX_RANGE_DAYS);
                if !self.dates_touched {
                    self.reset_dates();
                }
                self.persist_config("default range");
            }
            DefaultsField::MinAttendance => {
                let next = (i64::from(self.config.min_attendance_pct) + delta).clamp(1, 100) as u8;
                self.config.min_attendance_pct = next;
                self.persist_config(&format!("min attendance · {next}%"));
            }
            DefaultsField::DayFilter => {
                self.config.day_filter = if delta >= 0 {
                    self.config.day_filter.next()
                } else {
                    self.config.day_filter.prev()
                };
                self.persist_config("day filter");
            }
            DefaultsField::Mode => {
                self.config.apply_mode = self.config.apply_mode.toggle();
                self.persist_config("mode");
            }
            DefaultsField::AutoApprove => {
                self.config.auto_approve = !self.config.auto_approve;
                self.persist_config("auto-approve");
            }
            DefaultsField::SkipExisting => {
                self.config.skip_existing = !self.config.skip_existing;
                self.persist_config("skip duplicates");
            }
            DefaultsField::FromTime => self.adjust_time(DefaultsField::FromTime, |t| config::step_time(t, 30, delta)),
            DefaultsField::ToTime => self.adjust_time(DefaultsField::ToTime, |t| config::step_time(t, 30, delta)),
            DefaultsField::Reason => self.activate_default(),
            DefaultsField::Cron | DefaultsField::DryRun | DefaultsField::CronLog => {}
        }
    }

    fn handle_edit_key(&mut self, key: KeyEvent) {
        let Some(edit) = self.editing.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc => {
                self.editing = None;
                self.set_status(Tone::Info, "Edit cancelled.");
            }
            KeyCode::Enter | KeyCode::Tab => self.commit_edit(),
            _ => edit_input(&mut edit.input, key),
        }
    }

    fn commit_edit(&mut self) {
        let Some(edit) = self.editing.clone() else {
            return;
        };
        let value = edit.input.value().trim().to_string();
        let result: Result<(), String> = match edit.target {
            EditTarget::StartDate | EditTarget::EndDate => parse_flexible_date(&value).map(|d| {
                let s = d.format(DATE_FMT).to_string();
                if edit.target == EditTarget::StartDate {
                    self.start_date = s;
                    if parse_flexible_date(&self.end_date).is_ok_and(|end| end < d) {
                        self.end_date = self.start_date.clone();
                    }
                } else {
                    self.end_date = s;
                    if parse_flexible_date(&self.start_date).is_ok_and(|start| start > d) {
                        self.start_date = self.end_date.clone();
                    }
                }
                self.dates_touched = true;
                self.show_run_log = false;
                self.set_status(Tone::Info, "Dates updated.");
            }),
            EditTarget::Setting(DefaultsField::RangeDays) => match value.parse::<i64>() {
                Ok(n) if (0..=MAX_RANGE_DAYS).contains(&n) => {
                    self.config.default_range_days = n;
                    if !self.dates_touched {
                        self.reset_dates();
                    }
                    self.persist_config("default range");
                    Ok(())
                }
                _ => Err(format!("Enter a number of days between 0 and {MAX_RANGE_DAYS}.")),
            },
            EditTarget::Setting(DefaultsField::MinAttendance) => match value.trim_end_matches('%').parse::<u8>() {
                Ok(n) if (1..=100).contains(&n) => {
                    self.config.min_attendance_pct = n;
                    self.persist_config(&format!("min attendance · {n}%"));
                    Ok(())
                }
                _ => Err("Enter a percentage between 1 and 100.".to_string()),
            },
            EditTarget::Setting(DefaultsField::Reason) => {
                if value.is_empty() {
                    Err("Reason cannot be empty.".to_string())
                } else {
                    self.config.reason = value;
                    self.persist_config("reason");
                    Ok(())
                }
            }
            EditTarget::Setting(_) => Ok(()),
        };
        match result {
            Ok(()) => self.editing = None,
            Err(e) => self.set_status(Tone::Error, e),
        }
    }

    // ───────────────────────────── workers ─────────────────────────────

    pub fn start_login(&mut self) {
        if self.busy {
            return;
        }
        let base_url = self.base_url.value().trim().to_string();
        let email = self.email.value().trim().to_string();
        let password = self.password.value().to_string();
        if base_url.is_empty() || email.is_empty() || password.is_empty() {
            self.login_error = Some("Portal URL, email and password are all required.".to_string());
            return;
        }
        self.busy = true;
        self.login_error = None;
        self.set_status(Tone::Info, "Signing in…");
        let tx = self.tx.clone();
        thread::spawn(move || {
            let ev = match login_or_restore(&base_url, &email, &password) {
                Ok((client, ctx, types, passes, _)) => WorkerEvent::LoginOk {
                    client,
                    ctx,
                    types,
                    passes,
                    email: None,
                },
                Err(err) => WorkerEvent::LoginErr(err),
            };
            let _ = tx.send(ev);
        });
    }

    /// Reconnect from the cached `session.json` without calling `/login/validate`.
    pub fn start_session_restore(&mut self) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.set_status(Tone::Info, "Restoring saved session…");
        let base_url = self.base_url.value().trim().to_string();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let ev = match api::restore_saved_session(Some(&base_url)) {
                Ok((client, ctx, types, passes, email)) => WorkerEvent::LoginOk {
                    client,
                    ctx,
                    types,
                    passes,
                    email: Some(email),
                },
                Err(e) => WorkerEvent::LoginErr(format!("Saved session could not be restored — please sign in. ({e})")),
            };
            let _ = tx.send(ev);
        });
    }

    pub fn start_cookie_login(&mut self) {
        if self.busy {
            return;
        }
        if let Err(e) = api::parse_cookie_input(self.cookie.value()) {
            self.login_error = Some(e);
            return;
        }
        self.busy = true;
        self.login_error = None;
        self.set_status(Tone::Info, "Importing session cookie…");
        let cookie = self.cookie.value().to_string();
        let base_url = self.base_url.value().trim().to_string();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let ev = match api::import_session_cookie(&cookie)
                .and_then(|_| api::restore_saved_session(Some(&base_url)))
            {
                Ok((client, ctx, types, passes, email)) => WorkerEvent::LoginOk {
                    client,
                    ctx,
                    types,
                    passes,
                    email: Some(email),
                },
                Err(e) => WorkerEvent::LoginErr(e),
            };
            let _ = tx.send(ev);
        });
    }

    pub fn start_refresh(&mut self) {
        let (Some(client), Some(ctx)) = (self.client.clone(), self.ctx.clone()) else {
            return;
        };
        self.busy = true;
        self.set_status(Tone::Info, "Refreshing passes…");
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(WorkerEvent::PassesLoaded(client.list_gatepasses(&ctx.stu_id)));
        });
    }

    pub fn start_batch_apply(&mut self) {
        if self.busy {
            return;
        }
        let (Some(client), Some(ctx)) = (self.client.clone(), self.ctx.clone()) else {
            self.set_status(Tone::Warn, "Not signed in — press ctrl+l.");
            return;
        };
        if let Err(e) = self.config.validate() {
            self.set_status(Tone::Error, format!("{e} (fix it in Defaults)"));
            return;
        }
        let plan = match self.planned_passes() {
            Ok(p) if !p.is_empty() => p,
            Ok(_) => {
                self.set_status(Tone::Warn, "No dates match this range and day filter.");
                return;
            }
            Err(e) => {
                self.set_status(Tone::Error, e);
                return;
            }
        };
        let (pass_cd, pass_name) = self.effective_pass_type();
        let reason = self.config.reason.trim().to_string();
        let skip_existing = self.config.skip_existing;
        let auto_approve = self.config.auto_approve && ctx.user_type == "parent";
        let total = plan.len();

        self.busy = true;
        self.show_run_log = true;
        self.progress_done = 0;
        self.progress_total = total;
        self.run_log = vec![LogEntry::new(
            LogKind::Info,
            format!("{total} date(s) · {pass_name}{}", if auto_approve { " · auto-approve" } else { "" }),
        )];
        self.set_status(Tone::Info, format!("Running {total} date(s)…"));

        let tx = self.tx.clone();
        thread::spawn(move || {
            run_batch(client, ctx, plan, pass_cd, reason, skip_existing, auto_approve, tx);
        });
    }

    fn start_approve_single(&mut self, rec: GatepassRecord) {
        let (Some(client), Some(ctx)) = (self.client.clone(), self.ctx.clone()) else {
            return;
        };
        if ctx.user_type != "parent" {
            self.set_status(Tone::Warn, "Approving needs a parent login.");
            return;
        }
        self.busy = true;
        let label = pass_date_label(&rec);
        self.set_status(Tone::Info, format!("Approving {label}…"));
        let tx = self.tx.clone();
        thread::spawn(move || {
            let entry = match client.approve_gatepass(&ctx, &rec.id) {
                Ok(_) => LogEntry::new(LogKind::Success, format!("Approved {label}.")),
                Err(e) => LogEntry::new(LogKind::Error, format!("Approve failed for {label}: {e}")),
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
            self.set_status(Tone::Warn, "Approving needs a parent login.");
            return;
        }
        let pending: Vec<GatepassRecord> =
            self.passes.iter().filter(|r| r.needs_parent_approval()).cloned().collect();
        if pending.is_empty() {
            self.set_status(Tone::Info, "Nothing is waiting for approval.");
            return;
        }
        let count = pending.len();
        self.busy = true;
        self.set_status(Tone::Info, format!("Approving {count} pending pass(es)…"));
        let tx = self.tx.clone();
        thread::spawn(move || {
            let (mut ok, mut failed) = (0usize, 0usize);
            for (i, rec) in pending.iter().enumerate() {
                if i > 0 {
                    thread::sleep(std::time::Duration::from_millis(350));
                }
                match client.approve_gatepass(&ctx, &rec.id) {
                    Ok(_) => ok += 1,
                    Err(_) => failed += 1,
                }
            }
            let entry = if failed == 0 {
                LogEntry::new(LogKind::Success, format!("Approved {ok} pending pass(es)."))
            } else {
                LogEntry::new(LogKind::Error, format!("Approved {ok}, {failed} failed."))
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
        self.set_status(Tone::Info, "Cancelling…");
        let tx = self.tx.clone();
        thread::spawn(move || {
            let entry = match client.cancel_gatepass(&gatepass_id) {
                Ok(()) => LogEntry::new(LogKind::Success, "Pass cancelled."),
                Err(e) => LogEntry::new(LogKind::Error, format!("Cancel failed: {e}")),
            };
            let refreshed = client.list_gatepasses(&ctx.stu_id).ok();
            let _ = tx.send(WorkerEvent::ActionDone {
                entry,
                refreshed_passes: refreshed,
            });
        });
    }

    pub fn toggle_cron(&mut self) {
        if self.busy {
            return;
        }
        let enabling = !self.cron_status.enabled;
        let have_password = self.has_password_creds();
        if enabling && !have_password && !self.cron_status.has_saved_creds {
            self.set_status(
                Tone::Warn,
                "Weekly run needs saved credentials — sign in with email & password (Remember on) first.",
            );
            return;
        }
        let cfg = self.config.clone();
        let email = self.email.value().to_string();
        let password = self.password.value().to_string();
        let tx = self.tx.clone();
        self.busy = true;
        self.set_status(
            Tone::Info,
            if enabling { "Enabling weekly auto-run…" } else { "Disabling weekly auto-run…" },
        );
        thread::spawn(move || {
            let res = if enabling {
                let creds = (!email.trim().is_empty() && !password.is_empty()).then_some((email.as_str(), password.as_str()));
                cron::enable_cron(&cfg, creds)
                    .map(|st| (st, LogEntry::new(LogKind::Success, "Weekly auto-run ON · every Thu 2:00 PM IST.")))
            } else {
                cron::disable_cron().map(|st| (st, LogEntry::new(LogKind::Skipped, "Weekly auto-run OFF.")))
            };
            let ev = match res {
                Ok((status, entry)) => WorkerEvent::CronUpdated { status, entry },
                Err(e) => WorkerEvent::CronUpdated {
                    status: cron::get_status(),
                    entry: LogEntry::new(LogKind::Error, format!("Cron update failed: {e}")),
                },
            };
            let _ = tx.send(ev);
        });
    }

    fn start_cron_dry_run(&mut self) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.set_status(Tone::Info, "Dry-running next weekly batch…");
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(WorkerEvent::CronDryRunDone(cron::run_weekly_batch(true)));
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn run_batch(
    client: CamuClient,
    ctx: SessionContext,
    plan: Vec<PlannedPass>,
    pass_cd: String,
    reason: String,
    skip_existing: bool,
    auto_approve: bool,
    tx: Sender<WorkerEvent>,
) {
    let total = plan.len();
    let (mut created, mut approved, mut skipped, mut failed) = (0usize, 0usize, 0usize, 0usize);
    let log = |done: usize, kind: LogKind, text: String| {
        let _ = tx.send(WorkerEvent::BatchLog {
            done,
            total,
            entry: LogEntry::new(kind, text),
        });
    };

    let mut existing_ids: HashSet<String> = client
        .list_gatepasses(&ctx.stu_id)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| !r.id.is_empty())
        .map(|r| r.id)
        .collect();

    for (idx, item) in plan.iter().enumerate() {
        if idx > 0 {
            thread::sleep(std::time::Duration::from_millis(350));
        }
        let done = idx + 1;
        let day = item.date.format("%a %d %b").to_string();

        match item.action(auto_approve, skip_existing) {
            PlanAction::Approve => {
                let id = item.pending_approval_id.clone().unwrap_or_default();
                match client.approve_gatepass(&ctx, &id) {
                    Ok(_) => {
                        approved += 1;
                        log(done, LogKind::Success, format!("{day} · approved pending pass"));
                    }
                    Err(e) => {
                        failed += 1;
                        log(done, LogKind::Error, format!("{day} · approve failed: {e}"));
                    }
                }
                continue;
            }
            PlanAction::Done => {
                skipped += 1;
                log(done, LogKind::Skipped, format!("{day} · already has a pass"));
                continue;
            }
            PlanAction::Create | PlanAction::Duplicate => {}
        }

        let payload = build_payload(&ctx, &pass_cd, item.frdt_iso.clone(), item.todt_iso.clone(), &reason);
        let crt_data = match client.create_gatepass(&payload) {
            Ok(d) => d,
            Err(e) => {
                failed += 1;
                log(done, LogKind::Error, format!("{day} · {e}"));
                continue;
            }
        };
        created += 1;
        if !auto_approve {
            log(done, LogKind::Success, format!("{day} · created (pending approval)"));
            continue;
        }
        match client.list_gatepasses(&ctx.stu_id) {
            Ok(after) => {
                let new_id =
                    find_new_gatepass_id(&crt_data, &after, &existing_ids, &item.frdt_iso, &item.todt_iso, &reason);
                existing_ids.extend(after.into_iter().filter(|r| !r.id.is_empty()).map(|r| r.id));
                match new_id {
                    Some(id) => match client.approve_gatepass(&ctx, &id) {
                        Ok(_) => {
                            approved += 1;
                            log(done, LogKind::Success, format!("{day} · created & approved"));
                        }
                        Err(e) => {
                            failed += 1;
                            log(done, LogKind::Error, format!("{day} · created, approve failed: {e}"));
                        }
                    },
                    None => {
                        failed += 1;
                        log(done, LogKind::Error, format!("{day} · created, but couldn't find it to approve"));
                    }
                }
            }
            Err(e) => {
                failed += 1;
                log(done, LogKind::Error, format!("{day} · created, list failed: {e}"));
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
}

/// "Sat 19 Dec" from a record's `frdt`, falling back to the raw prefix.
pub fn pass_date_label(rec: &GatepassRecord) -> String {
    rec.start_date_prefix()
        .and_then(|d| NaiveDate::parse_from_str(d, DATE_FMT).ok())
        .map(|d| d.format("%a %d %b").to_string())
        .unwrap_or_else(|| rec.frdt.chars().take(10).collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::DayFilter;
    use crossterm::event::KeyEventKind;
    use serde_json::json;

    pub fn thu() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 17).unwrap()
    }

    pub fn offline_status() -> CronStatus {
        CronStatus {
            enabled: false,
            crontab_line: None,
            config: Config::default(),
            has_saved_creds: false,
            log_tail: Vec::new(),
        }
    }

    pub fn test_app_with(config: Config) -> (App, PathBuf) {
        let dir = crate::config::tests::temp_dir("app");
        let app = App::from_init(
            AppInit {
                cron_status: offline_status(),
                base_url: config.base_url.clone(),
                config,
                config_dir: Some(dir.clone()),
                email: String::new(),
                password: String::new(),
                force_login: true,
                has_cached_session: false,
                today: thu(),
            },
            false,
        );
        (app, dir)
    }

    pub fn test_app() -> (App, PathBuf) {
        test_app_with(Config::default())
    }

    pub fn record(id: &str, frdt: &str, status: &str, prnt_ap: &str) -> GatepassRecord {
        serde_json::from_value(json!({
            "_id": id,
            "isGatepass": true,
            "frdt": frdt,
            "todt": frdt.replace("T01:00", "T23:00"),
            "rson": "outing",
            "status": status,
            "prntAp": prnt_ap,
            "passTyNme": "Week End Gate Pass",
            "isPrtA": true,
            "isWdnA": false
        }))
        .unwrap()
    }

    pub fn signed_in(app: &mut App) {
        app.ctx = Some(SessionContext {
            stu_id: "S1".into(),
            in_id: "I1".into(),
            user_id: "P1".into(),
            student_name: "Jane Doe".into(),
            user_type: "parent".into(),
            tz_offset: 330,
            hstle_req: "true".into(),
            pr_id: "PR1".into(),
            cr_id: "CR1".into(),
            ac_yr: "2026".into(),
            dept_id: "D1".into(),
            sem_id: "SEM5".into(),
            sec_id: "SECA".into(),
            cm_prog_id: "CMP1".into(),
            ..SessionContext::default()
        });
        app.screen = Screen::Main;
        app.now_override = thu().and_hms_opt(9, 20, 0);
    }

    pub fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Press));
    }

    pub fn press_mod(app: &mut App, code: KeyCode, m: KeyModifiers) {
        app.handle_key(KeyEvent::new_with_kind(code, m, KeyEventKind::Press));
    }

    fn type_str(app: &mut App, s: &str) {
        for c in s.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    #[test]
    fn default_dates_come_from_config() {
        let (app, _) = test_app_with(Config { default_range_days: 3, ..Config::default() });
        assert_eq!(app.start_date, "2026-12-17");
        assert_eq!(app.end_date, "2026-12-20");
        let (app, _) = test_app();
        assert_eq!(app.end_date, "2026-12-24");
    }

    #[test]
    fn weekend_filter_plan() {
        let cfg = Config { day_filter: DayFilter::WeekendsOnly, ..Config::default() };
        let plan = build_plan(&cfg, "2026-12-18", "2026-12-21", &[]).unwrap();
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].date, NaiveDate::from_ymd_opt(2026, 12, 19).unwrap());
        assert_eq!(plan[1].date, NaiveDate::from_ymd_opt(2026, 12, 20).unwrap());
        assert_eq!(plan[0].frdt_iso, "2026-12-19T01:00:00Z");
        assert_eq!(plan[0].todt_iso, "2026-12-19T23:00:00Z");
    }

    #[test]
    fn single_span_plan() {
        let cfg = Config { apply_mode: ApplyMode::SingleSpan, ..Config::default() };
        let plan = build_plan(&cfg, "2026-12-19", "2026-12-21", &[]).unwrap();
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].frdt_iso, "2026-12-19T01:00:00Z");
        assert_eq!(plan[0].todt_iso, "2026-12-21T23:00:00Z");
        assert_eq!(plan[0].end_date, NaiveDate::from_ymd_opt(2026, 12, 21).unwrap());
    }

    #[test]
    fn plan_rejects_bad_input() {
        let cfg = Config::default();
        assert!(build_plan(&cfg, "2026-12-20", "2026-12-19", &[]).is_err());
        assert!(build_plan(&cfg, "garbage", "2026-12-19", &[]).is_err());
        assert!(build_plan(&cfg, "2026-01-01", "2026-12-31", &[]).is_err());
        let inverted = Config { from_time: "11:00 PM".into(), to_time: "1:00 AM".into(), ..Config::default() };
        assert!(build_plan(&inverted, "2026-12-19", "2026-12-19", &[]).is_err());
    }

    #[test]
    fn plan_marks_existing_and_pending_passes() {
        let passes = vec![
            record("a", "2026-12-18T01:00:00Z", "APPRVD", "APPRVD"),
            record("b", "2026-12-19T01:00:00Z", "SUB", "SUB"),
            record("c", "2026-12-20T01:00:00Z", "CNCL", "APPRVD"),
        ];
        let cfg = Config::default();
        let plan = build_plan(&cfg, "2026-12-18", "2026-12-21", &passes).unwrap();
        let actions: Vec<PlanAction> = plan.iter().map(|p| p.action(true, true)).collect();
        assert_eq!(
            actions,
            vec![PlanAction::Done, PlanAction::Approve, PlanAction::Create, PlanAction::Create]
        );
        assert_eq!(plan[1].pending_approval_id.as_deref(), Some("b"));
        assert_eq!(count_plan(&plan, true, true), PlanCounts { create: 2, approve: 1, done: 1 });
        // Without auto-approve the pending pass is just an existing (skipped) one.
        assert_eq!(count_plan(&plan, false, true), PlanCounts { create: 2, approve: 0, done: 2 });
        // Duplicates allowed → existing dates are created again.
        assert_eq!(plan[0].action(true, false), PlanAction::Duplicate);
    }

    #[test]
    fn arrows_step_dates_and_keep_order() {
        let (mut app, _) = test_app();
        signed_in(&mut app);
        assert_eq!(app.run_field, RunField::Run);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.run_field, RunField::End);
        press(&mut app, KeyCode::Right);
        assert_eq!(app.end_date, "2026-12-25");
        press(&mut app, KeyCode::Up);
        press_mod(&mut app, KeyCode::Right, KeyModifiers::SHIFT);
        assert_eq!(app.start_date, "2026-12-24");
        press(&mut app, KeyCode::Right);
        press(&mut app, KeyCode::Right);
        assert_eq!(app.start_date, "2026-12-26");
        assert_eq!(app.end_date, "2026-12-26", "end follows start forward");
        assert!(app.dates_touched);
        press(&mut app, KeyCode::Char('d'));
        assert_eq!((app.start_date.as_str(), app.end_date.as_str()), ("2026-12-17", "2026-12-24"));
    }

    #[test]
    fn typing_a_date_inline() {
        let (mut app, _) = test_app();
        signed_in(&mut app);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Char('e'));
        press_mod(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL);
        type_str(&mut app, "2026-12-30");
        // Digits must not switch views while editing.
        assert_eq!(app.view, View::Run);
        press(&mut app, KeyCode::Enter);
        assert!(app.editing.is_none());
        assert_eq!(app.start_date, "2026-12-30");
        assert_eq!(app.end_date, "2026-12-30");
    }

    #[test]
    fn view_switching_keys() {
        let (mut app, _) = test_app();
        signed_in(&mut app);
        press(&mut app, KeyCode::Char('2'));
        assert_eq!(app.view, View::Passes);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.view, View::Timetable);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.view, View::Attendance);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.view, View::Defaults);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.view, View::Run);
        press(&mut app, KeyCode::BackTab);
        assert_eq!(app.view, View::Defaults);
        for (n, v) in [('1', View::Run), ('3', View::Timetable), ('4', View::Attendance), ('5', View::Defaults)] {
            press(&mut app, KeyCode::Char(n));
            assert_eq!(app.view, v);
        }
        for (n, v) in View::ALL.iter().enumerate() {
            press(&mut app, KeyCode::F(n as u8 + 1));
            assert_eq!(app.view, *v);
            assert_eq!(v.number(), n + 1);
        }
        press(&mut app, KeyCode::Char('9'));
        assert_eq!(app.view, View::Defaults, "unknown number keys are ignored");
        press(&mut app, KeyCode::F(1));
        assert_eq!(app.view, View::Run);
        press(&mut app, KeyCode::Char('?'));
        assert!(app.show_help);
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.show_help && !app.should_quit, "first key only closes help");
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit);
    }

    #[test]
    fn editing_defaults_persists_to_disk() {
        let (mut app, dir) = test_app();
        signed_in(&mut app);
        press(&mut app, KeyCode::Char('5'));
        assert_eq!(app.view, View::Defaults);
        // Toggles auto-save
        app.defaults_field = DefaultsField::AutoApprove;
        press(&mut app, KeyCode::Enter);
        assert!(!app.config.auto_approve);
        app.defaults_field = DefaultsField::DayFilter;
        press(&mut app, KeyCode::Right);
        assert_eq!(app.config.day_filter, DayFilter::WeekendsOnly);
        // Text edit: reason
        app.defaults_field = DefaultsField::Reason;
        press(&mut app, KeyCode::Enter);
        press_mod(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL);
        type_str(&mut app, "family visit");
        press(&mut app, KeyCode::Enter);
        // Time stepper: 1:00 AM → 7:30 AM without typing.
        app.defaults_field = DefaultsField::FromTime;
        for _ in 0..6 {
            press(&mut app, KeyCode::Char('h'));
        }
        press(&mut app, KeyCode::Right);
        assert!(app.editing.is_none(), "time is never a text box");
        // Range days changes the (untouched) run dates too
        app.defaults_field = DefaultsField::RangeDays;
        press(&mut app, KeyCode::Left);
        assert_eq!(app.end_date, "2026-12-23");
        let toast = app.toast.as_ref().expect("saving shows a toast");
        assert_eq!((toast.tone, toast.text.as_str()), (Tone::Success, "Saved default range"));

        let (saved, src) = crate::config::load_from(&dir);
        assert_eq!(src, crate::config::ConfigSource::File);
        assert!(!saved.auto_approve);
        assert_eq!(saved.day_filter, DayFilter::WeekendsOnly);
        assert_eq!(saved.reason, "family visit");
        assert_eq!(saved.from_time, "7:30 AM");
        assert_eq!(saved.default_range_days, 6);
        assert_eq!(app.cron_status.config, saved, "cron view mirrors saved defaults");
    }

    #[test]
    fn invalid_edits_are_rejected_and_keep_editing() {
        let (mut app, dir) = test_app();
        signed_in(&mut app);
        app.view = View::Defaults;
        app.defaults_field = DefaultsField::RangeDays;
        press(&mut app, KeyCode::Enter);
        press_mod(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL);
        type_str(&mut app, "500");
        press(&mut app, KeyCode::Enter);
        assert!(app.editing.is_some());
        assert_eq!(app.status.tone, Tone::Error);
        press(&mut app, KeyCode::Esc);
        assert!(app.editing.is_none());
        assert!(!app.should_quit, "Esc cancels the edit, it doesn't quit");
        assert_eq!(app.config.default_range_days, 7);
        assert!(!dir.join(crate::config::CONFIG_FILE).exists());
    }

    #[test]
    fn passes_are_sorted_and_cancel_needs_confirmation() {
        let (mut app, _) = test_app();
        signed_in(&mut app);
        app.set_passes(vec![
            record("old", "2026-12-01T01:00:00Z", "APPRVD", "APPRVD"),
            record("new", "2026-12-19T01:00:00Z", "SUB", "SUB"),
        ]);
        assert_eq!(app.passes[0].id, "new");
        assert_eq!(app.pending_count(), 1);
        app.view = View::Passes;
        press(&mut app, KeyCode::Char('c'));
        assert!(app.confirm_cancel.is_some());
        assert_eq!(app.status.tone, Tone::Warn);
        press(&mut app, KeyCode::Char('n'));
        assert!(app.confirm_cancel.is_none());
        assert!(!app.busy);
    }

    #[test]
    fn login_cookie_mode_and_paste() {
        let (mut app, _) = test_app();
        assert_eq!(app.screen, Screen::Login);
        press_mod(&mut app, KeyCode::Char('k'), KeyModifiers::CONTROL);
        assert!(app.cookie_mode);
        assert_eq!(app.login_field, LoginField::Cookie);
        app.handle_paste("connect.sid=s%3Aabc\n");
        assert_eq!(app.cookie.value(), "connect.sid=s%3Aabc");
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.login_field, LoginField::Submit);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.login_field, LoginField::BaseUrl);
        press_mod(&mut app, KeyCode::Char('k'), KeyModifiers::CONTROL);
        assert!(!app.cookie_mode);
        assert_eq!(app.login_field, LoginField::Email);
        // Empty cookie is rejected locally (no network).
        app.cookie_mode = true;
        app.cookie.reset();
        app.start_cookie_login();
        assert!(!app.busy);
        assert!(app.login_error.is_some());
    }

    #[test]
    fn run_without_session_does_not_start() {
        let (mut app, _) = test_app();
        app.screen = Screen::Main;
        press(&mut app, KeyCode::Enter);
        assert!(!app.busy);
        assert_eq!(app.status.tone, Tone::Warn);
    }

    #[test]
    fn effective_pass_type_falls_back() {
        let (mut app, _) = test_app_with(Config { pass_cd: "MISSING".into(), ..Config::default() });
        assert_eq!(app.effective_pass_type().0, "MISSING");
        app.pass_types = serde_json::from_value(json!([
            {"passCd": "DAY_PASS", "code": "Day Pass"},
            {"passCd": "WEEK_END_PASS", "code": "Week End Gate Pass"}
        ]))
        .unwrap();
        assert_eq!(app.effective_pass_type(), ("WEEK_END_PASS".into(), "Week End Gate Pass".into()));
        app.view = View::Defaults;
        app.screen = Screen::Main;
        app.defaults_field = DefaultsField::PassType;
        press(&mut app, KeyCode::Right);
        assert_eq!(app.config.pass_cd, "WEEK_END_PASS");
        press(&mut app, KeyCode::Right);
        assert_eq!(app.config.pass_cd, "DAY_PASS");
        assert_eq!(app.config.pass_name, "Day Pass");
    }

    #[test]
    fn time_selector_keys_step_and_autosave() {
        let (mut app, dir) = test_app();
        signed_in(&mut app);
        press(&mut app, KeyCode::Char('5'));
        app.defaults_field = DefaultsField::FromTime;
        let saved = |dir: &PathBuf| crate::config::load_from(dir).0;

        press(&mut app, KeyCode::Right);
        assert_eq!(app.config.from_time, "1:30 AM");
        assert_eq!(saved(&dir).from_time, "1:30 AM", "every step is written to config.json");
        press_mod(&mut app, KeyCode::Right, KeyModifiers::SHIFT);
        assert_eq!(app.config.from_time, "1:45 AM");
        press(&mut app, KeyCode::Char('['));
        assert_eq!(app.config.from_time, "1:30 AM");
        press(&mut app, KeyCode::Char(']'));
        press(&mut app, KeyCode::Char(']'));
        assert_eq!(app.config.from_time, "2:00 AM");
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Left);
        assert_eq!(app.config.from_time, "11:30 PM", "wraps past midnight");
        assert_eq!(app.status.tone, Tone::Warn, "warns when From ≥ To but still saves");
        press(&mut app, KeyCode::Char('a'));
        assert_eq!(app.config.from_time, "11:30 AM");
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.config.from_time, "11:30 PM");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.config.from_time, "11:30 AM");
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(app.config.from_time, "12:30 PM");
        press(&mut app, KeyCode::Char('H'));
        press(&mut app, KeyCode::Char('H'));
        assert_eq!(app.config.from_time, "10:30 AM");
        assert!(app.editing.is_none());
        assert_eq!(app.view, View::Defaults);

        // To time: PM key, and ↑↓ still move between rows.
        press(&mut app, KeyCode::Down);
        assert_eq!(app.defaults_field, DefaultsField::ToTime);
        press(&mut app, KeyCode::Char('p'));
        assert_eq!(app.config.to_time, "11:00 PM", "already PM");
        press(&mut app, KeyCode::Right);
        assert_eq!(app.config.to_time, "11:30 PM");
        let on_disk = saved(&dir);
        assert_eq!((on_disk.from_time.as_str(), on_disk.to_time.as_str()), ("10:30 AM", "11:30 PM"));
        assert!(on_disk.validate().is_ok());
        assert!(crate::api::parse_flexible_time(&on_disk.to_time).is_ok());
        // Run view picks the new window up immediately.
        assert_eq!(app.planned_passes().unwrap()[0].frdt_iso, "2026-12-17T10:30:00Z");
    }

    #[test]
    fn unparsable_saved_time_recovers_to_default() {
        let (mut app, _) = test_app_with(Config { from_time: "garbage".into(), ..Config::default() });
        signed_in(&mut app);
        app.view = View::Defaults;
        app.defaults_field = DefaultsField::FromTime;
        press(&mut app, KeyCode::Right);
        assert_eq!(app.config.from_time, "1:30 AM");
    }

    fn timetable_day() -> DayTimetable {
        DayTimetable::from_output(&crate::academics::tests::sample_timetable_output()).unwrap()
    }

    #[test]
    fn timetable_navigation_uses_cache_and_states() {
        let (mut app, _) = test_app();
        assert_eq!(app.timetable_state(), Fetch::NotSignedIn);
        signed_in(&mut app);
        app.tt_cache.insert(thu(), timetable_day());
        press(&mut app, KeyCode::Char('3'));
        assert_eq!(app.view, View::Timetable);
        assert!(matches!(app.timetable_state(), Fetch::Ready(d) if d.periods.len() == 4));
        // 9:20 on Thu → Data Structures is running.
        assert_eq!(app.tt_highlight(), Some(Highlight::Now(0)));

        press(&mut app, KeyCode::Right);
        assert_eq!(app.tt_date, NaiveDate::from_ymd_opt(2026, 12, 18).unwrap());
        assert_eq!(app.tt_highlight(), None, "only today is highlighted");
        // No client in tests → nothing is fetched, the day just shows as loading.
        assert_eq!(app.timetable_state(), Fetch::Loading);
        assert!(app.tt_inflight.is_empty());
        press_mod(&mut app, KeyCode::Right, KeyModifiers::SHIFT);
        assert_eq!(app.tt_date, NaiveDate::from_ymd_opt(2026, 12, 25).unwrap());
        press(&mut app, KeyCode::Char('['));
        press(&mut app, KeyCode::Char('['));
        assert_eq!(app.tt_date, NaiveDate::from_ymd_opt(2026, 12, 11).unwrap());
        press(&mut app, KeyCode::Char(']'));
        press(&mut app, KeyCode::Left);
        assert_eq!(app.tt_date, NaiveDate::from_ymd_opt(2026, 12, 17).unwrap());
        assert!(matches!(app.timetable_state(), Fetch::Ready(_)), "cached day comes straight back");
        press(&mut app, KeyCode::Right);
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(app.tt_date, thu());

        // Errors are per-day and shown until retried.
        let fri = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        app.handle_worker_event(WorkerEvent::TimetableLoaded { date: fri, result: Err("HTTP 500".into()) });
        app.tt_date = fri;
        assert_eq!(app.timetable_state(), Fetch::Failed("HTTP 500"));
        app.handle_worker_event(WorkerEvent::TimetableLoaded { date: fri, result: Ok(DayTimetable::default()) });
        assert!(matches!(app.timetable_state(), Fetch::Ready(d) if d.periods.is_empty()));

        // Old cached sessions without program metadata get a re-sign-in hint.
        app.ctx.as_mut().unwrap().pr_id.clear();
        app.tt_date = NaiveDate::from_ymd_opt(2027, 1, 4).unwrap();
        assert_eq!(app.timetable_state(), Fetch::NeedsResignIn);
        assert_eq!(app.attendance_state(), Fetch::NeedsResignIn);
    }

    #[test]
    fn timetable_fetches_once_per_day_and_records_errors() {
        // A client pointed at a closed local port: exercises the worker without touching MyCamu.
        let (mut app, _) = test_app();
        signed_in(&mut app);
        app.client = Some(CamuClient::new("http://127.0.0.1:9").unwrap());
        app.view = View::Timetable;
        app.request_timetable(false);
        assert!(app.tt_inflight.contains(&thu()));
        app.request_timetable(false);
        app.request_timetable(true);
        assert_eq!(app.tt_inflight.len(), 1, "no duplicate requests while one is in flight");
        let started = Instant::now();
        while !app.tt_inflight.is_empty() && started.elapsed().as_secs() < 20 {
            thread::sleep(std::time::Duration::from_millis(20));
            app.tt_nav_at = Some(Instant::now()); // keep on_tick from re-requesting
            app.on_tick();
        }
        assert!(app.tt_inflight.is_empty());
        assert!(matches!(app.timetable_state(), Fetch::Failed(_)));
        // A failed day isn't retried automatically…
        app.request_timetable(false);
        assert!(app.tt_inflight.is_empty());
        // …only with r.
        press(&mut app, KeyCode::Char('r'));
        assert!(app.tt_inflight.contains(&thu()));
    }

    #[test]
    fn timetable_scroll_is_clamped_to_capacity() {
        let (mut app, _) = test_app();
        signed_in(&mut app);
        app.view = View::Timetable;
        app.tt_cache.insert(thu(), timetable_day());
        app.tt_capacity.set(2);
        for _ in 0..10 {
            press(&mut app, KeyCode::Down);
        }
        assert_eq!(app.tt_scroll, 2);
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(app.tt_scroll, 0);
        // Autoscroll keeps the next class in view: at 2:30 PM it's period 4 (index 3).
        app.now_override = thu().and_hms_opt(14, 30, 0);
        app.handle_worker_event(WorkerEvent::TimetableLoaded { date: thu(), result: Ok(timetable_day()) });
        assert_eq!(app.tt_scroll, 2);
    }

    fn attendance() -> AttendanceSummary {
        AttendanceSummary::from_output(&crate::academics::tests::sample_attendance_output()).unwrap()
    }

    #[test]
    fn attendance_list_and_log_drilldown() {
        let (mut app, _) = test_app();
        signed_in(&mut app);
        press(&mut app, KeyCode::Char('4'));
        assert_eq!(app.view, View::Attendance);
        assert_eq!(app.attendance_state(), Fetch::Loading, "no client → stays loading, no network");
        app.handle_worker_event(WorkerEvent::AttendanceLoaded(Ok(attendance())));
        assert!(matches!(app.attendance_state(), Fetch::Ready(a) if a.subjects.len() == 4));

        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.att_idx, 3);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.att_idx, 1);
        press(&mut app, KeyCode::Enter);
        let log = app.att_log.as_ref().expect("log opens");
        assert_eq!(log.subject.id, "sub-os", "uses the aSubjectList id");
        assert_eq!(log.filter, LogFilter::Absent);

        let entries = AttendanceLogEntry::list_from_output(&serde_json::json!({"data": [
            {"ForDate": "2026-12-15", "FrTime": "9:00 AM", "ToTime": "9:50 AM", "present": false},
            {"ForDate": "2026-12-14", "FrTime": "9:00 AM", "ToTime": "9:50 AM", "present": true},
            {"ForDate": "2026-12-11", "FrTime": "9:00 AM", "ToTime": "9:50 AM", "present": true}
        ]}))
        .unwrap();
        app.handle_worker_event(WorkerEvent::AttendanceLogLoaded { subj_id: "sub-os".into(), result: Ok(entries) });
        assert_eq!(app.visible_log().len(), 1);
        press(&mut app, KeyCode::Char('f'));
        assert_eq!(app.visible_log().len(), 2);
        press(&mut app, KeyCode::Char('f'));
        assert_eq!(app.visible_log().len(), 3);
        press(&mut app, KeyCode::Char('f'));
        assert_eq!(app.att_log.as_ref().unwrap().filter, LogFilter::Absent);

        // Esc goes back to the list (doesn't quit); Esc again quits.
        press(&mut app, KeyCode::Esc);
        assert!(app.att_log.is_none() && !app.should_quit);
        press(&mut app, KeyCode::Enter);
        assert!(app.att_log.is_some());
        assert!(app.open_log_entries().is_some(), "log is cached per subject");
        press(&mut app, KeyCode::Backspace);
        assert!(app.att_log.is_none());
        press(&mut app, KeyCode::Esc);
        assert!(app.should_quit);
    }

    #[test]
    fn signing_in_again_clears_academic_caches() {
        let (mut app, _) = test_app();
        signed_in(&mut app);
        app.tt_cache.insert(thu(), timetable_day());
        app.att = Some(attendance());
        let ctx = app.ctx.clone().unwrap();
        app.handle_worker_event(WorkerEvent::LoginOk {
            client: CamuClient::new("http://127.0.0.1:9").unwrap(),
            ctx: SessionContext { pr_id: String::new(), ..ctx },
            types: Vec::new(),
            passes: Vec::new(),
            email: None,
        });
        assert!(app.tt_cache.is_empty() && app.att.is_none());
    }

    #[test]
    fn text_fields_are_cursor_aware() {
        // Login: ←/→, Home/End, Delete, ctrl+w, and paste all act at the cursor.
        let (mut app, _) = test_app();
        assert_eq!(app.login_field, LoginField::Email);
        type_str(&mut app, "parnt@example.com");
        press(&mut app, KeyCode::Home);
        for _ in 0..3 {
            press(&mut app, KeyCode::Right);
        }
        press(&mut app, KeyCode::Char('e'));
        assert_eq!(app.email.value(), "parent@example.com");
        press(&mut app, KeyCode::End);
        press_mod(&mut app, KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(app.email.value(), "parent@", "ctrl+w deletes the previous word");
        app.handle_paste("example.org");
        assert_eq!(app.email.value(), "parent@example.org");
        press(&mut app, KeyCode::Home);
        press(&mut app, KeyCode::Delete);
        assert_eq!(app.email.value(), "arent@example.org");
        press_mod(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(app.email.value(), "");
        // Space and q are just text in a field; ctrl+k still switches to cookie mode.
        press(&mut app, KeyCode::Tab);
        type_str(&mut app, "pw q");
        assert_eq!(app.password.value(), "pw q");
        assert!(!app.should_quit);

        // Inline edits: fix a typo in the middle of the reason without retyping it.
        signed_in(&mut app);
        app.view = View::Defaults;
        app.defaults_field = DefaultsField::Reason;
        press(&mut app, KeyCode::Enter);
        for _ in 0..3 {
            press(&mut app, KeyCode::Left);
        }
        press(&mut app, KeyCode::Backspace);
        type_str(&mut app, "ti");
        assert_eq!(app.editing.as_ref().unwrap().input.value(), "outiing");
        press(&mut app, KeyCode::Delete);
        assert_eq!(app.editing.as_ref().unwrap().input.value(), "outing");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.config.reason, "outing");
        assert_eq!(app.view, View::Defaults, "digits/letters never switch views while editing");
    }

    #[test]
    fn toasts_confirm_actions_and_dismiss_themselves() {
        let (mut app, _) = test_app();
        signed_in(&mut app);
        assert!(app.toast.is_none());
        app.handle_worker_event(WorkerEvent::ActionDone {
            entry: LogEntry::new(LogKind::Success, "Pass cancelled."),
            refreshed_passes: None,
        });
        assert_eq!(app.toast.as_ref().map(|t| (t.tone, t.text.as_str())), Some((Tone::Success, "Pass cancelled.")));
        app.handle_worker_event(WorkerEvent::CronUpdated {
            status: offline_status(),
            entry: LogEntry::new(LogKind::Error, "Cron update failed: boom"),
        });
        assert_eq!(app.toast.as_ref().unwrap().tone, Tone::Error, "a newer toast replaces the old one");
        app.on_tick();
        assert!(app.toast.is_some(), "still fresh");
        app.toast.as_mut().unwrap().shown_at = Instant::now() - std::time::Duration::from_secs(TOAST_SECS);
        app.on_tick();
        assert!(app.toast.is_none(), "dismissed after {TOAST_SECS}s");
        // Saves toast too; a failed edit does not.
        app.view = View::Defaults;
        app.defaults_field = DefaultsField::RangeDays;
        press(&mut app, KeyCode::Enter);
        press_mod(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL);
        type_str(&mut app, "999");
        press(&mut app, KeyCode::Enter);
        assert!(app.toast.is_none());
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Right);
        assert_eq!(app.toast.as_ref().unwrap().text, "Saved default range");
    }

    #[test]
    fn enabling_cron_without_creds_is_blocked() {
        let (mut app, _) = test_app();
        signed_in(&mut app);
        app.toggle_cron();
        assert!(!app.busy);
        assert_eq!(app.status.tone, Tone::Warn);
    }
}
