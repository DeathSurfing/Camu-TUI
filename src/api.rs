use crate::academics::{
    AttendanceLogEntry, AttendanceSummary, DayTimetable, Period, WeekTimetable, value_to_string, week_monday,
};
use crate::leave::{self, LeaveApplyPayload, LeaveRecord, LeaveType};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chrono::{Local, NaiveDate, NaiveTime};
use reqwest::blocking::Client;
use reqwest::header::{
    ACCEPT, CONTENT_TYPE, COOKIE, HeaderMap, HeaderName, HeaderValue, ORIGIN, REFERER, RETRY_AFTER, SET_COOKIE,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEFAULT_BASE_URL: &str = "https://student.camu.in";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionContext {
    pub stu_id: String,
    pub in_id: String,
    pub user_id: String,
    pub student_name: String,
    pub user_type: String,
    pub tz_offset: i32,
    pub hstle_req: String,
    // Program metadata from `progressionData[0]` (timetable & attendance). Defaulted so
    // `session.json` files written by older versions still load.
    #[serde(default)]
    pub pr_id: String,
    #[serde(default)]
    pub cr_id: String,
    #[serde(default)]
    pub ac_yr: String,
    #[serde(default)]
    pub dept_id: String,
    #[serde(default)]
    pub sem_id: String,
    #[serde(default)]
    pub sec_id: String,
    #[serde(default)]
    pub cm_prog_id: String,
    #[serde(default)]
    pub is_fe: bool,
    #[serde(default)]
    pub ac_yr_nm: String,
    #[serde(default)]
    pub sem_name: String,
}

impl SessionContext {
    /// Whether the program fields needed by the timetable/attendance APIs are known.
    pub fn has_program_meta(&self) -> bool {
        !self.pr_id.is_empty() && !self.cr_id.is_empty()
    }

    /// Copies program fields out of a `progressionData[0]` object.
    pub fn apply_progression(&mut self, prog: &Value) {
        let get = |k: &str| prog.get(k).map(value_to_string).unwrap_or_default();
        self.pr_id = get("PrID");
        self.cr_id = get("CrID");
        self.ac_yr = get("AcYr");
        self.dept_id = get("DeptID");
        self.sem_id = get("SemID");
        self.sec_id = get("SecID");
        self.cm_prog_id = get("_id");
        self.ac_yr_nm = get("AcYrNm");
        self.sem_name = get("SemName");
        self.is_fe = prog.get("isFE").is_some_and(|v| v.as_bool().unwrap_or(false));
    }
}

/// `/api/Timetable/get` request for one day.
pub fn timetable_body(ctx: &SessionContext, date: NaiveDate, user_time: &str) -> Value {
    let day = date.format("%Y-%m-%d").to_string();
    json!({
        "PrID": ctx.pr_id,
        "CrID": ctx.cr_id,
        "AcYr": ctx.ac_yr,
        "DeptID": ctx.dept_id,
        "SemID": ctx.sem_id,
        "SecID": ctx.sec_id,
        "start": day,
        "end": day,
        "usrTime": user_time,
        "schdlTyp": "slctdSchdl",
        "isShowCancelledPeriod": true,
        "isFromTt": true
    })
}

/// `/api/Timetable/get` request for the whole Monday–Sunday week containing `date`
/// (`showCurWeek`, what MyCamu's own weekly view sends).
pub fn week_timetable_body(ctx: &SessionContext, date: NaiveDate) -> Value {
    let monday = week_monday(date);
    let sunday = monday + chrono::Duration::days(6);
    json!({
        "PrID": ctx.pr_id,
        "CrID": ctx.cr_id,
        "AcYr": ctx.ac_yr,
        "DeptID": ctx.dept_id,
        "SemID": ctx.sem_id,
        "SecID": ctx.sec_id,
        "start": monday.format("%Y-%m-%d").to_string(),
        "end": sunday.format("%Y-%m-%d").to_string(),
        "schdlTyp": "showCurWeek",
        "isShowCancelledPeriod": true,
        "isFromTt": true
    })
}

/// `/api/Attendance/getDtaForStupage` request.
pub fn attendance_body(ctx: &SessionContext) -> Value {
    json!({
        "InId": ctx.in_id,
        "PrID": ctx.pr_id,
        "CrID": ctx.cr_id,
        "DeptID": ctx.dept_id,
        "SemID": ctx.sem_id,
        "AcYr": ctx.ac_yr,
        "SecID": ctx.sec_id,
        "CmProgID": ctx.cm_prog_id,
        "StuID": ctx.stu_id,
        "isFE": ctx.is_fe,
        "isForWeb": true,
        "isFrAbLg": true,
        "isMinAttPer": true
    })
}

/// `/api/getAttendanceByAttTypAndSubj` request.
pub fn attendance_log_body(ctx: &SessionContext, subj_id: &str) -> Value {
    json!({
        "CmProgID": ctx.cm_prog_id,
        "isFE": ctx.is_fe,
        "AttenTy": ["PerAtt"],
        "SubID": subj_id
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedSession {
    pub base_url: String,
    pub email: String,
    pub cookies: BTreeMap<String, String>,
    pub api_key: Option<String>,
    pub tz_offset: i32,
    pub ctx: SessionContext,
}

pub fn session_cache_path() -> Result<PathBuf, String> {
    let home = std::env::var("HOME").map_err(|_| "HOME environment variable is not set".to_string())?;
    Ok(PathBuf::from(home)
        .join(".config")
        .join("camu-gatepass-tui")
        .join("session.json"))
}

pub fn load_saved_session() -> Option<SavedSession> {
    let path = session_cache_path().ok()?;
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn write_saved_session(session: &SavedSession) -> Result<(), String> {
    let path = session_cache_path()?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Failed creating {}: {e}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(session).map_err(|e| format!("Serialize error: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Failed writing {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn clear_saved_session() {
    if let Ok(path) = session_cache_path() {
        let _ = fs::remove_file(path);
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GatepassType {
    #[serde(rename = "passCd", default)]
    pub pass_cd: String,
    #[serde(default)]
    pub code: String,
    #[serde(rename = "isStuNVsb", default)]
    pub is_stu_nvsb: bool,
    #[serde(rename = "isPrtA", default)]
    pub is_prt_a: bool,
    #[serde(rename = "isWdnA", default)]
    pub is_wdn_a: bool,
    #[serde(rename = "isPfWA", default)]
    pub is_pfw_a: bool,
    #[serde(rename = "iSDPss", default)]
    pub same_day_only: bool,
    #[serde(rename = "isManDoc", default)]
    pub doc_required: bool,
    #[serde(rename = "enblTm", default)]
    pub enbl_tm: bool,
    #[serde(rename = "frTm", default)]
    pub fr_tm: String,
    #[serde(rename = "toTm", default)]
    pub to_tm: String,
}

impl GatepassType {
    pub fn display_name(&self) -> &str {
        if !self.code.is_empty() {
            &self.code
        } else {
            &self.pass_cd
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GatepassRecord {
    #[serde(rename = "_id", default)]
    pub id: String,
    #[serde(rename = "isGatepass", default)]
    pub is_gatepass: bool,
    #[serde(default)]
    pub frdt: String,
    #[serde(default)]
    pub todt: String,
    #[serde(default)]
    pub rson: String,
    #[serde(default)]
    pub status: String,
    #[serde(rename = "prntAp", default)]
    pub prnt_ap: String,
    #[serde(rename = "stfAp", default)]
    pub stf_ap: String,
    #[serde(rename = "passTyNme", default)]
    pub pass_ty_nme: String,
    #[serde(rename = "passTyCode", default)]
    pub pass_ty_code: String,
    #[serde(rename = "CrAt", default)]
    pub cr_at: String,
    #[serde(rename = "isPrtA", default)]
    pub is_prt_a: bool,
    #[serde(rename = "isWdnA", default)]
    pub is_wdn_a: bool,
    #[serde(rename = "isPfWA", default)]
    pub is_pfw_a: bool,
}

impl GatepassRecord {
    pub fn start_date_prefix(&self) -> Option<&str> {
        self.frdt.get(..10)
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.status.as_str(), "CNCL" | "REJ" | "EXP")
    }

    pub fn needs_parent_approval(&self) -> bool {
        self.is_gatepass
            && !self.id.is_empty()
            && !matches!(self.status.as_str(), "CNCL" | "EXP" | "REJ" | "CMPT")
            && !self.is_wdn_a
            && (self.prnt_ap == "SUB" || (self.prnt_ap.is_empty() && self.status == "SUB"))
    }
}

/// Everything `POST /api/Leave/getAllleave/` returns, split by `isGatepass`.
#[derive(Debug, Clone, Default)]
pub struct LeaveBook {
    pub passes: Vec<GatepassRecord>,
    pub leaves: Vec<LeaveRecord>,
}

/// `getAllleave/`'s `output` → gate passes (`isGatepass: true`) and leaves / ODs (the rest).
pub fn parse_leave_book(output: &Value) -> Result<LeaveBook, String> {
    if let Some(errs) = output.get("errors").filter(|v| !v.is_null()) {
        return Err(format!("getAllleave failed: {errs}"));
    }
    let items = match output.get("data") {
        Some(Value::Array(a)) => a.clone(),
        None | Some(Value::Null) => Vec::new(),
        Some(other) => return Err(format!("Failed parsing leave/gatepass records: unexpected {other}")),
    };
    let mut book = LeaveBook::default();
    for item in items {
        if item.get("isGatepass").and_then(Value::as_bool).unwrap_or(false) {
            let rec: GatepassRecord = serde_json::from_value(item)
                .map_err(|e| format!("Failed parsing leave/gatepass records: {e}"))?;
            book.passes.push(rec);
        } else if let Ok(rec) = serde_json::from_value::<LeaveRecord>(item) {
            book.leaves.push(rec);
        }
    }
    Ok(book)
}

#[derive(Debug, Clone, Serialize)]
pub struct GatepassApplyPayload {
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
    #[serde(rename = "Rson")]
    pub rson_leave: String,
    #[serde(rename = "PtAb")]
    pub pt_ab: String,
    #[serde(rename = "Sson")]
    pub sson: String,
    #[serde(rename = "FrDt")]
    pub fr_dt: String,
    #[serde(rename = "ToDt")]
    pub to_dt: String,
    pub periods: Vec<String>,
    #[serde(rename = "Attachments")]
    pub attachments: Vec<Value>,
    #[serde(rename = "GateOutPass")]
    pub gate_out_pass: bool,
    #[serde(rename = "passTy")]
    pub pass_ty: String,
    #[serde(rename = "loggedInId")]
    pub logged_in_id: String,
    pub frdt: String,
    pub todt: String,
    pub rson: String,
    pub atcmnt: Vec<Value>,
    #[serde(rename = "timezoneOffSet")]
    pub timezone_offset: i32,
    #[serde(rename = "Type", skip_serializing_if = "Option::is_none")]
    pub user_type: Option<String>,
    #[serde(rename = "stuId", skip_serializing_if = "Option::is_none")]
    pub stu_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CamuClient {
    base_url: String,
    http: Client,
    cookies: Arc<Mutex<BTreeMap<String, String>>>,
    api_key: Option<String>,
    tz_offset: i32,
}

impl CamuClient {
    pub fn new(base_url: &str) -> Result<Self, String> {
        let http = Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36")
            .build()
            .map_err(|e| format!("Failed to initialize HTTP client: {e}"))?;

        let tz_offset = Local::now().offset().local_minus_utc() / 60;

        Ok(Self {
            base_url: base_url.trim().trim_end_matches('/').to_string(),
            http,
            cookies: Arc::new(Mutex::new(BTreeMap::new())),
            api_key: None,
            tz_offset,
        })
    }

    pub fn from_saved_session(saved: &SavedSession) -> Result<Self, String> {
        let mut client = Self::new(&saved.base_url)?;
        if let Ok(mut guard) = client.cookies.lock() {
            *guard = saved.cookies.clone();
        }
        client.api_key = saved.api_key.clone();
        client.tz_offset = saved.tz_offset;
        Ok(client)
    }

    pub fn export_session(&self, email: &str, ctx: &SessionContext) -> SavedSession {
        let cookies = self.cookies.lock().map(|g| g.clone()).unwrap_or_default();
        SavedSession {
            base_url: self.base_url.clone(),
            email: email.trim().to_string(),
            cookies,
            api_key: self.api_key.clone(),
            tz_offset: self.tz_offset,
            ctx: ctx.clone(),
        }
    }

    fn store_response_cookies(&self, headers: &HeaderMap) {
        if let Ok(mut jar) = self.cookies.lock() {
            for val in headers.get_all(SET_COOKIE) {
                if let Ok(raw) = val.to_str()
                    && let Some(pair) = raw.split(';').next()
                    && let Some((name, value)) = pair.split_once('=')
                {
                    let name = name.trim();
                    let value = value.trim();
                    if !name.is_empty() {
                        if value.is_empty() {
                            jar.remove(name);
                        } else {
                            jar.insert(name.to_string(), value.to_string());
                        }
                    }
                }
            }
        }
    }

    fn build_headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json, text/plain, */*"));
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(HeaderName::from_static("appversion"), HeaderValue::from_static("v2"));
        if let Ok(val) = HeaderValue::from_str(&self.tz_offset.to_string()) {
            headers.insert(HeaderName::from_static("clienttzofst"), val);
        }
        if let Ok(val) = HeaderValue::from_str(&self.base_url) {
            headers.insert(ORIGIN, val);
        }
        if let Ok(val) = HeaderValue::from_str(&format!("{}/v2/leaveManagement", self.base_url)) {
            headers.insert(REFERER, val);
        }
        if let Some(ref key) = self.api_key
            && let Ok(val) = HeaderValue::from_str(key)
        {
            headers.insert(HeaderName::from_static("api-key"), val);
        }
        if let Ok(jar) = self.cookies.lock()
            && !jar.is_empty()
        {
            let cookie_str = jar
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            if let Ok(val) = HeaderValue::from_str(&cookie_str) {
                headers.insert(COOKIE, val);
            }
        }
        headers
    }

    fn format_http_error(method: &str, path: &str, status: reqwest::StatusCode, headers: &HeaderMap, text: &str) -> String {
        if status.as_u16() == 429 {
            let retry_hdr = headers
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok());
            let parsed: Option<Value> = serde_json::from_str(text).ok();
            let retry_body = parsed
                .as_ref()
                .and_then(|v| v.get("retryAfter").and_then(Value::as_u64));
            let msg = parsed
                .as_ref()
                .and_then(|v| {
                    v.get("output")
                        .and_then(|o| o.get("errors"))
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.first())
                        .and_then(|e| e.get("message"))
                        .and_then(Value::as_str)
                })
                .unwrap_or("Too many requests. Please try again later.");
            let wait_hint = match retry_hdr.or(retry_body) {
                Some(secs) if secs >= 60 => format!(" Wait ~{} min before retrying.", secs.div_ceil(60)),
                Some(secs) => format!(" Wait ~{secs}s before retrying."),
                None => String::new(),
            };
            return format!("Rate limited (HTTP 429 on {path}): {msg}{wait_hint}");
        }
        format!("HTTP {} on {method} {path}: {text}", status.as_u16())
    }

    fn get_output(&self, path: &str) -> Result<Value, String> {
        let url = format!("{}{}", self.base_url, path);
        let resp = self
            .http
            .get(&url)
            .headers(self.build_headers())
            .send()
            .map_err(|e| format!("GET {path} failed: {e}"))?;
        let status = resp.status();
        let resp_headers = resp.headers().clone();
        self.store_response_cookies(&resp_headers);
        let text = resp.text().map_err(|e| format!("Failed reading response body: {e}"))?;
        if !status.is_success() {
            return Err(Self::format_http_error("GET", path, status, &resp_headers, &text));
        }
        let parsed: Value =
            serde_json::from_str(&text).map_err(|e| format!("Invalid JSON from GET {path}: {e}"))?;
        Ok(parsed.get("output").cloned().unwrap_or(parsed))
    }

    fn post_output(&self, path: &str, body: &Value) -> Result<Value, String> {
        let url = format!("{}{}", self.base_url, path);
        let resp = self
            .http
            .post(&url)
            .headers(self.build_headers())
            .json(body)
            .send()
            .map_err(|e| format!("POST {path} failed: {e}"))?;
        let status = resp.status();
        let resp_headers = resp.headers().clone();
        self.store_response_cookies(&resp_headers);
        let text = resp.text().map_err(|e| format!("Failed reading response body: {e}"))?;
        if !status.is_success() {
            return Err(Self::format_http_error("POST", path, status, &resp_headers, &text));
        }
        let parsed: Value =
            serde_json::from_str(&text).map_err(|e| format!("Invalid JSON from POST {path}: {e}"))?;
        Ok(parsed.get("output").cloned().unwrap_or(parsed))
    }

    pub fn login(&mut self, email: &str, password: &str) -> Result<SessionContext, String> {
        let body = json!({
            "dtype": "M",
            "Email": B64.encode(email.trim().as_bytes()),
            "pwd": B64.encode(password.as_bytes()),
            "isEncr": true
        });
        let output = self.post_output("/login/validate", &body)?;
        if let Some(errs) = output.get("errors").filter(|v| !v.is_null()) {
            return Err(format!("Login failed: {errs}"));
        }
        let data = output
            .get("data")
            .ok_or_else(|| format!("Unexpected login response: {output}"))?;

        if let Some(code) = data.get("code").and_then(Value::as_str) {
            match code {
                "INVALID_CRED" | "INCRT_CRD" => return Err("Invalid email or password.".to_string()),
                "ACC_LOCKED" => return Err("Account is temporarily locked. Try again later.".to_string()),
                "LGN_MTHD_NT_ALWD" => {
                    let msg = data.get("message").and_then(Value::as_str).unwrap_or("Login method not allowed.");
                    return Err(msg.to_string());
                }
                "MFA_REQUIRED" | "MFA_SETUP_REQUIRED" => {
                    return Err(format!("Account requires TOTP MFA ({code})."));
                }
                _ => {}
            }
        }

        let login_details = data
            .get("logindetails")
            .ok_or_else(|| "Login failed: missing logindetails (check email/password).".to_string())?;

        if login_details.get("enblMfa").and_then(Value::as_bool).unwrap_or(false)
            && login_details.get("portalMfa").and_then(Value::as_bool).unwrap_or(false)
        {
            return Err("Account has portal OTP MFA enabled.".to_string());
        }

        if let Some(token) = login_details.get("t").and_then(Value::as_str)
            && !token.is_empty()
        {
            self.api_key = Some(token.to_string());
        }

        let prog = data
            .get("progressionData")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .ok_or_else(|| "Login succeeded, but no progressionData was returned.".to_string())?;

        let stu_id = prog
            .get("StuID")
            .and_then(Value::as_str)
            .ok_or_else(|| "Missing StuID in progressionData.".to_string())?
            .to_string();
        let in_id = prog
            .get("InId")
            .and_then(Value::as_str)
            .ok_or_else(|| "Missing InId in progressionData.".to_string())?
            .to_string();
        let user_id = login_details
            .get("_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "Missing _id in logindetails.".to_string())?
            .to_string();
        let user_type = login_details
            .get("Type")
            .and_then(Value::as_str)
            .unwrap_or("student")
            .to_string();
        let fna = prog.get("FNa").and_then(Value::as_str).unwrap_or("").trim();
        let lna = prog.get("LNa").and_then(Value::as_str).unwrap_or("").trim();
        let student_name = format!("{fna} {lna}").trim().to_string();

        if let Some(tz) = prog.get("tzOfst").and_then(Value::as_i64) {
            self.tz_offset = tz as i32;
        }

        let detail = self.get_student_detail(&stu_id).unwrap_or(Value::Null);
        let hstle_req = detail
            .get("HstleReq")
            .and_then(Value::as_str)
            .unwrap_or("true")
            .to_string();

        let mut ctx = SessionContext {
            stu_id,
            in_id,
            user_id,
            student_name,
            user_type,
            tz_offset: self.tz_offset,
            hstle_req,
            ..SessionContext::default()
        };
        ctx.apply_progression(prog);
        Ok(ctx)
    }

    /// One day's timetable (periods + holidays).
    pub fn get_timetable(&self, ctx: &SessionContext, date: NaiveDate) -> Result<DayTimetable, String> {
        let user_time = Local::now().format("%d-%m-%Y, %I:%M %p").to_string();
        let output = self.post_output("/api/Timetable/get", &timetable_body(ctx, date, &user_time))?;
        DayTimetable::from_output(&output)
    }

    /// The Monday–Sunday week containing `date` (classes + holidays).
    pub fn get_week_timetable(&self, ctx: &SessionContext, date: NaiveDate) -> Result<WeekTimetable, String> {
        let output = self.post_output("/api/Timetable/get", &week_timetable_body(ctx, date))?;
        WeekTimetable::from_output(&output, week_monday(date))
    }

    /// Overall, monthly and subject-wise attendance.
    pub fn get_attendance(&self, ctx: &SessionContext) -> Result<AttendanceSummary, String> {
        let output = self.post_output("/api/Attendance/getDtaForStupage", &attendance_body(ctx))?;
        AttendanceSummary::from_output(&output)
    }

    /// Period-by-period attendance for one subject (newest first).
    pub fn get_attendance_log(&self, ctx: &SessionContext, subj_id: &str) -> Result<Vec<AttendanceLogEntry>, String> {
        let output = self.post_output("/api/getAttendanceByAttTypAndSubj", &attendance_log_body(ctx, subj_id))?;
        AttendanceLogEntry::list_from_output(&output)
    }

    /// Active student leave types (`STUD_LEAVE_TYPE`: OD, Medical, …).
    pub fn get_leave_types(&self, ctx: &SessionContext) -> Result<Vec<LeaveType>, String> {
        let output = self.post_output("/api/rapplication/getAllEnterperises", &leave::leave_types_body(ctx))?;
        leave::parse_leave_types(&output)
    }

    /// The day's selectable periods (`getUniqPrds`), each with the `_id` `crtLv` needs.
    pub fn get_day_periods(&self, ctx: &SessionContext, date: NaiveDate) -> Result<Vec<Period>, String> {
        self.get_range_periods(ctx, date, date)
    }

    /// Selectable (unique) periods across `from..=to`.
    pub fn get_range_periods(&self, ctx: &SessionContext, from: NaiveDate, to: NaiveDate) -> Result<Vec<Period>, String> {
        let output = self.post_output("/api/Timetable/get", &leave::range_periods_body(ctx, from, to))?;
        leave::parse_unique_periods(&output)
    }

    /// Cancels a submitted leave / OD (`GET /api/Leave/changeStus/<_id>/<refId>`).
    pub fn cancel_leave(&self, rec: &LeaveRecord) -> Result<(), String> {
        let output = self.get_output(&rec.cancel_path())?;
        leave::parse_cancel_response(&output)
    }

    /// Applies a period-wise leave / OD; returns the new leave's id.
    pub fn apply_leave(&self, payload: &LeaveApplyPayload) -> Result<String, String> {
        let val = serde_json::to_value(payload).map_err(|e| format!("Serialize error: {e}"))?;
        let output = self.post_output("/api/Leave/crtLv", &val)?;
        leave::parse_apply_response(&output)
    }

    pub fn get_student_detail(&self, stu_id: &str) -> Result<Value, String> {
        let output = self.get_output(&format!("/api/getStudentDetailById/{stu_id}"))?;
        if let Some(errs) = output.get("errors").filter(|v| !v.is_null()) {
            return Err(format!("getStudentDetailById failed: {errs}"));
        }
        Ok(output.get("data").cloned().unwrap_or(Value::Null))
    }

    pub fn get_gatepass_types(&self) -> Result<Vec<GatepassType>, String> {
        let output = self.post_output("/api/gatepasses/fetch-gatepasses-types", &json!({}))?;
        if let Some(errs) = output.get("errors").filter(|v| !v.is_null()) {
            return Err(format!("fetch-gatepasses-types failed: {errs}"));
        }
        let gtypes_val = output
            .get("data")
            .and_then(|d| d.get("gTypes"))
            .cloned()
            .unwrap_or_else(|| json!([]));
        let gtypes: Vec<GatepassType> = serde_json::from_value(gtypes_val)
            .map_err(|e| format!("Failed parsing gate pass types: {e}"))?;
        Ok(gtypes.into_iter().filter(|g| !g.is_stu_nvsb).collect())
    }

    /// Gate passes and leaves / ODs from one `getAllleave/` call.
    pub fn list_leave_book(&self, stu_id: &str) -> Result<LeaveBook, String> {
        let output = self.post_output(
            "/api/Leave/getAllleave/",
            &json!({ "StuID": stu_id, "isFrmReact": true }),
        )?;
        parse_leave_book(&output)
    }

    pub fn list_gatepasses(&self, stu_id: &str) -> Result<Vec<GatepassRecord>, String> {
        self.list_leave_book(stu_id).map(|b| b.passes)
    }

    pub fn create_gatepass(&self, payload: &GatepassApplyPayload) -> Result<Value, String> {
        let val = serde_json::to_value(payload).map_err(|e| format!("Serialize error: {e}"))?;
        let output = self.post_output("/api/Leave/crtLv", &val)?;
        if let Some(errs) = output.get("errors").filter(|v| !v.is_null()) {
            return Err(format!("Server error: {errs}"));
        }
        let data = output.get("data").cloned().unwrap_or(Value::Null);
        let code = data.get("code").and_then(Value::as_str);
        let has_id = data.get("_id").and_then(Value::as_str).is_some();

        if code == Some("ONLY_GATEPASS_CRTD") || has_id {
            return Ok(data);
        }
        if let Some(c) = code {
            return Err(format!("{c}: {}", map_error_code(c)));
        }
        Err(format!("Unexpected response from crtLv: {output}"))
    }

    pub fn approve_gatepass(&self, ctx: &SessionContext, gatepass_id: &str) -> Result<String, String> {
        let body = json!({
            "id": gatepass_id,
            "roll": ctx.user_type,
            "action": "Approve",
            "PerId": ctx.stu_id,
            "loggedInId": ctx.user_id,
        });
        let output = self.post_output("/api/gatepasses/change-gatepasses-status", &body)?;
        if let Some(errs) = output.get("errors").filter(|v| !v.is_null()) {
            return Err(format!("Approval failed: {errs}"));
        }
        let data = output.get("data").unwrap_or(&output);
        if let Some(code) = data.get("code").and_then(Value::as_str) {
            if code == "STATUS_UPDTD_SUCC" {
                return Ok("APPRVD".to_string());
            }
            return Err(format!("{code}: {}", map_error_code(code)));
        }
        Err(format!("Unexpected approval response: {output}"))
    }

    pub fn cancel_gatepass(&self, gatepass_id: &str) -> Result<(), String> {
        let output = self.get_output(&format!("/api/gatepasses/cancelstatus/{gatepass_id}"))?;
        if let Some(errs) = output.get("errors").filter(|v| !v.is_null()) {
            return Err(format!("Cancel failed: {errs}"));
        }
        Ok(())
    }
}

/// Client, student context, pass types, existing passes & leaves, and whether the cached cookie was reused.
pub type LoginResult = (CamuClient, SessionContext, Vec<GatepassType>, LeaveBook, bool);

/// Reuses a cached session cookie from ~/.config/camu-gatepass-tui/session.json when still valid,
/// avoiding redundant POST /login/validate calls (which MyCamu strictly rate-limits).
pub fn login_or_restore(
    base_url: &str,
    email: &str,
    password: &str,
) -> Result<LoginResult, String> {
    let normalized_url = base_url.trim().trim_end_matches('/');
    let normalized_email = email.trim();

    if let Some(saved) = load_saved_session()
        && saved.base_url.eq_ignore_ascii_case(normalized_url)
        && saved.email.eq_ignore_ascii_case(normalized_email)
        && !saved.cookies.is_empty()
        && let Ok(client) = CamuClient::from_saved_session(&saved)
    {
        match (client.get_gatepass_types(), client.list_leave_book(&saved.ctx.stu_id)) {
            (Ok(types), Ok(passes)) => {
                // Sessions cached by older versions lack program metadata (timetable &
                // attendance): sign in once more to pick it up, but keep the working cached
                // session if that fails (e.g. /login/validate is rate-limited).
                if !saved.ctx.has_program_meta()
                    && let Ok(mut fresh) = CamuClient::new(normalized_url)
                    && let Ok(ctx) = fresh.login(normalized_email, password)
                {
                    let _ = write_saved_session(&fresh.export_session(normalized_email, &ctx));
                    return Ok((fresh, ctx, types, passes, false));
                }
                // Persist any refreshed Set-Cookie headers
                let _ = write_saved_session(&client.export_session(normalized_email, &saved.ctx));
                return Ok((client, saved.ctx, types, passes, true));
            }
            (Err(e), _) | (_, Err(e)) => {
                // Rate-limited, offline or a server hiccup: keep the cached session (and don't
                // burn a /login/validate call) — only a real rejection falls through.
                if is_transient_error(&e) {
                    return Err(e);
                }
                // Session expired (401/etc.) — clear cache and fall through to fresh login
                clear_saved_session();
            }
        }
    }

    let mut client = CamuClient::new(normalized_url)?;
    let ctx = client.login(normalized_email, password)?;
    let _ = write_saved_session(&client.export_session(normalized_email, &ctx));
    let types = client.get_gatepass_types()?;
    let passes = client.list_leave_book(&ctx.stu_id)?;
    Ok((client, ctx, types, passes, false))
}

/// Whether an API error is worth retrying later (offline, timeouts, HTTP 429 / 5xx) rather
/// than a genuine auth failure (bad credentials, an expired or rejected session).
pub fn is_transient_error(err: &str) -> bool {
    if err.contains("HTTP 429") || err.contains("Rate limited") {
        return true;
    }
    // `HTTP 502 on POST /api/...` — the server, not the credentials.
    if let Some(rest) = err.split("HTTP ").nth(1)
        && rest.starts_with('5')
        && rest.get(..3).is_some_and(|c| c.chars().all(|ch| ch.is_ascii_digit()))
    {
        return true;
    }
    // reqwest send/read failures: `GET /path failed: error sending request …`, DNS, timeouts.
    let lower = err.to_ascii_lowercase();
    ((lower.starts_with("get ") || lower.starts_with("post ")) && lower.contains(" failed: "))
        || lower.contains("failed reading response body")
        || lower.contains("error sending request")
        || lower.contains("timed out")
        || lower.contains("connection refused")
        || lower.contains("dns error")
}

/// Parses a user-supplied cookie. Accepts a bare `connect.sid` value, `name=value`,
/// a full `Cookie:` header (`a=1; b=2`), optionally wrapped in quotes.
pub fn parse_cookie_input(input: &str) -> Result<BTreeMap<String, String>, String> {
    let mut s = input.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    if s.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("cookie:")) {
        s = s[7..].trim();
    }
    if s.is_empty() {
        return Err("Cookie is empty.".to_string());
    }
    let mut out = BTreeMap::new();
    if !s.contains('=') {
        if s.contains(char::is_whitespace) || s.contains(';') {
            return Err("Cookie value must not contain spaces or ';'.".to_string());
        }
        out.insert("connect.sid".to_string(), s.to_string());
        return Ok(out);
    }
    for part in s.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((name, value)) = part.split_once('=') else {
            return Err(format!("Malformed cookie segment '{part}' (expected name=value)."));
        };
        let (name, value) = (name.trim(), value.trim());
        // Skip Set-Cookie attributes if a raw Set-Cookie line was pasted.
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "path" | "domain" | "expires" | "max-age" | "samesite"
        ) {
            continue;
        }
        if name.is_empty() || value.is_empty() || value.contains(char::is_whitespace) {
            return Err(format!("Malformed cookie segment '{part}'."));
        }
        out.insert(name.to_string(), value.to_string());
    }
    if out.is_empty() {
        return Err("No cookies found in input.".to_string());
    }
    Ok(out)
}

/// Merges freshly imported cookies into a cached session (new values win).
pub fn apply_cookies(saved: &mut SavedSession, cookies: BTreeMap<String, String>) {
    saved.cookies.extend(cookies);
}

/// `camu --set-cookie` / TUI cookie field: stores a browser `connect.sid` in `session.json`
/// so the app can skip `/login/validate` (useful while it is rate-limited with HTTP 429).
///
/// Needs the student context cached by one earlier successful sign-in.
pub fn import_session_cookie(input: &str) -> Result<SavedSession, String> {
    let cookies = parse_cookie_input(input)?;
    let mut saved = load_saved_session().ok_or_else(|| {
        "No cached session (session.json) found. Cookie import reuses the student details from one \
         earlier successful sign-in — sign in once with email & password, then import cookies later."
            .to_string()
    })?;
    apply_cookies(&mut saved, cookies);
    write_saved_session(&saved)?;
    Ok(saved)
}

/// Client, student context, pass types, existing passes & leaves, and the account email.
pub type RestoredSession = (CamuClient, SessionContext, Vec<GatepassType>, LeaveBook, String);

/// Restores the cached session without ever calling `/login/validate`.
pub fn restore_saved_session(base_url: Option<&str>) -> Result<RestoredSession, String> {
    let saved = load_saved_session().ok_or_else(|| "No cached session found.".to_string())?;
    if let Some(url) = base_url
        && !saved.base_url.eq_ignore_ascii_case(url.trim().trim_end_matches('/'))
    {
        return Err(format!("Cached session is for {}, not {}.", saved.base_url, url.trim()));
    }
    let client = CamuClient::from_saved_session(&saved)?;
    let rejected = |e: String| if is_transient_error(&e) { e } else { format!("Session cookie was rejected: {e}") };
    let types = client.get_gatepass_types().map_err(rejected)?;
    let passes = client.list_leave_book(&saved.ctx.stu_id).map_err(rejected)?;
    let _ = write_saved_session(&client.export_session(&saved.email, &saved.ctx));
    Ok((client, saved.ctx, types, passes, saved.email))
}

pub fn map_error_code(code: &str) -> &'static str {
    match code {
        "DAY_IS_HOLIDAY" => "Cannot apply on a holiday.",
        "SUSPEND_STUDENT" => "Student is suspended.",
        "LV_NEEDED" => "Leave must be applied for these dates first.",
        "DUP_GATEPASS_EXISTS" => "Duplicate gate pass already exists for this date/time.",
        "STUD_HLD_IN_CLR" => "Student is on hold for clearance.",
        "WRONG_TIME_RANGE" => "Outside allowed time range for this pass type.",
        "NOT_WITHIN_TIME" => "Timing does not match allowed period timing.",
        "LEAVE_MISSING_ON_WORKING_DAY" => "Leave is required on a working day.",
        "LEAVE_CANNOT_BE_APPLIED_ATTENDANCE_PRESENT" => "Attendance is already marked present.",
        "CONFIG_DAYS_CROSSED" => "Date is beyond the configured booking limit.",
        "TYPENOT_FOUND" => "Gate pass type not found.",
        "DUPLICATE_STATUS" => "Gate pass status already updated.",
        "DAYSCHOLAR_STUDENT" => "Student is a day scholar; cannot approve gate pass.",
        _ => "Request rejected by MyCamu.",
    }
}

pub fn build_payload(
    ctx: &SessionContext,
    pass_cd: &str,
    frdt_iso: String,
    todt_iso: String,
    reason: &str,
) -> GatepassApplyPayload {
    let is_parent = ctx.user_type == "parent";
    GatepassApplyPayload {
        per_ty: "Student".to_string(),
        per_id: ctx.stu_id.clone(),
        per_nm: ctx.student_name.clone(),
        in_id: ctx.in_id.clone(),
        hstle_req: ctx.hstle_req.clone(),
        lv_ty: String::new(),
        rson_leave: String::new(),
        pt_ab: String::new(),
        sson: String::new(),
        fr_dt: String::new(),
        to_dt: String::new(),
        periods: Vec::new(),
        attachments: Vec::new(),
        gate_out_pass: true,
        pass_ty: pass_cd.to_string(),
        logged_in_id: ctx.user_id.clone(),
        frdt: frdt_iso,
        todt: todt_iso,
        rson: reason.to_string(),
        atcmnt: Vec::new(),
        timezone_offset: ctx.tz_offset,
        user_type: is_parent.then(|| ctx.user_type.clone()),
        stu_id: is_parent.then(|| ctx.stu_id.clone()),
    }
}

pub fn find_new_gatepass_id(
    crt_data: &Value,
    records_after: &[GatepassRecord],
    existing_ids: &HashSet<String>,
    frdt_iso: &str,
    todt_iso: &str,
    reason: &str,
) -> Option<String> {
    if let Some(id) = crt_data.get("_id").and_then(Value::as_str) {
        return Some(id.to_string());
    }
    if let Some(id) = crt_data
        .get("gatepass")
        .and_then(|g| g.get("_id"))
        .and_then(Value::as_str)
    {
        return Some(id.to_string());
    }

    let fr_prefix = frdt_iso.get(..16).unwrap_or(frdt_iso);
    let to_prefix = todt_iso.get(..16).unwrap_or(todt_iso);
    let reason_trimmed = reason.trim();

    let mut new_only: Vec<&GatepassRecord> = records_after
        .iter()
        .filter(|r| r.is_gatepass && !r.id.is_empty() && !existing_ids.contains(&r.id))
        .collect();
    new_only.sort_by(|a, b| b.cr_at.cmp(&a.cr_at));

    if let Some(found) = new_only.iter().find(|r| {
        r.frdt.starts_with(fr_prefix) && r.todt.starts_with(to_prefix) && r.rson.trim() == reason_trimmed
    }) {
        return Some(found.id.clone());
    }
    if let Some(first) = new_only.first() {
        return Some(first.id.clone());
    }

    let mut fallback: Vec<&GatepassRecord> = records_after
        .iter()
        .filter(|r| {
            r.is_gatepass
                && !r.id.is_empty()
                && r.frdt.starts_with(fr_prefix)
                && r.todt.starts_with(to_prefix)
                && r.rson.trim() == reason_trimmed
        })
        .collect();
    fallback.sort_by(|a, b| b.cr_at.cmp(&a.cr_at));
    fallback.first().map(|r| r.id.clone())
}

pub fn parse_flexible_date(input: &str) -> Result<NaiveDate, String> {
    let normalized = input.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = normalized.as_str();
    for fmt in [
        "%Y-%m-%d",
        "%d %b %Y",
        "%d %B %Y",
        "%a, %d %b %Y",
        "%A, %d %B %Y",
        "%a, %d %B %Y",
        "%A, %d %b %Y",
        "%a %d %b %Y",
        "%A %d %B %Y",
        "%b %d, %Y",
        "%B %d, %Y",
        "%b %d %Y",
        "%B %d %Y",
        "%d-%b-%Y",
        "%d-%B-%Y",
        "%d-%m-%Y",
        "%d/%m/%Y",
    ] {
        if let Ok(d) = NaiveDate::parse_from_str(s, fmt) {
            return Ok(d);
        }
    }
    Err(format!("Invalid date '{s}' (e.g. 17 Dec 2026 or 2026-12-17)"))
}

pub fn parse_flexible_time(input: &str) -> Result<NaiveTime, String> {
    let normalized = input.split_whitespace().collect::<Vec<_>>().join(" ");
    for fmt in ["%I:%M %p", "%I:%M%p", "%H:%M", "%H:%M:%S"] {
        if let Ok(t) = NaiveTime::parse_from_str(&normalized, fmt) {
            return Ok(t);
        }
    }
    Err(format!("Invalid time '{input}' (use e.g. '1:00 AM' or '23:00')"))
}

/// Formats date + local wall-clock time as MyCamu's literal-Z ISO timestamp
/// (`moment(str).utcOffset(0, true).format()`).
pub fn format_camu_iso(date: NaiveDate, time: NaiveTime) -> String {
    format!("{}T{}Z", date.format("%Y-%m-%d"), time.format("%H:%M:00"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_errors_are_told_apart_from_auth_failures() {
        for e in [
            "Rate limited (HTTP 429 on /login/validate): Too many requests.",
            "HTTP 502 on POST /api/Leave/getAllleave/: Bad Gateway",
            "HTTP 503 on GET /api/x: down",
            "POST /api/gatepass/fetch-gatepasses-types failed: error sending request for url (https://x)",
            "GET /api/x failed: operation timed out",
            "Failed reading response body: connection reset",
        ] {
            assert!(is_transient_error(e), "{e}");
        }
        for e in [
            "Invalid email or password.",
            "Session cookie was rejected: HTTP 401 on POST /api/x: Unauthorized",
            "HTTP 403 on GET /api/x: Forbidden",
            "Account is temporarily locked. Try again later.",
            "No cached session found.",
        ] {
            assert!(!is_transient_error(e), "{e}");
        }
    }

    fn program_ctx() -> SessionContext {
        let mut ctx = SessionContext {
            stu_id: "S1".into(),
            in_id: "I1".into(),
            ..SessionContext::default()
        };
        ctx.apply_progression(&json!({
            "_id": "CMP1", "PrID": "PR1", "CrID": "CR1", "AcYr": 2026, "DeptID": "D1",
            "SemID": "SEM5", "SecID": "SECA", "isFE": false, "AcYrNm": "2026-27", "SemName": "Semester 5",
            "StuID": "S1", "InId": "I1"
        }));
        ctx
    }

    #[test]
    fn old_session_json_still_loads_without_program_meta() {
        // Shape written by v0.1.x (no program fields).
        let raw = r#"{
          "base_url": "https://student.camu.in", "email": "p@example.com",
          "cookies": {"connect.sid": "x"}, "api_key": null, "tz_offset": 330,
          "ctx": {"stu_id": "S1", "in_id": "I1", "user_id": "P1", "student_name": "Jane",
                  "user_type": "parent", "tz_offset": 330, "hstle_req": "true"}
        }"#;
        let saved: SavedSession = serde_json::from_str(raw).unwrap();
        assert!(!saved.ctx.has_program_meta());
        assert_eq!(saved.ctx.pr_id, "");
        assert!(!saved.ctx.is_fe);
        // And the new fields round-trip.
        let ctx = program_ctx();
        let back: SessionContext = serde_json::from_value(serde_json::to_value(&ctx).unwrap()).unwrap();
        assert!(back.has_program_meta());
        assert_eq!(back.cm_prog_id, "CMP1");
        assert_eq!(back.ac_yr, "2026", "numeric AcYr becomes text");
        assert_eq!(back.sem_name, "Semester 5");
    }

    #[test]
    fn academic_request_bodies_match_mycamu_contract() {
        let ctx = program_ctx();
        let d = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();
        let tt = timetable_body(&ctx, d, "17-12-2026, 09:05 AM");
        assert_eq!(
            tt,
            json!({
                "PrID": "PR1", "CrID": "CR1", "AcYr": "2026", "DeptID": "D1", "SemID": "SEM5", "SecID": "SECA",
                "start": "2026-12-17", "end": "2026-12-17", "usrTime": "17-12-2026, 09:05 AM",
                "schdlTyp": "slctdSchdl", "isShowCancelledPeriod": true, "isFromTt": true
            })
        );
        let att = attendance_body(&ctx);
        assert_eq!(
            att,
            json!({
                "InId": "I1", "PrID": "PR1", "CrID": "CR1", "DeptID": "D1", "SemID": "SEM5", "AcYr": "2026",
                "SecID": "SECA", "CmProgID": "CMP1", "StuID": "S1", "isFE": false,
                "isForWeb": true, "isFrAbLg": true, "isMinAttPer": true
            })
        );
        assert_eq!(
            attendance_log_body(&ctx, "SUB9"),
            json!({"CmProgID": "CMP1", "isFE": false, "AttenTy": ["PerAtt"], "SubID": "SUB9"})
        );
    }

    #[test]
    fn week_timetable_body_spans_monday_to_sunday() {
        let ctx = program_ctx();
        let expected = json!({
            "PrID": "PR1", "CrID": "CR1", "AcYr": "2026", "DeptID": "D1", "SemID": "SEM5", "SecID": "SECA",
            "start": "2026-12-14", "end": "2026-12-20",
            "schdlTyp": "showCurWeek", "isShowCancelledPeriod": true, "isFromTt": true
        });
        // Any day of the week asks for the same Monday..Sunday range.
        for day in 14..=20 {
            let d = NaiveDate::from_ymd_opt(2026, 12, day).unwrap();
            assert_eq!(week_timetable_body(&ctx, d), expected, "Dec {day}");
        }
        // A week that straddles the new year.
        let body = week_timetable_body(&ctx, NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
        assert_eq!((body["start"].as_str(), body["end"].as_str()), (Some("2026-12-28"), Some("2027-01-03")));
        assert!(body.get("usrTime").is_none() && body.get("getUniqPrds").is_none());
    }

    #[test]
    fn get_week_timetable_reports_network_errors_offline() {
        // A closed local port: proves the call path without touching MyCamu.
        let client = CamuClient::new("http://127.0.0.1:9").unwrap();
        let d = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();
        assert!(client.get_week_timetable(&program_ctx(), d).is_err());
    }

    #[test]
    fn parses_dates_and_times_to_camu_iso() {
        let d = parse_flexible_date("19-Dec-2026").unwrap();
        assert_eq!(parse_flexible_date("19 Dec 2026").unwrap(), d);
        assert_eq!(parse_flexible_date("Sat, 19 December 2026").unwrap(), d);
        assert_eq!(parse_flexible_date("December 19, 2026").unwrap(), d);
        let t1 = parse_flexible_time("1:00 AM").unwrap();
        let t2 = parse_flexible_time("11:00 PM").unwrap();
        assert_eq!(format_camu_iso(d, t1), "2026-12-19T01:00:00Z");
        assert_eq!(format_camu_iso(d, t2), "2026-12-19T23:00:00Z");
    }

    #[test]
    fn builds_parent_payload_correctly() {
        let ctx = SessionContext {
            stu_id: "S1".into(),
            in_id: "I1".into(),
            user_id: "P1".into(),
            student_name: "Jane Doe".into(),
            user_type: "parent".into(),
            tz_offset: 330,
            hstle_req: "true".into(),
            ..SessionContext::default()
        };
        let p = build_payload(
            &ctx,
            "WEEK_END_PASS",
            "2026-12-19T01:00:00Z".into(),
            "2026-12-19T23:00:00Z".into(),
            "outing",
        );
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["Type"], "parent");
        assert_eq!(v["stuId"], "S1");
        assert_eq!(v["passTy"], "WEEK_END_PASS");
        assert_eq!(v["GateOutPass"], true);
        assert_eq!(v["timezoneOffSet"], 330);
    }

    #[test]
    fn detects_pending_parent_approval() {
        let mut rec: GatepassRecord = serde_json::from_value(json!({
            "_id": "abc",
            "isGatepass": true,
            "status": "SUB",
            "prntAp": "SUB",
            "isPrtA": true,
            "isWdnA": false
        }))
        .unwrap();
        assert!(rec.needs_parent_approval());
        rec.prnt_ap = "APPRVD".into();
        rec.status = "APPRVD".into();
        assert!(!rec.needs_parent_approval());
    }

    #[test]
    fn captures_and_serializes_cookies_and_429_message() {
        let client = CamuClient::new(DEFAULT_BASE_URL).unwrap();
        let mut hdrs = HeaderMap::new();
        hdrs.append(SET_COOKIE, HeaderValue::from_static("connect.sid=abc123; Path=/; HttpOnly"));
        hdrs.append(RETRY_AFTER, HeaderValue::from_static("180"));
        client.store_response_cookies(&hdrs);
        let built = client.build_headers();
        assert_eq!(built.get(COOKIE).unwrap().to_str().unwrap(), "connect.sid=abc123");

        let msg = CamuClient::format_http_error(
            "POST",
            "/login/validate",
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            &hdrs,
            r#"{"output":{"data":null,"errors":[{"code":"RATE_LIMIT_EXCEEDED","message":"Too many requests."}]}}"#,
        );
        assert!(msg.contains("HTTP 429"));
        assert!(msg.contains("3 min"));
    }

    #[test]
    fn parses_cookie_inputs() {
        let bare = parse_cookie_input("  s%3Aabc.def  ").unwrap();
        assert_eq!(bare.get("connect.sid").map(String::as_str), Some("s%3Aabc.def"));

        let named = parse_cookie_input("\"connect.sid=s%3Axyz\"").unwrap();
        assert_eq!(named.get("connect.sid").map(String::as_str), Some("s%3Axyz"));

        let header = parse_cookie_input("Cookie: connect.sid=abc; other=1").unwrap();
        assert_eq!(header.len(), 2);
        assert_eq!(header.get("other").map(String::as_str), Some("1"));

        let set_cookie = parse_cookie_input("connect.sid=abc; Path=/; HttpOnly=1").unwrap();
        assert_eq!(set_cookie.get("connect.sid").map(String::as_str), Some("abc"));
        assert!(!set_cookie.contains_key("Path"));

        assert!(parse_cookie_input("   ").is_err());
        assert!(parse_cookie_input("has space").is_err());
        assert!(parse_cookie_input("a=b; junk").is_err());
    }

    #[test]
    fn get_all_leave_splits_passes_and_leaves() {
        let out = json!({"data": [
            {"_id": "G1", "isGatepass": true, "frdt": "2026-12-19T01:00:00Z", "status": "SUB", "prntAp": "SUB"},
            {"_id": "L1", "refId": "R1", "isGatepass": false, "LvTy": "OD", "start": "2026-12-17T00:00:00Z",
             "end": "2026-12-17T00:00:00Z", "Rson": "Hackathon", "Stus": "Submitted", "CancelBool": true},
            {"_id": "L2", "LvTy": "Medical Leave", "FrDt": "2026-12-10", "Stus": "Approved", "rejctRsn": null}
        ]});
        let book = parse_leave_book(&out).unwrap();
        assert_eq!(book.passes.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["G1"]);
        assert_eq!(book.leaves.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["L1", "L2"], "isGatepass missing → leave");
        assert!(book.leaves[0].can_cancel() && !book.leaves[1].can_cancel());
        assert_eq!(book.leaves[0].cancel_path(), "/api/Leave/changeStus/L1/R1");
        assert!(parse_leave_book(&json!({"data": null})).unwrap().leaves.is_empty());
        assert!(parse_leave_book(&json!({"errors": {"message": "x"}})).unwrap_err().contains("getAllleave failed"));
    }

    #[test]
    fn applying_cookies_overrides_and_keeps_others() {
        let mut saved = SavedSession {
            base_url: DEFAULT_BASE_URL.into(),
            email: "p@example.com".into(),
            cookies: BTreeMap::from([("connect.sid".into(), "old".into()), ("lang".into(), "en".into())]),
            api_key: None,
            tz_offset: 330,
            ctx: SessionContext {
                stu_id: "S1".into(),
                in_id: "I1".into(),
                user_id: "P1".into(),
                student_name: "Jane".into(),
                user_type: "parent".into(),
                tz_offset: 330,
                hstle_req: "true".into(),
                ..SessionContext::default()
            },
        };
        apply_cookies(&mut saved, parse_cookie_input("new").unwrap());
        assert_eq!(saved.cookies.get("connect.sid").map(String::as_str), Some("new"));
        assert_eq!(saved.cookies.get("lang").map(String::as_str), Some("en"));
        let client = CamuClient::from_saved_session(&saved).unwrap();
        let hdr = client.build_headers();
        assert_eq!(hdr.get(COOKIE).unwrap().to_str().unwrap(), "connect.sid=new; lang=en");
    }
}
