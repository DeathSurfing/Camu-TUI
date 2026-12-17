//! Timetable & attendance data from MyCamu, plus the pure math the views need.
//!
//! MyCamu's JSON is loosely typed (numbers arrive as ints, floats or strings; strings
//! are sometimes `null`), so every field here deserializes leniently and defaults.

use crate::api::parse_flexible_time;
use chrono::{Datelike, NaiveDate, NaiveTime, Timelike};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

// ───────────────────────────── lenient serde helpers ─────────────────────────────

/// Best-effort string from any JSON value (`null` → "", numbers → text, arrays joined).
pub fn value_to_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Array(items) => items
            .iter()
            .map(value_to_string)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        Value::Object(map) => ["Nm", "Name", "name", "title", "LocNm", "StaffNm", "FNa"]
            .iter()
            .find_map(|k| map.get(*k).map(value_to_string).filter(|s| !s.is_empty()))
            .unwrap_or_default(),
    }
}

fn value_to_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().trim_end_matches('%').trim().parse().ok(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
    .filter(|f| f.is_finite())
}

fn value_to_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "y" | "p"),
        _ => false,
    }
}

pub(crate) fn de_str<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(value_to_string(&Value::deserialize(d)?))
}

fn de_f64<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(value_to_f64(&Value::deserialize(d)?).unwrap_or(0.0))
}

fn de_opt_f64<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Ok(value_to_f64(&Value::deserialize(d)?))
}

fn de_u32<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    Ok(value_to_f64(&Value::deserialize(d)?)
        .map(|f| f.max(0.0).round().min(u32::MAX as f64) as u32)
        .unwrap_or(0))
}

pub(crate) fn de_bool<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(value_to_bool(&Value::deserialize(d)?))
}

fn de_vec<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = Value::deserialize(d)?;
    Ok(match v {
        Value::Array(items) => items.into_iter().filter_map(|i| serde_json::from_value(i).ok()).collect(),
        Value::Object(_) => serde_json::from_value(v).ok().into_iter().collect(),
        _ => Vec::new(),
    })
}

/// Fails with the server's message when `output.errors` is set.
pub fn check_errors(output: &Value, what: &str) -> Result<(), String> {
    match output.get("errors") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Array(a)) if a.is_empty() => Ok(()),
        Some(errs) => {
            let msg = errs
                .as_array()
                .and_then(|a| a.first())
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| errs.to_string());
            Err(format!("{what} failed: {msg}"))
        }
    }
}

// ───────────────────────────── clock helpers ─────────────────────────────

/// Wall-clock time from an ISO timestamp (`2026-12-17T09:00:00.000Z` → 09:00), with no
/// timezone shift — MyCamu stores local times with a literal `Z`.
pub fn iso_wall_clock(s: &str) -> Option<NaiveTime> {
    let (_, rest) = s.trim().split_once('T')?;
    let hm = rest.get(..5)?;
    NaiveTime::parse_from_str(hm, "%H:%M").ok()
}

/// Parses `09:00 AM`, `9:00`, `13:30` or an ISO timestamp.
pub fn parse_clock(s: &str) -> Option<NaiveTime> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if s.contains('T') {
        return iso_wall_clock(s);
    }
    parse_flexible_time(s).ok()
}

/// `9:00 AM`.
pub fn fmt_clock(t: NaiveTime) -> String {
    t.format("%-I:%M %p").to_string()
}

/// `9:00 – 9:50 AM` (shared meridiem) or `11:30 AM – 12:20 PM`.
pub fn fmt_range(start: NaiveTime, end: NaiveTime) -> String {
    let same_half = (start.hour() < 12) == (end.hour() < 12);
    if same_half {
        format!("{} – {}", start.format("%-I:%M"), fmt_clock(end))
    } else {
        format!("{} – {}", fmt_clock(start), fmt_clock(end))
    }
}

/// `50m`, `1h`, `1h 30m`.
pub fn fmt_minutes(mins: i64) -> String {
    let (h, m) = (mins / 60, mins % 60);
    match (h, m) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// The first 10 chars of an ISO-ish date (`2026-12-17T…`), or `DD-MM-YYYY` / `DD/MM/YYYY`.
pub fn parse_day(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    if let Some(d) = s.get(..10).and_then(|p| NaiveDate::parse_from_str(p, "%Y-%m-%d").ok()) {
        return Some(d);
    }
    ["%d-%m-%Y", "%d/%m/%Y", "%d-%b-%Y"]
        .iter()
        .find_map(|f| NaiveDate::parse_from_str(s.get(..s.len().min(11)).unwrap_or(s).trim(), f).ok())
}

// ───────────────────────────── timetable ─────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Period {
    /// Period id (`_id`): what `/api/Leave/crtLv` expects in `periods`.
    #[serde(rename = "_id", default, deserialize_with = "de_str")]
    pub id: String,
    #[serde(rename = "SubID", alias = "SubId", default, deserialize_with = "de_str")]
    pub subject_id: String,
    #[serde(rename = "SubNa", default, deserialize_with = "de_str")]
    pub subject: String,
    #[serde(rename = "CrName", default, deserialize_with = "de_str")]
    pub course: String,
    #[serde(rename = "PerNm", default, deserialize_with = "de_str")]
    pub period_name: String,
    #[serde(default, deserialize_with = "de_str")]
    pub start: String,
    #[serde(default, deserialize_with = "de_str")]
    pub end: String,
    #[serde(rename = "FrTime", default, deserialize_with = "de_str")]
    pub fr_time: String,
    #[serde(rename = "ToTime", default, deserialize_with = "de_str")]
    pub to_time: String,
    #[serde(rename = "StaffNm", default, deserialize_with = "de_str")]
    pub staff: String,
    #[serde(rename = "Location", default, deserialize_with = "de_str")]
    pub location: String,
    #[serde(rename = "subChaptr", default, deserialize_with = "de_str")]
    pub topic: String,
    #[serde(rename = "isAttendanceSaved", default, deserialize_with = "de_bool")]
    pub attendance_saved: bool,
    #[serde(rename = "StFl", default, deserialize_with = "de_str")]
    pub status_flag: String,
}

impl Period {
    pub fn start_time(&self) -> Option<NaiveTime> {
        iso_wall_clock(&self.start).or_else(|| parse_clock(&self.fr_time))
    }

    pub fn end_time(&self) -> Option<NaiveTime> {
        iso_wall_clock(&self.end).or_else(|| parse_clock(&self.to_time))
    }

    /// Length in minutes, when both ends are known and ordered.
    pub fn duration_min(&self) -> Option<i64> {
        let (s, e) = (self.start_time()?, self.end_time()?);
        let mins = (e - s).num_minutes();
        (mins > 0).then_some(mins)
    }

    pub fn is_cancelled(&self) -> bool {
        self.status_flag.eq_ignore_ascii_case("C")
    }

    /// Subject, falling back to the course name.
    pub fn title(&self) -> &str {
        if !self.subject.is_empty() {
            &self.subject
        } else if !self.course.is_empty() {
            &self.course
        } else {
            "Untitled period"
        }
    }

    /// `Faculty · Room · Topic` (only the parts that exist).
    pub fn details(&self) -> String {
        [&self.staff, &self.location, &self.topic]
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// `start ≤ now < end`.
    pub fn contains(&self, now: NaiveTime) -> bool {
        matches!((self.start_time(), self.end_time()), (Some(s), Some(e)) if s <= now && now < e)
    }

    /// Start/end for matching: `start`/`end`, `FrTime`/`ToTime`, else a `PerNm` such as
    /// `11:00 AM - 11:50 AM` (what `getUniqPrds` periods are often named).
    pub fn slot(&self) -> (Option<NaiveTime>, Option<NaiveTime>) {
        let named = parse_clock_range(&self.period_name);
        (
            self.start_time().or(named.map(|r| r.0)),
            self.end_time().or(named.map(|r| r.1)),
        )
    }

    /// `11:00 – 11:50 AM`, or the period name when no times are known.
    pub fn slot_label(&self) -> String {
        match self.slot() {
            (Some(s), Some(e)) => fmt_range(s, e),
            (Some(s), None) => fmt_clock(s),
            _ => self.period_name.clone(),
        }
    }
}

/// `11:00 AM - 11:50 AM`, `9:00–9:50`, `13:00 to 13:50` → both ends.
pub fn parse_clock_range(s: &str) -> Option<(NaiveTime, NaiveTime)> {
    let s = s.trim();
    for sep in [" to ", "–", "—", "-"] {
        if let Some((a, b)) = s.split_once(sep)
            && let (Some(a), Some(b)) = (parse_clock(a), parse_clock(b))
        {
            return Some((a, b));
        }
    }
    None
}

/// Hour and minute only, so `11:00:00` and `11:00` compare equal.
pub fn hm(t: NaiveTime) -> (u32, u32) {
    (t.hour(), t.minute())
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Holiday {
    #[serde(default, deserialize_with = "de_str")]
    pub title: String,
    #[serde(rename = "eTy", default, deserialize_with = "de_str")]
    pub event_type: String,
    #[serde(rename = "WrkngTyp", default, deserialize_with = "de_str")]
    pub working_type: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DayTimetable {
    pub periods: Vec<Period>,
    pub holidays: Vec<Holiday>,
}

#[derive(Debug, Default, Deserialize)]
struct RawDay {
    #[serde(rename = "Periods", default, deserialize_with = "de_vec")]
    periods: Vec<Period>,
    #[serde(rename = "Holiday", default, deserialize_with = "de_vec")]
    holidays: Vec<Holiday>,
}

/// Where the current time sits in a day's schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Highlight {
    Now(usize),
    Next(usize),
}

impl DayTimetable {
    /// Parses `/api/Timetable/get`'s `output` (`data[0].Periods` / `data[0].Holiday`).
    pub fn from_output(output: &Value) -> Result<Self, String> {
        check_errors(output, "Timetable")?;
        let data = output.get("data").unwrap_or(&Value::Null);
        let first = match data {
            Value::Array(items) => items.first().cloned().unwrap_or(Value::Null),
            Value::Object(_) => data.clone(),
            _ => Value::Null,
        };
        let raw: RawDay = if first.is_null() {
            RawDay::default()
        } else {
            serde_json::from_value(first).map_err(|e| format!("Unexpected timetable data: {e}"))?
        };
        let mut periods = raw.periods;
        periods.sort_by_key(|p| p.start_time().unwrap_or(NaiveTime::MIN));
        let holidays = raw
            .holidays
            .into_iter()
            .filter(|h| !h.title.is_empty() || !h.event_type.is_empty())
            .collect();
        Ok(Self { periods, holidays })
    }

    pub fn is_holiday(&self) -> bool {
        !self.holidays.is_empty()
    }

    pub fn active_periods(&self) -> impl Iterator<Item = &Period> {
        self.periods.iter().filter(|p| !p.is_cancelled())
    }

    pub fn attended(&self) -> usize {
        self.active_periods().filter(|p| p.attendance_saved).count()
    }

    pub fn total_minutes(&self) -> i64 {
        self.active_periods().filter_map(Period::duration_min).sum()
    }

    /// The running class, else the next one later today (cancelled periods are skipped).
    pub fn highlight(&self, now: NaiveTime) -> Option<Highlight> {
        let live = |p: &&Period| !p.is_cancelled();
        if let Some(i) = self.periods.iter().position(|p| live(&p) && p.contains(now)) {
            return Some(Highlight::Now(i));
        }
        self.periods
            .iter()
            .position(|p| live(&p) && p.start_time().is_some_and(|s| s > now))
            .map(Highlight::Next)
    }
}

// ───────────────────────────── weekly timetable ─────────────────────────────

/// The Monday of `date`'s week (weeks run Monday → Sunday).
pub fn week_monday(date: NaiveDate) -> NaiveDate {
    date - chrono::Duration::days(date.weekday().num_days_from_monday() as i64)
}

/// Seconds dropped, so `09:00:00` and `09:00` land in the same grid row.
fn minute_of(t: NaiveTime) -> NaiveTime {
    NaiveTime::from_hms_opt(t.hour(), t.minute(), 0).unwrap_or(t)
}

/// One scheduled class from the weekly (`showCurWeek`) timetable.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WeekClass {
    #[serde(rename = "_id", default, deserialize_with = "de_str")]
    pub id: String,
    #[serde(default, deserialize_with = "de_str")]
    pub start: String,
    #[serde(default, deserialize_with = "de_str")]
    pub end: String,
    #[serde(rename = "FrTime", default, deserialize_with = "de_str")]
    pub fr_time: String,
    #[serde(rename = "ToTime", default, deserialize_with = "de_str")]
    pub to_time: String,
    #[serde(default, deserialize_with = "de_str")]
    pub title: String,
    #[serde(rename = "SubNa", default, deserialize_with = "de_str")]
    pub subject: String,
    #[serde(rename = "StFl", default, deserialize_with = "de_str")]
    pub status_flag: String,
    #[serde(rename = "Location", default, deserialize_with = "de_str")]
    pub location: String,
    #[serde(rename = "StaffNm", default, deserialize_with = "de_str")]
    pub staff: String,
}

impl WeekClass {
    pub fn date(&self) -> Option<NaiveDate> {
        parse_day(&self.start).or_else(|| parse_day(&self.end))
    }

    /// `FrTime`, else the time part of `start`.
    pub fn start_time(&self) -> Option<NaiveTime> {
        parse_clock(&self.fr_time).or_else(|| iso_wall_clock(&self.start)).map(minute_of)
    }

    /// `ToTime`, else the time part of `end`.
    pub fn end_time(&self) -> Option<NaiveTime> {
        parse_clock(&self.to_time).or_else(|| iso_wall_clock(&self.end)).map(minute_of)
    }

    /// `title`, falling back to `SubNa`.
    pub fn display_title(&self) -> &str {
        if !self.title.is_empty() {
            &self.title
        } else if !self.subject.is_empty() {
            &self.subject
        } else {
            "Untitled class"
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.status_flag.eq_ignore_ascii_case("C")
    }

    /// `start ≤ now < end` on the class's own day.
    pub fn is_live(&self, now: chrono::NaiveDateTime) -> bool {
        !self.is_cancelled()
            && self.date() == Some(now.date())
            && matches!((self.start_time(), self.end_time()), (Some(s), Some(e)) if s <= now.time() && now.time() < e)
    }
}

/// A holiday / all-day event (`data[2]`), spanning `start..=end`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
struct RawWeekHoliday {
    #[serde(default, deserialize_with = "de_str")]
    start: String,
    #[serde(default, deserialize_with = "de_str")]
    end: String,
    #[serde(default, deserialize_with = "de_str")]
    title: String,
}

/// One day of a holiday, already clamped to the week.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DayHoliday {
    pub date: NaiveDate,
    pub title: String,
}

/// A grid row: every class starting at `start` (its label uses the shortest `end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeekSlot {
    pub start: Option<NaiveTime>,
    pub end: Option<NaiveTime>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WeekTimetable {
    pub monday: NaiveDate,
    /// Primary + secondary classes, sorted by day then start time.
    pub classes: Vec<WeekClass>,
    pub holidays: Vec<DayHoliday>,
}

/// The objects in one `data[i]` element (`null` / missing → none, a lone object → one).
fn week_items<T: serde::de::DeserializeOwned>(v: Option<&Value>) -> Vec<T> {
    match v {
        Some(Value::Array(items)) => items.iter().filter_map(|i| serde_json::from_value(i.clone()).ok()).collect(),
        Some(o @ Value::Object(_)) => serde_json::from_value(o.clone()).ok().into_iter().collect(),
        _ => Vec::new(),
    }
}

impl WeekTimetable {
    /// Parses `/api/Timetable/get` (`showCurWeek`): `output.data = [primary, secondary, holidays]`.
    pub fn from_output(output: &Value, monday: NaiveDate) -> Result<Self, String> {
        check_errors(output, "Weekly timetable")?;
        let data = match output.get("data") {
            Some(Value::Array(a)) => a.as_slice(),
            _ => &[],
        };
        let sunday = monday + chrono::Duration::days(6);
        let mut classes: Vec<WeekClass> = Vec::new();
        for c in week_items::<WeekClass>(data.first()).into_iter().chain(week_items(data.get(1))) {
            if c.date().is_none() {
                continue;
            }
            let dup = classes.iter().any(|o| {
                if !c.id.is_empty() {
                    o.id == c.id
                } else {
                    o.id.is_empty()
                        && o.date() == c.date()
                        && o.start_time() == c.start_time()
                        && o.display_title() == c.display_title()
                }
            });
            if !dup {
                classes.push(c);
            }
        }
        classes.sort_by_key(|c| (c.date(), c.start_time().is_none(), c.start_time()));

        let mut holidays = Vec::new();
        for h in week_items::<RawWeekHoliday>(data.get(2)) {
            let Some(from) = parse_day(&h.start) else {
                continue;
            };
            let to = parse_day(&h.end).filter(|e| *e > from).unwrap_or(from);
            let title = if h.title.is_empty() { "Holiday".to_string() } else { h.title };
            let (lo, hi) = (from.max(monday), to.min(sunday));
            let mut d = lo;
            while d <= hi {
                if !holidays.iter().any(|x: &DayHoliday| x.date == d && x.title == title) {
                    holidays.push(DayHoliday { date: d, title: title.clone() });
                }
                d += chrono::Duration::days(1);
            }
        }
        holidays.sort_by_key(|h| h.date);
        Ok(Self { monday, classes, holidays })
    }

    pub fn sunday(&self) -> NaiveDate {
        self.monday + chrono::Duration::days(6)
    }

    pub fn classes_on(&self, date: NaiveDate) -> impl Iterator<Item = &WeekClass> {
        self.classes.iter().filter(move |c| c.date() == Some(date))
    }

    pub fn holidays_on(&self, date: NaiveDate) -> impl Iterator<Item = &DayHoliday> {
        self.holidays.iter().filter(move |h| h.date == date)
    }

    pub fn is_holiday(&self, date: NaiveDate) -> bool {
        self.holidays_on(date).next().is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.classes.is_empty() && self.holidays.is_empty()
    }

    /// Classes that aren't cancelled.
    pub fn class_count(&self) -> usize {
        self.classes.iter().filter(|c| !c.is_cancelled()).count()
    }

    pub fn cancelled_count(&self) -> usize {
        self.classes.len() - self.class_count()
    }

    /// Distinct holiday days in the week.
    pub fn holiday_days(&self) -> usize {
        let mut days: Vec<NaiveDate> = self.holidays.iter().map(|h| h.date).collect();
        days.dedup();
        days.len()
    }

    /// Grid rows: one per distinct start time, sorted (classes without a time go last).
    pub fn slots(&self) -> Vec<WeekSlot> {
        let mut out: Vec<WeekSlot> = Vec::new();
        for c in &self.classes {
            let (start, end) = (c.start_time(), c.end_time());
            match out.iter_mut().find(|s| s.start == start) {
                Some(s) => {
                    if end.is_some() && (s.end.is_none() || end < s.end) {
                        s.end = end;
                    }
                }
                None => out.push(WeekSlot { start, end }),
            }
        }
        out.sort_by_key(|s| (s.start.is_none(), s.start));
        out
    }

    /// The classes in one grid cell.
    pub fn cell(&self, date: NaiveDate, slot: &WeekSlot) -> Vec<&WeekClass> {
        self.classes_on(date).filter(|c| c.start_time() == slot.start).collect()
    }

    /// Monday–Saturday, plus Sunday when it has a class or holiday or is the selected day.
    pub fn visible_days(&self, selected: NaiveDate) -> Vec<NaiveDate> {
        let sun = self.sunday();
        let with_sunday =
            selected == sun || self.classes_on(sun).next().is_some() || self.is_holiday(sun);
        let n = if with_sunday { 7 } else { 6 };
        (0..n).map(|i| self.monday + chrono::Duration::days(i)).collect()
    }
}

// ───────────────────────────── attendance ─────────────────────────────

#[cfg(test)]
pub const DEFAULT_MIN_ATTENDANCE: f64 = 75.0;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SubjectAttendance {
    #[serde(rename = "SubjCd", default, deserialize_with = "de_str")]
    pub code: String,
    #[serde(rename = "SubjNm", default, deserialize_with = "de_str")]
    pub name: String,
    #[serde(rename = "SubjId", alias = "SubID", alias = "SubjID", default, deserialize_with = "de_str")]
    pub id: String,
    #[serde(rename = "OvrAllPrcntg", default, deserialize_with = "de_f64")]
    pub percent: f64,
    #[serde(default, deserialize_with = "de_u32")]
    pub pnt: u32,
    #[serde(default, deserialize_with = "de_u32")]
    pub all: u32,
}

impl SubjectAttendance {
    /// Present/total when known, else the server's percentage.
    pub fn pct(&self) -> f64 {
        if self.all > 0 {
            self.pnt as f64 * 100.0 / self.all as f64
        } else {
            self.percent
        }
    }

    pub fn margin(&self, min_pct: f64) -> Margin {
        attendance_margin(self.pnt, self.all, min_pct)
    }

    pub fn label(&self) -> &str {
        if !self.name.is_empty() { &self.name } else { &self.code }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct SubjectRef {
    #[serde(rename = "SubjCd", default, deserialize_with = "de_str")]
    code: String,
    #[serde(rename = "SubjNm", default, deserialize_with = "de_str")]
    name: String,
    #[serde(rename = "SubjId", alias = "SubID", alias = "SubjID", alias = "_id", default, deserialize_with = "de_str")]
    id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AttendanceSummary {
    #[serde(rename = "OvrAllPrcntg", default, deserialize_with = "de_f64")]
    pub overall_pct: f64,
    #[serde(rename = "OvrAllPCnt", default, deserialize_with = "de_u32")]
    pub overall_present: u32,
    #[serde(rename = "OvrAllCnt", default, deserialize_with = "de_u32")]
    pub overall_total: u32,
    #[serde(rename = "CurMnthPrcntg", default, deserialize_with = "de_f64")]
    pub month_pct: f64,
    #[serde(rename = "CurMPCnt", default, deserialize_with = "de_u32")]
    pub month_present: u32,
    #[serde(rename = "CurMCnt", default, deserialize_with = "de_u32")]
    pub month_total: u32,
    #[serde(rename = "minAttPer", default, deserialize_with = "de_opt_f64")]
    pub min_att_per: Option<f64>,
    #[serde(rename = "isPerAttPrst", default, deserialize_with = "de_bool")]
    pub is_per_att_prst: bool,
    #[serde(rename = "subjectList", default, deserialize_with = "de_vec")]
    pub subjects: Vec<SubjectAttendance>,
}

#[derive(Debug, Default, Deserialize)]
struct RawSubjectRefs {
    #[serde(rename = "aSubjectList", default, deserialize_with = "de_vec")]
    refs: Vec<SubjectRef>,
}

impl AttendanceSummary {
    /// Parses `/api/Attendance/getDtaForStupage`'s `output`.
    pub fn from_output(output: &Value) -> Result<Self, String> {
        check_errors(output, "Attendance")?;
        let data = match output.get("data") {
            Some(Value::Array(a)) => a.first().cloned().unwrap_or(Value::Null),
            Some(v) => v.clone(),
            None => Value::Null,
        };
        if !data.is_object() {
            return Ok(Self::default());
        }
        let mut summary: Self =
            serde_json::from_value(data.clone()).map_err(|e| format!("Unexpected attendance data: {e}"))?;
        let refs = serde_json::from_value::<RawSubjectRefs>(data).map(|r| r.refs).unwrap_or_default();
        for s in summary.subjects.iter_mut().filter(|s| s.id.is_empty()) {
            if let Some(r) = refs.iter().find(|r| {
                !r.id.is_empty()
                    && ((!s.code.is_empty() && r.code.eq_ignore_ascii_case(&s.code))
                        || (!s.name.is_empty() && r.name.eq_ignore_ascii_case(&s.name)))
            }) {
                s.id = r.id.clone();
            }
        }
        Ok(summary)
    }

    /// `minAttPer`, or 75% when the institute sends `null` / `0`.
    #[cfg(test)]
    pub fn min_pct(&self) -> f64 {
        self.min_att_per
            .filter(|m| *m > 0.0 && *m <= 100.0)
            .unwrap_or(DEFAULT_MIN_ATTENDANCE)
    }

    pub fn overall(&self) -> f64 {
        ratio_pct(self.overall_present, self.overall_total, self.overall_pct)
    }

    pub fn month(&self) -> f64 {
        ratio_pct(self.month_present, self.month_total, self.month_pct)
    }

    #[cfg(test)]
    pub fn below_target(&self) -> usize {
        self.below_target_for(self.min_pct())
    }

    pub fn below_target_for(&self, min: f64) -> usize {
        self.subjects
            .iter()
            .filter(|s| s.all > 0 && matches!(s.margin(min), Margin::Attend(_) | Margin::Unreachable))
            .count()
    }
}

/// The server's percentage when it sent one, else present/total.
fn ratio_pct(present: u32, total: u32, server: f64) -> f64 {
    if server > 0.0 || total == 0 {
        server
    } else {
        present as f64 * 100.0 / total as f64
    }
}

/// How much slack a subject has against the minimum attendance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Margin {
    /// No classes held yet.
    NoClasses,
    /// At or above target: this many consecutive absences keep you there (0 = on the edge).
    CanSkip(u32),
    /// Below target: this many consecutive presents bring you back.
    Attend(u32),
    /// Below a 100% target — no number of classes can recover it.
    Unreachable,
}

/// Safe-to-skip / classes-needed math.
///
/// * at/above target: largest `k` with `pnt / (all + k) ≥ min`
/// * below target: smallest `k` with `(pnt + k) / (all + k) ≥ min`
pub fn attendance_margin(pnt: u32, all: u32, min_pct: f64) -> Margin {
    if all == 0 {
        return Margin::NoClasses;
    }
    let m = (min_pct / 100.0).clamp(0.0, 1.0);
    let (p, a) = (pnt.min(all) as f64, all as f64);
    const EPS: f64 = 1e-9;
    if p + EPS >= m * a {
        if m <= 0.0 {
            return Margin::CanSkip(u32::MAX);
        }
        let k = (p / m - a + EPS).floor().max(0.0);
        return Margin::CanSkip(k.min(u32::MAX as f64) as u32);
    }
    if m >= 1.0 {
        return Margin::Unreachable;
    }
    let k = ((m * a - p) / (1.0 - m) - EPS).ceil().max(1.0);
    Margin::Attend(k.min(u32::MAX as f64) as u32)
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AttendanceLogEntry {
    #[serde(rename = "ForDate", default, deserialize_with = "de_str")]
    pub for_date: String,
    #[serde(rename = "FrTime", default, deserialize_with = "de_str")]
    pub fr_time: String,
    #[serde(rename = "ToTime", default, deserialize_with = "de_str")]
    pub to_time: String,
    #[serde(default, deserialize_with = "de_bool")]
    pub present: bool,
    #[serde(rename = "LvTy", default, deserialize_with = "de_str")]
    pub leave_type: String,
    #[serde(rename = "LeaveSt", default, deserialize_with = "de_str")]
    pub leave_status: String,
    /// Period id, when the log carries one (`PerId` / `PeriodId`).
    #[serde(rename = "PerId", alias = "PeriodId", alias = "PerID", default, deserialize_with = "de_str")]
    pub period_id: String,
    #[serde(rename = "PerNm", default, deserialize_with = "de_str")]
    pub period_name: String,
}

impl AttendanceLogEntry {
    pub fn date(&self) -> Option<NaiveDate> {
        parse_day(&self.for_date)
    }

    /// `9:00 – 9:50 AM`, or whatever raw text the server sent.
    pub fn time_label(&self) -> String {
        match (parse_clock(&self.fr_time), parse_clock(&self.to_time)) {
            (Some(s), Some(e)) => fmt_range(s, e),
            (Some(s), None) => fmt_clock(s),
            _ => self.fr_time.clone(),
        }
    }

    /// Start/end of the class this entry records.
    pub fn slot(&self) -> (Option<NaiveTime>, Option<NaiveTime>) {
        (parse_clock(&self.fr_time), parse_clock(&self.to_time))
    }

    /// A leave/OD is attached and wasn't rejected or cancelled.
    pub fn has_active_leave(&self) -> bool {
        if self.leave_type.is_empty() && self.leave_status.is_empty() {
            return false;
        }
        let st = self.leave_status.to_ascii_lowercase();
        !["rej", "cncl", "cancel", "withdr", "declin"].iter().any(|x| st.starts_with(x))
    }

    /// An absent class with no active leave — the only kind an OD can be applied for.
    pub fn can_apply_od(&self) -> bool {
        !self.present && !self.has_active_leave()
    }

    /// `Medical · Approved` (empty when no leave is attached).
    pub fn leave_label(&self) -> String {
        [&self.leave_type, &self.leave_status]
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// Parses `/api/getAttendanceByAttTypAndSubj`'s `output` (newest first).
    pub fn list_from_output(output: &Value) -> Result<Vec<Self>, String> {
        check_errors(output, "Attendance log")?;
        let data = output.get("data").cloned().unwrap_or(Value::Null);
        let mut list: Vec<Self> = match data {
            Value::Array(items) => items.into_iter().filter_map(|i| serde_json::from_value(i).ok()).collect(),
            _ => Vec::new(),
        };
        list.sort_by(|a, b| {
            b.date()
                .cmp(&a.date())
                .then_with(|| parse_clock(&b.fr_time).cmp(&parse_clock(&a.fr_time)))
        });
        Ok(list)
    }
}

/// Attendance-log filter (`f` cycles it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogFilter {
    #[default]
    Absent,
    Present,
    All,
}

impl LogFilter {
    pub const ALL: [LogFilter; 3] = [LogFilter::Absent, LogFilter::Present, LogFilter::All];

    pub fn next(self) -> Self {
        match self {
            LogFilter::Absent => LogFilter::Present,
            LogFilter::Present => LogFilter::All,
            LogFilter::All => LogFilter::Absent,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LogFilter::Absent => "Absent",
            LogFilter::Present => "Present",
            LogFilter::All => "All",
        }
    }

    pub fn keeps(self, e: &AttendanceLogEntry) -> bool {
        match self {
            LogFilter::Absent => !e.present,
            LogFilter::Present => e.present,
            LogFilter::All => true,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub fn sample_timetable_output() -> Value {
        json!({
            "data": [{
                "Periods": [
                    {
                        "SubNa": "Operating Systems", "CrName": "B.Tech CSE", "PerNm": "Period 3",
                        "start": "2026-12-17T11:00:00.000Z", "end": "2026-12-17T11:50:00.000Z",
                        "StaffNm": "Dr. Meera Iyer", "Location": "LH-204", "subChaptr": "Deadlocks",
                        "isAttendanceSaved": false, "StFl": "A"
                    },
                    {
                        "SubNa": "Data Structures", "PerNm": "Period 1",
                        "start": "2026-12-17T09:00:00.000Z", "end": "2026-12-17T09:50:00.000Z",
                        "StaffNm": "Prof. Rao", "Location": "Lab 2", "subChaptr": null,
                        "isAttendanceSaved": true
                    },
                    {
                        "SubNa": "Discrete Maths", "PerNm": "Period 2",
                        "FrTime": "10:00 AM", "ToTime": "10:50 AM",
                        "StaffNm": "Dr. Sen", "StFl": "C"
                    },
                    {
                        "SubNa": "Compiler Design", "PerNm": "Period 5",
                        "start": "2026-12-17T14:00:00Z", "end": "2026-12-17T15:30:00Z",
                        "Location": {"Nm": "Seminar Hall"}
                    }
                ],
                "Holiday": []
            }]
        })
    }

    pub fn sample_attendance_output() -> Value {
        json!({
            "data": {
                "OvrAllPrcntg": 84.21, "OvrAllPCnt": 128, "OvrAllCnt": 152,
                "CurMnthPrcntg": 88, "CurMPCnt": "22", "CurMCnt": 25.0,
                "minAttPer": null, "isPerAttPrst": true,
                "subjectList": [
                    {"SubjCd": "CS301", "SubjNm": "Data Structures", "SubjId": "sub-ds", "OvrAllPrcntg": 82.35, "pnt": 28, "all": 34},
                    {"SubjCd": "CS302", "SubjNm": "Operating Systems", "OvrAllPrcntg": "70.0", "pnt": 21, "all": 30},
                    {"SubjCd": "MA201", "SubjNm": "Discrete Maths", "SubjId": "sub-dm", "OvrAllPrcntg": 75, "pnt": 15, "all": 20},
                    {"SubjCd": "HS101", "SubjNm": "Professional Ethics", "SubjId": "sub-pe", "OvrAllPrcntg": 0, "pnt": 0, "all": 0}
                ],
                "aSubjectList": [
                    {"SubjCd": "CS302", "SubjNm": "Operating Systems", "SubjId": "sub-os"}
                ]
            }
        })
    }

    /// Week of Mon 14 – Sun 20 Dec 2026: classes on Mon/Tue/Thu/Sat (Thu has a cancelled one
    /// and a lab from the secondary array), a one-day holiday on Wed, a Fri–Sat event, a break
    /// that ends on Monday, and nothing on Sunday.
    pub fn sample_week_output() -> Value {
        json!({
            "data": [
                [
                    {"_id": "c1", "start": "2026-12-14T09:00:00.000Z", "end": "2026-12-14T09:50:00.000Z",
                     "FrTime": "09:00 AM", "ToTime": "09:50 AM", "title": "Data Structures", "SubNa": "DS",
                     "Location": "Lab 2", "StaffNm": "Prof. Rao"},
                    {"_id": "c2", "start": "2026-12-14T11:00:00.000Z", "end": "2026-12-14T11:50:00.000Z",
                     "title": "", "SubNa": "Operating Systems", "Location": "LH-204"},
                    {"_id": "c3", "start": "2026-12-15T10:00:00", "end": "2026-12-15T10:50:00",
                     "FrTime": "10:00", "ToTime": "10:50", "title": "Discrete Maths"},
                    {"_id": "c4", "start": "2026-12-17T09:00:00.000Z", "end": "2026-12-17T09:50:00.000Z",
                     "FrTime": "09:00 AM", "ToTime": "09:50 AM", "title": "Data Structures", "Location": "Lab 2"},
                    {"_id": "c5", "start": "2026-12-17T10:00:00.000Z", "end": "2026-12-17T10:50:00.000Z",
                     "FrTime": "10:00 AM", "ToTime": "10:50 AM", "title": "Discrete Maths", "StFl": "C"},
                    {"_id": "c6", "start": "2026-12-19T09:00:00.000Z", "end": "2026-12-19T09:50:00.000Z",
                     "title": "Saturday Seminar"},
                    {"start": null, "title": "No date — skipped"}
                ],
                [
                    {"_id": "c7", "start": "2026-12-17T14:00:00.000Z", "end": "2026-12-17T15:30:00.000Z",
                     "FrTime": "02:00 PM", "ToTime": "03:30 PM", "title": "Compiler Design Lab", "Location": "Seminar Hall"},
                    {"_id": "c4", "start": "2026-12-17T09:00:00.000Z", "title": "Data Structures (dup)"}
                ],
                [
                    {"start": "2026-12-16", "end": "2026-12-16", "title": "Founders' Day"},
                    {"start": "2026-12-18T00:00:00.000Z", "end": "2026-12-19T00:00:00.000Z", "title": "Tech Fest"},
                    {"start": "2026-12-11", "end": "2026-12-14", "title": "Winter Break"}
                ]
            ]
        })
    }

    fn mon() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 14).unwrap()
    }

    #[test]
    fn week_boundaries_run_monday_to_sunday() {
        let d = |n| NaiveDate::from_ymd_opt(2026, 12, n).unwrap();
        for day in 14..=20 {
            assert_eq!(week_monday(d(day)), d(14), "Dec {day}");
        }
        assert_eq!(week_monday(d(21)), d(21));
        assert_eq!(week_monday(d(13)), d(7));
        // Across a year boundary.
        assert_eq!(week_monday(NaiveDate::from_ymd_opt(2027, 1, 2).unwrap()), d(28));
    }

    #[test]
    fn parses_week_classes_holidays_and_slots() {
        let w = WeekTimetable::from_output(&sample_week_output(), mon()).unwrap();
        assert_eq!(w.monday, mon());
        assert_eq!(w.sunday(), NaiveDate::from_ymd_opt(2026, 12, 20).unwrap());
        // Primary + secondary merged, `_id` duplicates and undated entries dropped, sorted by day/time.
        let titles: Vec<&str> = w.classes.iter().map(WeekClass::display_title).collect();
        assert_eq!(
            titles,
            [
                "Data Structures", "Operating Systems", "Discrete Maths", "Data Structures", "Discrete Maths",
                "Compiler Design Lab", "Saturday Seminar"
            ]
        );
        assert_eq!(w.classes[1].display_title(), "Operating Systems", "empty title → SubNa");
        // Time from FrTime (12h and 24h) or from the ISO start.
        let t = |h, m| NaiveTime::from_hms_opt(h, m, 0);
        assert_eq!(w.classes[1].start_time(), t(11, 0), "ISO start fallback");
        assert_eq!(w.classes[2].start_time(), t(10, 0));
        assert_eq!(w.classes[2].end_time(), t(10, 50));
        assert_eq!(w.classes[5].end_time(), t(15, 30));
        // Cancelled flag.
        assert!(w.classes[4].is_cancelled());
        assert_eq!((w.class_count(), w.cancelled_count()), (6, 1));

        // Holidays: single day, multi-day (inclusive), and an event clamped to the week's Monday.
        let d = |n| NaiveDate::from_ymd_opt(2026, 12, n).unwrap();
        let hol: Vec<(NaiveDate, &str)> = w.holidays.iter().map(|h| (h.date, h.title.as_str())).collect();
        assert_eq!(
            hol,
            [(d(14), "Winter Break"), (d(16), "Founders' Day"), (d(18), "Tech Fest"), (d(19), "Tech Fest")]
        );
        assert!(w.is_holiday(d(16)) && !w.is_holiday(d(17)));
        assert_eq!(w.holiday_days(), 4);

        // Slots: distinct start times, sorted.
        let starts: Vec<Option<NaiveTime>> = w.slots().iter().map(|s| s.start).collect();
        assert_eq!(starts, [t(9, 0), t(10, 0), t(11, 0), t(14, 0)]);
        assert_eq!(w.slots()[0].end, t(9, 50));
        let thu = d(17);
        let cell = w.cell(thu, &w.slots()[0]);
        assert_eq!(cell.len(), 1);
        assert_eq!(cell[0].location, "Lab 2");
        assert!(w.cell(d(16), &w.slots()[0]).is_empty());

        // Live class: Thu 9:20 → Data Structures; the cancelled 10:00 never is.
        let at = |h, m| thu.and_hms_opt(h, m, 0).unwrap();
        assert!(w.classes[3].is_live(at(9, 20)));
        assert!(!w.classes[3].is_live(at(9, 50)));
        assert!(!w.classes[4].is_live(at(10, 20)));
        assert!(!w.classes[0].is_live(at(9, 20)), "Monday's class isn't live on Thursday");

        // Mon–Sat by default; Sunday only when selected or busy.
        assert_eq!(w.visible_days(thu).len(), 6);
        assert_eq!(w.visible_days(d(20)).len(), 7);
        let mut busy = w.clone();
        busy.holidays.push(DayHoliday { date: d(20), title: "Sunday Event".into() });
        assert_eq!(busy.visible_days(thu).len(), 7);
    }

    #[test]
    fn week_parsing_tolerates_empty_null_and_errors() {
        for out in [
            json!({"data": []}),
            json!({"data": null}),
            json!({}),
            json!({"data": [null, null, null]}),
            json!({"data": [[], [], []]}),
            json!({"data": [[]]}),
            json!({"data": {"unexpected": true}}),
        ] {
            let w = WeekTimetable::from_output(&out, mon()).unwrap();
            assert!(w.is_empty() && w.slots().is_empty(), "{out}");
        }
        // Holidays only; reversed / missing end → single day; untitled → "Holiday".
        let w = WeekTimetable::from_output(
            &json!({"data": [null, [], [{"start": "2026-12-15", "end": "2026-12-01"}, {"start": "2026-12-25", "end": ""}]]}),
            mon(),
        )
        .unwrap();
        assert_eq!(w.holidays, [DayHoliday { date: NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(), title: "Holiday".into() }]);
        let err = WeekTimetable::from_output(&json!({"errors": [{"message": "Session expired"}]}), mon());
        assert_eq!(err.unwrap_err(), "Weekly timetable failed: Session expired");
    }

    #[test]
    fn parses_timetable_periods_sorted_with_flags() {
        let day = DayTimetable::from_output(&sample_timetable_output()).unwrap();
        assert_eq!(day.periods.len(), 4);
        let titles: Vec<&str> = day.periods.iter().map(Period::title).collect();
        assert_eq!(titles, ["Data Structures", "Discrete Maths", "Operating Systems", "Compiler Design"]);
        let ds = &day.periods[0];
        assert!(ds.attendance_saved && !ds.is_cancelled());
        assert_eq!(ds.duration_min(), Some(50));
        assert_eq!(fmt_range(ds.start_time().unwrap(), ds.end_time().unwrap()), "9:00 – 9:50 AM");
        assert_eq!(ds.details(), "Prof. Rao · Lab 2", "null topic is skipped");
        // FrTime/ToTime fallback + cancelled flag.
        let dm = &day.periods[1];
        assert!(dm.is_cancelled());
        assert_eq!(dm.duration_min(), Some(50));
        assert_eq!(dm.start_time(), NaiveTime::from_hms_opt(10, 0, 0));
        // 90-minute period, object-valued Location.
        let cd = &day.periods[3];
        assert_eq!(cd.duration_min(), Some(90));
        assert_eq!(fmt_minutes(90), "1h 30m");
        assert_eq!(cd.location, "Seminar Hall");
        assert_eq!(fmt_range(cd.start_time().unwrap(), cd.end_time().unwrap()), "2:00 – 3:30 PM");
        // Aggregates skip the cancelled period.
        assert_eq!(day.attended(), 1);
        assert_eq!(day.total_minutes(), 50 + 50 + 90);
        assert!(!day.is_holiday());
    }

    #[test]
    fn timetable_highlight_now_and_next() {
        let day = DayTimetable::from_output(&sample_timetable_output()).unwrap();
        let t = |h, m| NaiveTime::from_hms_opt(h, m, 0).unwrap();
        assert_eq!(day.highlight(t(8, 0)), Some(Highlight::Next(0)));
        assert_eq!(day.highlight(t(9, 10)), Some(Highlight::Now(0)));
        // 10:15 falls in the cancelled period → next live one.
        assert_eq!(day.highlight(t(10, 15)), Some(Highlight::Next(2)));
        assert_eq!(day.highlight(t(14, 59)), Some(Highlight::Now(3)));
        assert_eq!(day.highlight(t(18, 0)), None);
    }

    #[test]
    fn parses_holiday_and_empty_days() {
        let hol = DayTimetable::from_output(&json!({
            "data": [{"Periods": [], "Holiday": [{"title": "Christmas", "eTy": "Public Holiday", "WrkngTyp": "NW"}]}]
        }))
        .unwrap();
        assert!(hol.is_holiday());
        assert_eq!(hol.holidays[0].title, "Christmas");
        assert_eq!(hol.holidays[0].event_type, "Public Holiday");
        assert_eq!(hol.holidays[0].working_type, "NW");

        for empty in [json!({"data": []}), json!({"data": null}), json!({}), json!({"data": [{}]})] {
            let d = DayTimetable::from_output(&empty).unwrap();
            assert!(d.periods.is_empty() && !d.is_holiday(), "{empty}");
        }
        let err = DayTimetable::from_output(&json!({"errors": [{"message": "Session expired"}]}));
        assert_eq!(err.unwrap_err(), "Timetable failed: Session expired");
    }

    #[test]
    fn parses_attendance_summary_with_mixed_numbers() {
        let s = AttendanceSummary::from_output(&sample_attendance_output()).unwrap();
        assert_eq!((s.overall_present, s.overall_total), (128, 152));
        assert!((s.overall() - 84.21).abs() < 1e-9);
        assert_eq!((s.month_present, s.month_total), (22, 25));
        assert!((s.month() - 88.0).abs() < 1e-9);
        assert_eq!(s.min_pct(), 75.0, "null minAttPer → 75");
        assert!(s.is_per_att_prst);
        assert_eq!(s.subjects.len(), 4);
        assert_eq!(s.subjects[1].id, "sub-os", "SubjId back-filled from aSubjectList");
        assert!((s.subjects[1].percent - 70.0).abs() < 1e-9, "string percentage parsed");
        assert_eq!(s.below_target(), 1);

        let zero_min = AttendanceSummary { min_att_per: Some(0.0), ..s.clone() };
        assert_eq!(zero_min.min_pct(), 75.0);
        let custom = AttendanceSummary { min_att_per: Some(80.0), ..s };
        assert_eq!(custom.min_pct(), 80.0);
        assert_eq!(custom.below_target(), 2);

        // Overall percentage computed when the server omits it.
        let computed = AttendanceSummary::from_output(&json!({"data": {"OvrAllPCnt": 3, "OvrAllCnt": 4}})).unwrap();
        assert!((computed.overall() - 75.0).abs() < 1e-9);
        assert_eq!(AttendanceSummary::from_output(&json!({"data": null})).unwrap(), AttendanceSummary::default());
    }

    #[test]
    fn margin_math_edge_cases() {
        // No classes yet.
        assert_eq!(attendance_margin(0, 0, 75.0), Margin::NoClasses);
        // Exactly 75% → on the edge.
        assert_eq!(attendance_margin(3, 4, 75.0), Margin::CanSkip(0));
        assert_eq!(attendance_margin(15, 20, 75.0), Margin::CanSkip(0));
        // Above: 28/34 = 82.4% → 28/37 = 75.7% ok, 28/38 = 73.7% not → skip 3.
        assert_eq!(attendance_margin(28, 34, 75.0), Margin::CanSkip(3));
        // 100% present.
        assert_eq!(attendance_margin(10, 10, 75.0), Margin::CanSkip(3));
        assert_eq!(attendance_margin(1, 1, 75.0), Margin::CanSkip(0));
        // Below: 21/30 = 70% → (21+k)/(30+k) ≥ .75 → k = 6 (27/36 = 75%).
        assert_eq!(attendance_margin(21, 30, 75.0), Margin::Attend(6));
        assert_eq!(attendance_margin(0, 1, 75.0), Margin::Attend(3));
        assert_eq!(attendance_margin(0, 4, 75.0), Margin::Attend(12));
        // Just under → still needs one.
        assert_eq!(attendance_margin(74, 100, 75.0), Margin::Attend(4));
        // 100% target.
        assert_eq!(attendance_margin(9, 10, 100.0), Margin::Unreachable);
        assert_eq!(attendance_margin(10, 10, 100.0), Margin::CanSkip(0));
        // Non-integer target.
        assert_eq!(attendance_margin(13, 20, 65.5), Margin::Attend(1));
        assert_eq!(attendance_margin(14, 20, 65.5), Margin::CanSkip(1));

        // Verify the definitions directly across a grid.
        for all in 1..=60u32 {
            for pnt in 0..=all {
                let ok = |p: u32, a: u32| p as f64 / a as f64 >= 0.75 - 1e-12;
                match attendance_margin(pnt, all, 75.0) {
                    Margin::CanSkip(k) => {
                        assert!(ok(pnt, all + k) && !ok(pnt, all + k + 1), "{pnt}/{all} skip {k}");
                    }
                    Margin::Attend(k) => {
                        assert!(ok(pnt + k, all + k) && !ok(pnt + k - 1, all + k - 1), "{pnt}/{all} attend {k}");
                    }
                    other => panic!("{pnt}/{all}: {other:?}"),
                }
            }
        }
    }

    #[test]
    fn parses_attendance_log_newest_first() {
        let out = json!({"data": [
            {"ForDate": "2026-12-01T00:00:00.000Z", "FrTime": "09:00 AM", "ToTime": "09:50 AM", "present": true},
            {"ForDate": "2026-12-10T00:00:00.000Z", "FrTime": "2026-12-10T11:00:00.000Z", "ToTime": "2026-12-10T11:50:00.000Z",
             "present": false, "LvTy": "Medical", "LeaveSt": "Approved"},
            {"ForDate": "2026-12-05", "FrTime": "2:00 PM", "ToTime": "3:00 PM", "present": null}
        ]});
        let log = AttendanceLogEntry::list_from_output(&out).unwrap();
        assert_eq!(log.len(), 3);
        assert_eq!(log[0].date(), NaiveDate::from_ymd_opt(2026, 12, 10));
        assert_eq!(log[0].time_label(), "11:00 – 11:50 AM");
        assert_eq!(log[0].leave_label(), "Medical · Approved");
        assert!(!log[1].present, "null present → absent");
        assert_eq!(log[1].time_label(), "2:00 – 3:00 PM");
        assert_eq!(log[2].time_label(), "9:00 – 9:50 AM");
        assert_eq!(log.iter().filter(|e| LogFilter::Absent.keeps(e)).count(), 2);
        assert_eq!(log.iter().filter(|e| LogFilter::Present.keeps(e)).count(), 1);
        assert_eq!(LogFilter::Absent.next().next().next(), LogFilter::Absent);
        assert!(AttendanceLogEntry::list_from_output(&json!({"data": null})).unwrap().is_empty());
    }

    #[test]
    fn clock_helpers() {
        let t = |h, m| NaiveTime::from_hms_opt(h, m, 0).unwrap();
        assert_eq!(fmt_range(t(11, 30), t(12, 20)), "11:30 AM – 12:20 PM");
        assert_eq!(fmt_minutes(45), "45m");
        assert_eq!(fmt_minutes(120), "2h");
        assert_eq!(parse_clock("13:05"), Some(t(13, 5)));
        assert_eq!(parse_clock(""), None);
        assert_eq!(parse_day("17-12-2026"), NaiveDate::from_ymd_opt(2026, 12, 17));
        assert_eq!(value_to_string(&json!(["A", null, "B"])), "A, B");
        assert_eq!(value_to_string(&json!(2026)), "2026");
    }
}
