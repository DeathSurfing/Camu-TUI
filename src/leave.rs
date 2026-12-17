//! Leave / OD: leave types, full-day · half-day · period-wise applications, matching an absent
//! class to its period, the `/api/Leave/crtLv` contract (as MyCamu v2's leave form sends it),
//! and the leave records `getAllleave/` returns next to gate passes.

use crate::academics::{AttendanceLogEntry, Period, check_errors, de_bool, de_str, hm, parse_day, value_to_string};
use crate::api::{SessionContext, map_error_code};
use chrono::{NaiveDate, NaiveTime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

// ───────────────────────────── leave types ─────────────────────────────

/// One `STUD_LEAVE_TYPE` code (`code` goes into `LvTy`, `text` is shown).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeaveType {
    pub code: String,
    pub text: String,
}

impl LeaveType {
    pub fn od() -> Self {
        Self { code: "OD".into(), text: "OD".into() }
    }

    fn new(code: &str, text: &str) -> Self {
        Self { code: code.into(), text: text.into() }
    }

    /// Offered until (or unless) MyCamu sends the institute's `STUD_LEAVE_TYPE` list.
    pub fn fallback() -> Vec<Self> {
        vec![Self::od(), Self::new("Medical Leave", "Medical Leave"), Self::new("Leave", "Leave")]
    }

    pub fn label(&self) -> &str {
        if self.text.is_empty() { &self.code } else { &self.text }
    }

    /// The code when it is short and readable (`OD`, `ML`), else the label — for toasts & titles.
    pub fn short(&self) -> &str {
        if !self.code.is_empty() && self.code.len() <= 6 && self.code.chars().all(|c| c.is_ascii_alphanumeric()) {
            &self.code
        } else {
            self.label()
        }
    }

    /// Same type in another list: by code, else by label (case-insensitive).
    pub fn find_in(&self, list: &[LeaveType]) -> Option<usize> {
        list.iter()
            .position(|t| t.code.eq_ignore_ascii_case(&self.code))
            .or_else(|| list.iter().position(|t| t.label().eq_ignore_ascii_case(self.label())))
    }
}

/// `/api/rapplication/getAllEnterperises` request (MyCamu's spelling).
pub fn leave_types_body(ctx: &SessionContext) -> Value {
    json!({ "InId": ctx.in_id })
}

/// Active `STUD_LEAVE_TYPE` entries from `getAllEnterperises`' `output`: `data.domain[]` →
/// `ccodes` (or `langs[0].ccodes` when empty), skipping deleted ones (`StFl == "D"`).
pub fn parse_leave_types(output: &Value) -> Result<Vec<LeaveType>, String> {
    if let Some(msg) = error_message(output) {
        return Err(format!("Leave types failed: {msg}"));
    }
    let data = output.get("data").unwrap_or(&Value::Null);
    let domains = match data {
        Value::Object(_) => data.get("domain").cloned().unwrap_or(Value::Null),
        Value::Array(items) if items.iter().any(|i| i.get("domain").is_some()) => {
            items.iter().find_map(|i| i.get("domain").cloned()).unwrap_or(Value::Null)
        }
        Value::Array(_) => data.clone(),
        _ => Value::Null,
    };
    let Some(domain) = domains
        .as_array()
        .and_then(|d| d.iter().find(|x| x.get("code").and_then(Value::as_str) == Some("STUD_LEAVE_TYPE")))
    else {
        return Ok(Vec::new());
    };
    let non_empty = |v: Option<&Value>| v.and_then(Value::as_array).filter(|a| !a.is_empty()).cloned();
    let codes = non_empty(domain.get("ccodes"))
        .or_else(|| non_empty(domain.get("langs").and_then(|l| l.get(0)).and_then(|l| l.get("ccodes"))))
        .unwrap_or_default();
    Ok(codes
        .iter()
        .filter(|c| !c.get("StFl").map(value_to_string).is_some_and(|f| f.eq_ignore_ascii_case("D")))
        .map(|c| LeaveType {
            code: c.get("code").map(value_to_string).unwrap_or_default(),
            text: c.get("text").map(value_to_string).unwrap_or_default(),
        })
        .filter(|t| !t.code.is_empty())
        .collect())
}

/// The OD type to pre-select: `OD` exactly, then "on duty", then an `OD` word, else the first.
pub fn default_leave_index(types: &[LeaveType]) -> usize {
    let lower = |t: &LeaveType| (t.code.to_lowercase(), t.text.to_lowercase());
    let exact = |t: &LeaveType| {
        let (c, x) = lower(t);
        c == "od" || x == "od"
    };
    let on_duty = |t: &LeaveType| {
        let (c, x) = lower(t);
        [c, x].iter().any(|s| s.contains("on duty") || s.contains("on-duty") || s.contains("onduty"))
    };
    let od_word = |t: &LeaveType| {
        let (c, x) = lower(t);
        [c, x].iter().any(|s| s.split(|ch: char| !ch.is_alphanumeric()).any(|w| w == "od"))
    };
    types
        .iter()
        .position(exact)
        .or_else(|| types.iter().position(on_duty))
        .or_else(|| types.iter().position(od_word))
        .unwrap_or(0)
}

// ───────────────────────────── periods ─────────────────────────────

/// `/api/Timetable/get` request for the day's selectable (unique) periods.
#[cfg(test)]
pub fn day_periods_body(ctx: &SessionContext, date: NaiveDate) -> Value {
    range_periods_body(ctx, date, date)
}

/// `/api/Timetable/get` request for the selectable (unique) periods of `from..=to`.
pub fn range_periods_body(ctx: &SessionContext, from: NaiveDate, to: NaiveDate) -> Value {
    json!({
        "PrID": ctx.pr_id,
        "CrID": ctx.cr_id,
        "AcYr": ctx.ac_yr,
        "DeptID": ctx.dept_id,
        "SemID": ctx.sem_id,
        "SecID": ctx.sec_id,
        "start": iso_day(from),
        "end": iso_day(to),
        "schdlTyp": "slctdSchdl",
        "getUniqPrds": true
    })
}

/// Every `Periods[]` entry under `output.data` (one or more days), de-duplicated by `_id` and
/// sorted by start time.
pub fn parse_unique_periods(output: &Value) -> Result<Vec<Period>, String> {
    check_errors(output, "Periods")?;
    let items: Vec<&Value> = match output.get("data") {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(v @ Value::Object(_)) => vec![v],
        _ => Vec::new(),
    };
    let mut out: Vec<Period> = Vec::new();
    for item in items {
        let Some(Value::Array(raw)) = item.get("Periods") else {
            continue;
        };
        for p in raw.iter().filter_map(|p| serde_json::from_value::<Period>(p.clone()).ok()) {
            if p.id.is_empty() || !out.iter().any(|q| q.id == p.id) {
                out.push(p);
            }
        }
    }
    out.sort_by_key(|p| p.start_time().unwrap_or(NaiveTime::MIN));
    Ok(out)
}

/// How an absent class was tied to a period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchHow {
    Id,
    Time,
    Name,
    OnlyPeriod,
    /// Nothing matched: the user picks.
    None,
}

impl MatchHow {
    pub fn label(self) -> &'static str {
        match self {
            MatchHow::Id => "matched by period id",
            MatchHow::Time => "matched by time",
            MatchHow::Name => "matched by name",
            MatchHow::OnlyPeriod => "only period that day",
            MatchHow::None => "pick the period",
        }
    }
}

/// Which of the day's `periods` an attendance-log `entry` is for (indices to pre-select):
/// period id → start/end time (exact, else periods inside the class's span, else same start)
/// → `PerNm` / subject → the day's only period.
pub fn match_periods(periods: &[Period], entry: &AttendanceLogEntry, subject: &str) -> (Vec<usize>, MatchHow) {
    let idx = |f: &dyn Fn(&Period) -> bool| -> Vec<usize> {
        periods.iter().enumerate().filter(|(_, p)| f(p)).map(|(i, _)| i).collect()
    };
    let found = |v: Vec<usize>, how| (!v.is_empty()).then_some((v, how));

    if !entry.period_id.is_empty()
        && let Some(m) = found(idx(&|p| p.id == entry.period_id), MatchHow::Id)
    {
        return m;
    }
    if let (Some(start), end) = entry.slot() {
        let (s, e) = (hm(start), end.map(hm));
        let exact = idx(&|p| matches!(p.slot(), (Some(ps), pe) if hm(ps) == s && (e.is_none() || pe.map(hm) == e)));
        if let Some(m) = found(exact, MatchHow::Time) {
            return m;
        }
        if let Some(e) = e {
            let inside = idx(&|p| matches!(p.slot(), (Some(ps), Some(pe)) if hm(ps) >= s && hm(pe) <= e));
            if let Some(m) = found(inside, MatchHow::Time) {
                return m;
            }
        }
        if let Some(m) = found(idx(&|p| p.slot().0.is_some_and(|ps| hm(ps) == s)), MatchHow::Time) {
            return m;
        }
    }
    if !entry.period_name.is_empty()
        && let Some(m) = found(idx(&|p| p.period_name.eq_ignore_ascii_case(&entry.period_name)), MatchHow::Name)
    {
        return m;
    }
    let by_subject = idx(&|p| !subject.is_empty() && p.subject.eq_ignore_ascii_case(subject));
    if by_subject.len() == 1 {
        return (by_subject, MatchHow::Name);
    }
    if periods.len() == 1 {
        return (vec![0], MatchHow::OnlyPeriod);
    }
    (Vec::new(), MatchHow::None)
}

// ───────────────────────────── apply ─────────────────────────────

/// `/api/Leave/crtLv` body for a period-wise leave (fields as MyCamu's leave form sends them).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LeaveApplyPayload {
    #[serde(rename = "PerTy")]
    pub per_ty: String,
    #[serde(rename = "PerId")]
    pub per_id: String,
    #[serde(rename = "PerNm")]
    pub per_nm: String,
    #[serde(rename = "InId")]
    pub in_id: String,
    #[serde(rename = "HstleReq")]
    pub hstle_req: String,
    #[serde(rename = "LvTy")]
    pub lv_ty: String,
    #[serde(rename = "FrDt")]
    pub fr_dt: String,
    #[serde(rename = "ToDt")]
    pub to_dt: String,
    #[serde(rename = "PtAb")]
    pub pt_ab: String,
    #[serde(rename = "Sson")]
    pub sson: String,
    pub periods: Vec<String>,
    #[serde(rename = "Rson")]
    pub rson: String,
    #[serde(rename = "Attachments")]
    pub attachments: Vec<Value>,
    #[serde(rename = "GateOutPass")]
    pub gate_out_pass: bool,
    #[serde(rename = "loggedInId")]
    pub logged_in_id: String,
    pub atcmnt: Vec<Value>,
    #[serde(rename = "timezoneOffSet")]
    pub timezone_offset: i32,
    #[serde(rename = "Type", skip_serializing_if = "Option::is_none")]
    pub user_type: Option<String>,
    #[serde(rename = "stuId", skip_serializing_if = "Option::is_none")]
    pub stu_id: Option<String>,
}

fn iso_day(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// How much of `FrDt..=ToDt` a leave covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaveScope {
    FullDay,
    HalfDay,
    PeriodWise,
}

impl LeaveScope {
    pub const ALL: [LeaveScope; 3] = [LeaveScope::FullDay, LeaveScope::HalfDay, LeaveScope::PeriodWise];

    pub fn label(self) -> &'static str {
        match self {
            LeaveScope::FullDay => "Full day",
            LeaveScope::HalfDay => "Half day",
            LeaveScope::PeriodWise => "Period-wise",
        }
    }

    pub fn cycle(self, delta: isize) -> Self {
        let i = Self::ALL.iter().position(|&s| s == self).unwrap_or(0) as isize;
        Self::ALL[(i + delta).rem_euclid(Self::ALL.len() as isize) as usize]
    }
}

/// The half-day session (`Sson`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    Am,
    Pm,
}

impl Session {
    pub fn code(self) -> &'static str {
        match self {
            Session::Am => "AM",
            Session::Pm => "PM",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Session::Am => Session::Pm,
            Session::Pm => Session::Am,
        }
    }
}

/// The scope-specific part of a leave: `PtAb` / `Sson` / `periods`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaveSpan {
    FullDay,
    /// `PtAb` (the partial day, within `FrDt..=ToDt`) and `Sson`.
    HalfDay { date: NaiveDate, session: Session },
    /// Period `_id`s.
    Periods(Vec<String>),
}

/// Why a leave can't be sent yet (`None` = ready).
pub fn validate_leave(code: &str, from: NaiveDate, to: NaiveDate, span: &LeaveSpan, reason: &str) -> Result<(), String> {
    if code.trim().is_empty() {
        return Err("Pick a leave type first.".into());
    }
    if from > to {
        return Err("Start date must be on or before End date.".into());
    }
    match span {
        LeaveSpan::FullDay => {}
        LeaveSpan::HalfDay { date, .. } if *date < from || *date > to => {
            return Err("Half-day date must be between Start and End.".into());
        }
        LeaveSpan::HalfDay { .. } => {}
        LeaveSpan::Periods(ids) if ids.is_empty() => {
            return Err("Select at least one period (space toggles, a selects all).".into());
        }
        LeaveSpan::Periods(ids) if ids.iter().any(|i| i.trim().is_empty()) => {
            return Err("MyCamu sent a period without an id — can't apply.".into());
        }
        LeaveSpan::Periods(_) => {}
    }
    if reason.trim().is_empty() {
        return Err("Type or paste a reason first.".into());
    }
    Ok(())
}

/// The `crtLv` body for any scope (no validation; see [`try_leave_payload`]).
pub fn leave_payload(
    ctx: &SessionContext,
    leave_code: &str,
    from: NaiveDate,
    to: NaiveDate,
    span: &LeaveSpan,
    reason: &str,
) -> LeaveApplyPayload {
    let is_parent = ctx.user_type == "parent";
    let (pt_ab, sson, periods) = match span {
        LeaveSpan::FullDay => (String::new(), String::new(), Vec::new()),
        LeaveSpan::HalfDay { date, session } => (iso_day(*date), session.code().to_string(), Vec::new()),
        LeaveSpan::Periods(ids) => (String::new(), String::new(), ids.clone()),
    };
    LeaveApplyPayload {
        per_ty: "Student".into(),
        per_id: ctx.stu_id.clone(),
        per_nm: ctx.student_name.clone(),
        in_id: ctx.in_id.clone(),
        hstle_req: ctx.hstle_req.clone(),
        lv_ty: leave_code.to_string(),
        fr_dt: iso_day(from),
        to_dt: iso_day(to),
        pt_ab,
        sson,
        periods,
        rson: reason.trim().to_string(),
        attachments: Vec::new(),
        gate_out_pass: false,
        logged_in_id: ctx.user_id.clone(),
        atcmnt: Vec::new(),
        timezone_offset: if ctx.tz_offset == 0 { 330 } else { ctx.tz_offset },
        user_type: is_parent.then(|| ctx.user_type.clone()),
        stu_id: is_parent.then(|| ctx.stu_id.clone()),
    }
}

/// Validates, then builds the `crtLv` body.
pub fn try_leave_payload(
    ctx: &SessionContext,
    leave_code: &str,
    from: NaiveDate,
    to: NaiveDate,
    span: &LeaveSpan,
    reason: &str,
) -> Result<LeaveApplyPayload, String> {
    validate_leave(leave_code, from, to, span, reason)?;
    Ok(leave_payload(ctx, leave_code, from, to, span, reason))
}

/// A one-day period-wise leave (the Attendance log's quick OD).
pub fn build_leave_payload(
    ctx: &SessionContext,
    leave_code: &str,
    date: NaiveDate,
    period_ids: Vec<String>,
    reason: &str,
) -> LeaveApplyPayload {
    leave_payload(ctx, leave_code, date, date, &LeaveSpan::Periods(period_ids), reason)
}

/// `output.errors` as text: `{message}`, `[{message}]`, or a bare string.
fn error_message(output: &Value) -> Option<String> {
    let errs = output.get("errors")?;
    let first = match errs {
        Value::Null => return None,
        Value::Array(a) if a.is_empty() => return None,
        Value::Array(a) => &a[0],
        other => other,
    };
    let msg = first
        .get("message")
        .or_else(|| first.get("msg"))
        .map(value_to_string)
        .filter(|m| !m.is_empty())
        .or_else(|| first.as_str().map(str::to_string))
        .unwrap_or_else(|| first.to_string());
    Some(msg)
}

/// Every `dupPeriod` value under `v`, as period names (or ids).
fn dup_periods(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                if k == "dupPeriod" {
                    let items = match val {
                        Value::Array(a) => a.clone(),
                        other => vec![other.clone()],
                    };
                    for it in items {
                        let name = ["PerNm", "SubNa", "_id"]
                            .iter()
                            .find_map(|k| it.get(*k).map(value_to_string).filter(|s| !s.is_empty()))
                            .unwrap_or_else(|| value_to_string(&it));
                        if !name.is_empty() && !out.contains(&name) {
                            out.push(name);
                        }
                    }
                } else {
                    dup_periods(val, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| dup_periods(x, out)),
        _ => {}
    }
}

/// `crtLv`'s `output` → the new leave's `_id`, or a readable error.
pub fn parse_apply_response(output: &Value) -> Result<String, String> {
    let mut dups = Vec::new();
    dup_periods(output, &mut dups);
    let dup_note = if dups.is_empty() { String::new() } else { format!(" (already applied: {})", dups.join(", ")) };
    if let Some(msg) = error_message(output) {
        return Err(format!("{msg}{dup_note}"));
    }
    let data = output.get("data").unwrap_or(&Value::Null);
    let code = data.get("code").and_then(Value::as_str);
    if let Some(id) = data.get("_id").map(value_to_string).filter(|s| !s.is_empty()) {
        return Ok(id);
    }
    if code == Some("ONLY_GATEPASS_CRTD") {
        return Ok(String::new());
    }
    if let Some(c) = code {
        let mapped = map_error_code(c);
        let msg = data.get("message").map(value_to_string).filter(|m| !m.is_empty());
        let text = match msg {
            Some(m) if mapped == "Request rejected by MyCamu." => m,
            _ => mapped.to_string(),
        };
        return Err(format!("{text}{dup_note} [{c}]"));
    }
    if !dups.is_empty() {
        return Err(format!("Leave already applied for this period{dup_note}"));
    }
    Err(format!("Unexpected response from crtLv: {output}"))
}

// ───────────────────────────── records & cancel ─────────────────────────────

/// A leave / OD from `getAllleave/` (the entries with `isGatepass: false`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LeaveRecord {
    #[serde(rename = "_id", default, deserialize_with = "de_str")]
    pub id: String,
    #[serde(rename = "refId", default, deserialize_with = "de_str")]
    pub ref_id: String,
    #[serde(rename = "LvTy", default, deserialize_with = "de_str")]
    pub leave_type: String,
    #[serde(default, alias = "FrDt", deserialize_with = "de_str")]
    pub start: String,
    #[serde(default, alias = "ToDt", deserialize_with = "de_str")]
    pub end: String,
    #[serde(rename = "Rson", default, deserialize_with = "de_str")]
    pub reason: String,
    #[serde(rename = "Stus", default, deserialize_with = "de_str")]
    pub status: String,
    #[serde(rename = "rejctRsn", default, deserialize_with = "de_str")]
    pub reject_reason: String,
    #[serde(rename = "CancelBool", default, deserialize_with = "de_bool")]
    pub cancel_bool: bool,
    #[serde(rename = "isGatepass", default, deserialize_with = "de_bool")]
    pub is_gatepass: bool,
}

/// A leave's status, normalised from `Stus` (words or MyCamu codes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaveStatus {
    Submitted,
    Approved,
    Rejected,
    Cancelled,
    Other,
}

impl LeaveStatus {
    pub fn from_raw(s: &str) -> Self {
        let l = s.trim().to_lowercase();
        if l.is_empty() || l.starts_with("sub") || l.contains("pending") || l == "applied" {
            LeaveStatus::Submitted
        } else if l.starts_with("appr") {
            LeaveStatus::Approved
        } else if l.starts_with("rej") {
            LeaveStatus::Rejected
        } else if l.starts_with("canc") || l == "cncl" {
            LeaveStatus::Cancelled
        } else {
            LeaveStatus::Other
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LeaveStatus::Submitted => "Submitted",
            LeaveStatus::Approved => "Approved",
            LeaveStatus::Rejected => "Rejected",
            LeaveStatus::Cancelled => "Cancelled",
            LeaveStatus::Other => "Other",
        }
    }
}

impl LeaveRecord {
    pub fn start_date(&self) -> Option<NaiveDate> {
        parse_day(&self.start)
    }

    pub fn end_date(&self) -> Option<NaiveDate> {
        parse_day(&self.end).or_else(|| self.start_date())
    }

    pub fn status_kind(&self) -> LeaveStatus {
        LeaveStatus::from_raw(&self.status)
    }

    /// `CancelBool && Stus != Cancelled && Stus != Approved` (and an id to cancel).
    pub fn can_cancel(&self) -> bool {
        self.cancel_bool
            && !self.id.is_empty()
            && !matches!(self.status_kind(), LeaveStatus::Cancelled | LeaveStatus::Approved)
    }

    /// `GET` path that cancels this leave.
    pub fn cancel_path(&self) -> String {
        format!("/api/Leave/changeStus/{}/{}", self.id, self.ref_id)
    }

    /// `Thu 17 Dec`, `Thu 17 – Sat 19 Dec`, or `Thu 31 Dec – Sat 02 Jan`.
    pub fn range_words(&self) -> String {
        let (Some(s), Some(e)) = (self.start_date(), self.end_date()) else {
            return self.start.chars().take(10).collect();
        };
        range_words(s, e)
    }
}

/// `Thu 17 Dec`, `Thu 17 – Sat 19 Dec`, or `Thu 31 Dec – Sat 02 Jan`.
pub fn range_words(s: NaiveDate, e: NaiveDate) -> String {
    use chrono::Datelike;
    if s == e {
        s.format("%a %d %b").to_string()
    } else if (s.year(), s.month()) == (e.year(), e.month()) {
        format!("{} – {}", s.format("%a %d"), e.format("%a %d %b"))
    } else {
        format!("{} – {}", s.format("%a %d %b"), e.format("%a %d %b"))
    }
}

/// `changeStus`' `output` → ok, or a readable error.
pub fn parse_cancel_response(output: &Value) -> Result<(), String> {
    if let Some(msg) = error_message(output) {
        return Err(msg);
    }
    let data = output.get("data").unwrap_or(&Value::Null);
    if let Some(code) = data.get("code").and_then(Value::as_str) {
        let mapped = map_error_code(code);
        if mapped != "Request rejected by MyCamu." {
            return Err(format!("{mapped} [{code}]"));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::academics::DayTimetable;

    fn ctx(user_type: &str) -> SessionContext {
        SessionContext {
            stu_id: "S1".into(),
            in_id: "I1".into(),
            user_id: "U1".into(),
            student_name: "Jane Doe".into(),
            user_type: user_type.into(),
            tz_offset: 330,
            hstle_req: "true".into(),
            pr_id: "PR1".into(),
            cr_id: "CR1".into(),
            ac_yr: "2026".into(),
            dept_id: "D1".into(),
            sem_id: "SEM5".into(),
            sec_id: "SECA".into(),
            ..SessionContext::default()
        }
    }

    fn enterprises(domain: Value) -> Value {
        json!({"data": {"domain": [{"code": "GENDER", "ccodes": [{"code": "M", "text": "Male"}]}, domain]}})
    }

    #[test]
    fn parses_leave_types_from_ccodes_and_langs() {
        let out = enterprises(json!({
            "code": "STUD_LEAVE_TYPE",
            "ccodes": [
                {"code": "ML", "text": "Medical Leave"},
                {"code": "OLD", "text": "Old type", "StFl": "D"},
                {"code": "OD", "text": "On Duty", "StFl": "A"}
            ],
            "langs": [{"ccodes": [{"code": "IGNORED", "text": "x"}]}]
        }));
        let types = parse_leave_types(&out).unwrap();
        assert_eq!(types.iter().map(|t| t.code.as_str()).collect::<Vec<_>>(), ["ML", "OD"], "StFl D skipped");
        assert_eq!(types[default_leave_index(&types)].code, "OD");
        assert_eq!(types[1].label(), "On Duty");

        // Empty ccodes → langs[0].ccodes.
        let out = enterprises(json!({
            "code": "STUD_LEAVE_TYPE", "ccodes": [],
            "langs": [{"ccodes": [
                {"code": "CL", "text": "Casual"},
                {"code": "DUTY", "text": "On Duty (Sports)"},
                {"code": "X", "text": "Gone", "StFl": "d"}
            ]}]
        }));
        let types = parse_leave_types(&out).unwrap();
        assert_eq!(types.len(), 2);
        assert_eq!(types[default_leave_index(&types)].code, "DUTY", "\"on duty\" text");

        // OD as a word, not a substring ("Blood donation" must not match).
        let t = |c: &str, x: &str| LeaveType { code: c.into(), text: x.into() };
        let types = vec![t("BD", "Blood donation"), t("ODL", "OD Leave")];
        assert_eq!(default_leave_index(&types), 1);
        assert_eq!(default_leave_index(&[t("ML", "Medical"), t("CL", "Casual")]), 0, "fallback: first");
        assert_eq!(default_leave_index(&[]), 0);

        // Missing domain / errors.
        assert!(parse_leave_types(&json!({"data": {"domain": []}})).unwrap().is_empty());
        assert!(parse_leave_types(&json!({"data": null})).unwrap().is_empty());
        assert_eq!(
            parse_leave_types(&json!({"errors": {"message": "Session expired"}})).unwrap_err(),
            "Leave types failed: Session expired"
        );
        assert_eq!(leave_types_body(&ctx("student")), json!({"InId": "I1"}));
    }

    pub fn uniq_periods_output() -> Value {
        json!({"data": [{"Periods": [
            {"_id": "P3", "PerNm": "Period 3", "FrTime": "11:00 AM", "ToTime": "11:50 AM", "SubID": "sub-os", "SubNa": "Operating Systems"},
            {"_id": "P1", "PerNm": "9:00 AM - 9:50 AM"},
            {"_id": "P2", "PerNm": "Period 2", "start": "2026-12-15T10:00:00.000Z", "end": "2026-12-15T10:50:00.000Z", "SubNa": "Discrete Maths"},
            {"_id": "P5", "PerNm": "Period 5", "FrTime": "14:00", "ToTime": "14:50", "SubNa": "Lab"},
            {"_id": "P6", "PerNm": "Period 6", "FrTime": "14:50", "ToTime": "15:40", "SubNa": "Lab"}
        ]}]})
    }

    fn entry(v: Value) -> AttendanceLogEntry {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn parses_unique_periods_and_matches_log_entries() {
        let periods = DayTimetable::from_output(&uniq_periods_output()).unwrap().periods;
        let ids: Vec<&str> = periods.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["P1", "P2", "P3", "P5", "P6"], "sorted by start (PerNm time range parsed)");
        assert_eq!(periods[0].slot_label(), "9:00 – 9:50 AM");
        assert_eq!(periods[2].subject_id, "sub-os");
        let picked = |(v, how): (Vec<usize>, MatchHow)| (v.iter().map(|&i| periods[i].id.clone()).collect::<Vec<_>>(), how);

        // 1. PerId wins over time.
        let e = entry(json!({"ForDate": "2026-12-15", "FrTime": "9:00 AM", "ToTime": "9:50 AM", "PerId": "P3"}));
        assert_eq!(picked(match_periods(&periods, &e, "")), (vec!["P3".into()], MatchHow::Id));
        // Unknown PerId → falls back to time; ISO times work too.
        let e = entry(json!({"FrTime": "2026-12-15T10:00:00.000Z", "ToTime": "2026-12-15T10:50:00.000Z", "PeriodId": "nope"}));
        assert_eq!(picked(match_periods(&periods, &e, "")), (vec!["P2".into()], MatchHow::Time));
        // 2. FrTime/ToTime against a `PerNm` time range.
        let e = entry(json!({"FrTime": "09:00 AM", "ToTime": "09:50 AM"}));
        assert_eq!(picked(match_periods(&periods, &e, "")), (vec!["P1".into()], MatchHow::Time));
        // A double (lab) class covers both its periods.
        let e = entry(json!({"FrTime": "2:00 PM", "ToTime": "3:40 PM"}));
        assert_eq!(picked(match_periods(&periods, &e, "")), (vec!["P5".into(), "P6".into()], MatchHow::Time));
        // Same start, different end.
        let e = entry(json!({"FrTime": "11:00 AM", "ToTime": "11:45 AM"}));
        assert_eq!(picked(match_periods(&periods, &e, "")), (vec!["P3".into()], MatchHow::Time));
        // 3. PerNm, then a unique subject.
        let e = entry(json!({"PerNm": "period 2"}));
        assert_eq!(picked(match_periods(&periods, &e, "")), (vec!["P2".into()], MatchHow::Name));
        let e = entry(json!({"FrTime": "7:00 AM"}));
        assert_eq!(picked(match_periods(&periods, &e, "Operating Systems")), (vec!["P3".into()], MatchHow::Name));
        // Ambiguous subject → user picks.
        assert_eq!(match_periods(&periods, &e, "Lab"), (vec![], MatchHow::None));
        // 4. The only period of the day.
        assert_eq!(match_periods(&periods[..1], &entry(json!({})), ""), (vec![0], MatchHow::OnlyPeriod));
        assert_eq!(match_periods(&[], &entry(json!({})), ""), (vec![], MatchHow::None));
    }

    #[test]
    fn day_periods_body_asks_for_unique_periods() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        assert_eq!(
            day_periods_body(&ctx("student"), d),
            json!({
                "PrID": "PR1", "CrID": "CR1", "AcYr": "2026", "DeptID": "D1", "SemID": "SEM5", "SecID": "SECA",
                "start": "2026-12-15", "end": "2026-12-15", "schdlTyp": "slctdSchdl", "getUniqPrds": true
            })
        );
    }

    #[test]
    fn builds_period_wise_od_payload() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let p = build_leave_payload(&ctx("student"), "OD", d, vec!["P3".into()], "  Hackathon at IIT  ");
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            json!({
                "PerTy": "Student", "PerId": "S1", "PerNm": "Jane Doe", "InId": "I1", "HstleReq": "true",
                "LvTy": "OD", "FrDt": "2026-12-15", "ToDt": "2026-12-15", "PtAb": "", "Sson": "",
                "periods": ["P3"], "Rson": "Hackathon at IIT", "Attachments": [], "GateOutPass": false,
                "loggedInId": "U1", "atcmnt": [], "timezoneOffSet": 330
            }),
            "student accounts send no Type/stuId"
        );
        let v = serde_json::to_value(build_leave_payload(&ctx("parent"), "ML", d, vec!["P5".into(), "P6".into()], "x"))
            .unwrap();
        assert_eq!(v["Type"], "parent");
        assert_eq!(v["stuId"], "S1");
        assert_eq!(v["LvTy"], "ML");
        assert_eq!(v["periods"], json!(["P5", "P6"]));
        assert_eq!(v["GateOutPass"], false);
        assert!(v.get("passTy").is_none() && v.get("frdt").is_none(), "no gate-pass fields");
    }

    #[test]
    fn fallback_leave_types_are_od_medical_and_leave() {
        let f = LeaveType::fallback();
        assert_eq!(f.iter().map(LeaveType::label).collect::<Vec<_>>(), ["OD", "Medical Leave", "Leave"]);
        assert_eq!(f[default_leave_index(&f)].code, "OD");
        assert_eq!(f[1].short(), "Medical Leave", "long codes show their label");
        assert_eq!(LeaveType::new("ML", "Medical Leave").short(), "ML");
        let server = vec![LeaveType::new("ML", "Medical Leave"), LeaveType::new("LV", "Leave")];
        assert_eq!(f[1].find_in(&server), Some(0), "by label");
        assert_eq!(f[2].find_in(&server), Some(1));
        assert_eq!(f[0].find_in(&server), None);
    }

    fn d(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
    }

    #[test]
    fn builds_full_half_and_period_wise_payloads() {
        let student = ctx("student");
        let full = serde_json::to_value(
            try_leave_payload(&student, "OD", d(17), d(19), &LeaveSpan::FullDay, " Robotics nationals ").unwrap(),
        )
        .unwrap();
        assert_eq!(
            full,
            json!({
                "PerTy": "Student", "PerId": "S1", "PerNm": "Jane Doe", "InId": "I1", "HstleReq": "true",
                "LvTy": "OD", "FrDt": "2026-12-17", "ToDt": "2026-12-19", "PtAb": "", "Sson": "",
                "periods": [], "Rson": "Robotics nationals", "Attachments": [], "GateOutPass": false,
                "loggedInId": "U1", "atcmnt": [], "timezoneOffSet": 330
            })
        );

        let half = LeaveSpan::HalfDay { date: d(18), session: Session::Pm };
        let v = serde_json::to_value(try_leave_payload(&student, "ML", d(17), d(19), &half, "fever").unwrap()).unwrap();
        assert_eq!((v["PtAb"].as_str(), v["Sson"].as_str(), v["periods"].clone()), (Some("2026-12-18"), Some("PM"), json!([])));
        assert!(v.get("Type").is_none() && v.get("stuId").is_none(), "student: no Type/stuId");

        let periods = LeaveSpan::Periods(vec!["P1".into(), "P2".into()]);
        let parent = ctx("parent");
        let v = serde_json::to_value(try_leave_payload(&parent, "OD", d(17), d(17), &periods, "fest").unwrap()).unwrap();
        assert_eq!((v["PtAb"].as_str(), v["Sson"].as_str()), (Some(""), Some("")));
        assert_eq!(v["periods"], json!(["P1", "P2"]));
        assert_eq!((v["Type"].as_str(), v["stuId"].as_str(), v["loggedInId"].as_str()), (Some("parent"), Some("S1"), Some("U1")));
        let v = serde_json::to_value(try_leave_payload(&parent, "LV", d(17), d(17), &half_on(17), "x").unwrap()).unwrap();
        assert_eq!((v["Type"].as_str(), v["Sson"].as_str()), (Some("parent"), Some("AM")));
        assert!(!leave_payload(&parent, "OD", d(17), d(17), &LeaveSpan::FullDay, "x").gate_out_pass);
    }

    fn half_on(day: u32) -> LeaveSpan {
        LeaveSpan::HalfDay { date: d(day), session: Session::Am }
    }

    #[test]
    fn validates_leave_requests() {
        let ok = |from, to, span: &LeaveSpan, reason| validate_leave("OD", from, to, span, reason);
        assert!(ok(d(17), d(17), &LeaveSpan::FullDay, "x").is_ok());
        assert!(ok(d(18), d(17), &LeaveSpan::FullDay, "x").unwrap_err().contains("Start date"));
        assert!(ok(d(17), d(17), &LeaveSpan::FullDay, "   ").unwrap_err().contains("reason"));
        assert!(validate_leave(" ", d(17), d(17), &LeaveSpan::FullDay, "x").unwrap_err().contains("leave type"));
        // Half day: PtAb within FrDt..=ToDt (inclusive at both ends).
        assert!(ok(d(17), d(19), &half_on(17), "x").is_ok());
        assert!(ok(d(17), d(19), &half_on(19), "x").is_ok());
        assert!(ok(d(17), d(19), &half_on(16), "x").unwrap_err().contains("between Start and End"));
        assert!(ok(d(17), d(19), &half_on(20), "x").is_err());
        // Period-wise: ≥ 1 period, none without an id.
        assert!(ok(d(17), d(17), &LeaveSpan::Periods(vec![]), "x").unwrap_err().contains("at least one period"));
        assert!(ok(d(17), d(17), &LeaveSpan::Periods(vec!["".into()]), "x").unwrap_err().contains("without an id"));
        assert!(ok(d(17), d(17), &LeaveSpan::Periods(vec!["P1".into()]), "x").is_ok());
        assert!(try_leave_payload(&ctx("student"), "OD", d(17), d(17), &LeaveSpan::Periods(vec![]), "x").is_err());
        // Scopes & sessions cycle.
        assert_eq!(LeaveScope::FullDay.cycle(1), LeaveScope::HalfDay);
        assert_eq!(LeaveScope::FullDay.cycle(-1), LeaveScope::PeriodWise);
        assert_eq!(Session::Am.toggle().code(), "PM");
    }

    #[test]
    fn range_periods_body_and_unique_periods() {
        assert_eq!(
            range_periods_body(&ctx("student"), d(17), d(19)),
            json!({
                "PrID": "PR1", "CrID": "CR1", "AcYr": "2026", "DeptID": "D1", "SemID": "SEM5", "SecID": "SECA",
                "start": "2026-12-17", "end": "2026-12-19", "schdlTyp": "slctdSchdl", "getUniqPrds": true
            })
        );
        let out = json!({"data": [
            {"Periods": [{"_id": "P2", "PerNm": "Period 2", "FrTime": "10:00 AM", "ToTime": "10:50 AM"},
                         {"_id": "P1", "PerNm": "Period 1", "FrTime": "9:00 AM", "ToTime": "9:50 AM"}]},
            {"Periods": [{"_id": "P1", "PerNm": "Period 1", "FrTime": "9:00 AM"}, {"_id": "P9", "FrTime": "3:00 PM"}]},
            {"Holiday": []}
        ]});
        let ids: Vec<String> = parse_unique_periods(&out).unwrap().into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["P1", "P2", "P9"], "merged across days, de-duplicated, sorted");
        assert!(parse_unique_periods(&json!({"data": null})).unwrap().is_empty());
        assert!(parse_unique_periods(&json!({"errors": {"message": "nope"}})).is_err());
    }

    #[test]
    fn leave_records_status_cancel_and_words() {
        let rec: LeaveRecord = serde_json::from_value(json!({
            "_id": "L1", "refId": "REF9", "LvTy": "OD", "start": "2026-12-17T00:00:00.000Z",
            "end": "2026-12-19T00:00:00.000Z", "Rson": "Hackathon", "Stus": "Submitted",
            "rejctRsn": null, "CancelBool": true, "isGatepass": false, "extra": {"x": 1}
        }))
        .unwrap();
        assert_eq!((rec.start_date(), rec.end_date()), (Some(d(17)), Some(d(19))));
        assert_eq!(rec.range_words(), "Thu 17 – Sat 19 Dec");
        assert_eq!(rec.status_kind(), LeaveStatus::Submitted);
        assert!(rec.can_cancel());
        assert_eq!(rec.cancel_path(), "/api/Leave/changeStus/L1/REF9");
        let with = |status: &str, cancel: bool| LeaveRecord { status: status.into(), cancel_bool: cancel, ..rec.clone() };
        assert!(!with("Cancelled", true).can_cancel());
        assert!(!with("Approved", true).can_cancel());
        assert!(!with("Submitted", false).can_cancel(), "CancelBool false");
        assert!(with("Rejected", true).can_cancel(), "only Cancelled/Approved are excluded");
        assert!(!LeaveRecord { id: String::new(), ..rec.clone() }.can_cancel());
        for (raw, kind) in [
            ("SUB", LeaveStatus::Submitted),
            ("", LeaveStatus::Submitted),
            ("APPRVD", LeaveStatus::Approved),
            ("rejected", LeaveStatus::Rejected),
            ("CNCL", LeaveStatus::Cancelled),
            ("On hold", LeaveStatus::Other),
        ] {
            assert_eq!(LeaveStatus::from_raw(raw), kind, "{raw}");
        }
        // FrDt/ToDt aliases, a single day, and a month boundary.
        let one: LeaveRecord = serde_json::from_value(json!({"FrDt": "2026-12-17", "CancelBool": "true"})).unwrap();
        assert_eq!((one.range_words(), one.cancel_bool), ("Thu 17 Dec".to_string(), true));
        assert_eq!(range_words(d(31), NaiveDate::from_ymd_opt(2027, 1, 2).unwrap()), "Thu 31 Dec – Sat 02 Jan");

        assert!(parse_cancel_response(&json!({"data": {"message": "done"}})).is_ok());
        assert_eq!(parse_cancel_response(&json!({"errors": [{"message": "Not allowed"}]})).unwrap_err(), "Not allowed");
        assert!(parse_cancel_response(&json!({"data": {"code": "DUPLICATE_STATUS"}})).unwrap_err().contains("already updated"));
    }

    #[test]
    fn parses_apply_responses() {
        assert_eq!(parse_apply_response(&json!({"data": {"_id": "LV1"}})).unwrap(), "LV1");
        assert!(parse_apply_response(&json!({"data": {"code": "ONLY_GATEPASS_CRTD"}})).is_ok());
        let err = parse_apply_response(&json!({"data": {"code": "DAY_IS_HOLIDAY"}})).unwrap_err();
        assert_eq!(err, "Cannot apply on a holiday. [DAY_IS_HOLIDAY]");
        let err = parse_apply_response(&json!({"data": {"code": "LEAVE_CANNOT_BE_APPLIED_ATTENDANCE_PRESENT"}}));
        assert!(err.unwrap_err().contains("already marked present"));
        let err = parse_apply_response(&json!({"data": {"code": "SOMETHING_NEW", "message": "Try later"}}));
        assert_eq!(err.unwrap_err(), "Try later [SOMETHING_NEW]");
        let err = parse_apply_response(&json!({
            "data": null,
            "errors": {"message": "Leave already exists for the selected period", "dupPeriod": [{"PerNm": "Period 3", "_id": "P3"}]}
        }));
        assert_eq!(err.unwrap_err(), "Leave already exists for the selected period (already applied: Period 3)");
        let err = parse_apply_response(&json!({"errors": [{"message": "Session expired"}]}));
        assert_eq!(err.unwrap_err(), "Session expired");
        let err = parse_apply_response(&json!({"data": {"dupPeriod": ["P3"]}}));
        assert_eq!(err.unwrap_err(), "Leave already applied for this period (already applied: P3)");
        assert!(parse_apply_response(&json!({"data": {}})).unwrap_err().starts_with("Unexpected"));
    }
}
