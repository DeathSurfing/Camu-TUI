//! Mouse hit-testing. [`crate::ui::draw`] clears the map at the start of every frame and records
//! the exact `Rect` of everything clickable as Ratatui lays it out, so clicks always land on what
//! is on screen — no hard-coded coordinates. Later regions sit on top of earlier ones: a modal
//! first records a full-screen [`Target::Backdrop`] (clicks outside it dismiss it), then its body
//! and its buttons, which hides everything underneath.

use crate::academics::LogFilter;
use crate::app::{DefaultsField, LeaveField, LoginField, RunField, TtMode, View};
use chrono::NaiveDate;
use ratatui::layout::{Position, Rect};

/// Something clickable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    // ── modals ──
    /// Everything outside the open modal: a click dismisses it.
    Backdrop,
    /// Inside a modal but not on a control: a click does nothing.
    ModalBody,
    /// `y` in a cancel confirmation.
    ConfirmYes,
    /// `any key keep it` in a cancel confirmation.
    ConfirmNo,
    // ── command palette ──
    PaletteInput,
    /// A result row (index into the filtered results).
    PaletteRow(usize),
    // ── top bar ──
    Tab(View),
    CronPill,
    /// The `offline · cached …` tag: a click retries the refresh.
    CachePill,
    /// The `v0.6.0 available` tag: a click opens the palette on the update command.
    UpdatePill,
    /// An inline text editor (dates, reason, range): clicking it keeps the edit open.
    EditInput,
    // ── 1 Run ──
    RunField(RunField),
    /// `‹` / `›` on Start / End.
    RunStep(RunField, i64),
    RunButton,
    /// `6 edit` beside the defaults card.
    RunEditDefaults,
    /// `l back to plan` above the run log.
    RunBackToPlan,
    // ── 2 Passes ──
    PassRow(usize),
    // ── 3 Leave ──
    LeaveRow(LeaveField),
    /// `‹` / `›` on Type / Scope / a date / Session.
    LeaveStep(LeaveField, i64),
    LeavePeriod(usize),
    LeaveSubmit,
    LeaveRecent(usize),
    // ── 4 Timetable ──
    /// `◂` / `▸`: a day in the Day view, a week in the Week grid.
    TtStep(i64),
    /// `Day` / `Week` in the switcher (clicking the active one toggles).
    TtMode(TtMode),
    TtToggle,
    /// A day column of the week grid.
    WeekDay(NaiveDate),
    /// `↵ open day` under the week grid.
    TtOpenDay,
    // ── 5 Attendance ──
    Subject(usize),
    LogFilter(LogFilter),
    /// `◂ Subject` above the log.
    LogBack,
    /// A log row (index into the filtered log).
    LogRow(usize),
    // ── apply-OD modal ──
    OdLeaveStep(isize),
    OdPeriod(usize),
    OdReason,
    OdApply,
    OdClose,
    // ── 6 Defaults ──
    DefaultsRow(DefaultsField),
    /// `‹ ›` / `◂ ▸` on a cycler or time stepper.
    DefaultsStep(DefaultsField, i64),
    /// A checkbox (Auto-approve, Skip duplicates, Cron job).
    DefaultsToggle(DefaultsField),
    /// The AM/PM chip of the time stepper.
    DefaultsMeridiem(DefaultsField),
    // ── sign-in ──
    LoginField(LoginField),
    LoginCookieToggle,
    // ── scroll wheel zones (never clicked) ──
    Scroll(ScrollZone),
}

/// Where a scroll wheel event goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollZone {
    Palette,
    RunPlan,
    RunLog,
    Passes,
    LeaveForm,
    LeavePeriods,
    LeaveRecent,
    Timetable,
    Subjects,
    AttendanceLog,
    Defaults,
    OdPeriods,
}

/// Clickable regions of the last drawn frame, bottom to top.
#[derive(Debug, Default, Clone)]
pub struct HitMap {
    regions: Vec<(Rect, Target)>,
}

impl HitMap {
    pub fn clear(&mut self) {
        self.regions.clear();
    }

    /// Records `target` at `area` (empty areas are ignored); later pushes win.
    pub fn push(&mut self, area: Rect, target: Target) {
        if !area.is_empty() {
            self.regions.push((area, target));
        }
    }

    /// The topmost clickable target under `(x, y)`.
    pub fn hit(&self, x: u16, y: u16) -> Option<Target> {
        let p = Position::new(x, y);
        self.regions
            .iter()
            .rev()
            .filter(|(r, t)| !matches!(t, Target::Scroll(_)) && r.contains(p))
            .map(|&(_, t)| t)
            .next()
    }

    /// The scroll zone under `(x, y)`, unless a modal covers it.
    pub fn scroll_zone(&self, x: u16, y: u16) -> Option<ScrollZone> {
        let p = Position::new(x, y);
        for &(r, t) in self.regions.iter().rev() {
            if !r.contains(p) {
                continue;
            }
            match t {
                Target::Scroll(z) => return Some(z),
                Target::Backdrop | Target::ModalBody => return None,
                _ => {}
            }
        }
        None
    }

    /// Where `target` was drawn (the topmost one).
    #[cfg(test)]
    pub fn find(&self, target: Target) -> Option<Rect> {
        self.regions.iter().rev().find(|(_, t)| *t == target).map(|&(r, _)| r)
    }

    #[cfg(test)]
    pub fn regions(&self) -> &[(Rect, Target)] {
        &self.regions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_regions_win_and_scroll_zones_are_separate() {
        let mut map = HitMap::default();
        map.push(Rect::new(0, 0, 10, 10), Target::Scroll(ScrollZone::Passes));
        map.push(Rect::new(0, 0, 10, 1), Target::PassRow(0));
        map.push(Rect::new(0, 0, 0, 5), Target::PassRow(9)); // empty: ignored
        assert_eq!(map.hit(3, 0), Some(Target::PassRow(0)));
        assert_eq!(map.hit(3, 5), None, "scroll zones are not clickable");
        assert_eq!(map.scroll_zone(3, 5), Some(ScrollZone::Passes));
        assert_eq!(map.regions().len(), 2);

        map.push(Rect::new(0, 0, 20, 20), Target::Backdrop);
        map.push(Rect::new(5, 5, 4, 4), Target::ModalBody);
        map.push(Rect::new(6, 6, 1, 1), Target::ConfirmYes);
        assert_eq!(map.hit(3, 0), Some(Target::Backdrop), "a modal hides the view");
        assert_eq!(map.hit(6, 6), Some(Target::ConfirmYes));
        assert_eq!(map.hit(7, 7), Some(Target::ModalBody));
        assert_eq!(map.scroll_zone(3, 5), None, "no scrolling under a modal");
        assert_eq!(map.find(Target::ConfirmYes), Some(Rect::new(6, 6, 1, 1)));
        map.clear();
        assert_eq!(map.hit(6, 6), None);
    }
}
