# Camu-TUI

A calm terminal UI for MyCamu (`student.camu.in`): apply and parent-approve gate passes across a date range, browse the day's **timetable**, and keep an eye on **attendance**. It can also run the gate-pass job weekly through cron.

## Install & Run

```bash
cargo install camu-tui
camu
```

Or install from source:

```bash
cargo install --path .
camu
```

## How it works

Set your defaults once. After that, each run only needs a date range.

| View | Key | What it's for |
| --- | --- | --- |
| **Run** | `1` | A one-glance summary of your defaults, a **Start** and **End** date (`←/→` to step, `shift` for ±7 days), and **Run** (`Enter` / `r` / `Ctrl+S`). Run creates the missing passes and parent-approves any pending (`SUB`) passes in the range. The plan shows every date as `READY`, `APPROVE` or `DONE`, then switches to a progress bar and a short log while it runs. |
| **Passes** | `2` | Recent gate passes with status badges and a pending count. `a` approves the selected pending pass (or all pending ones), `A` approves all, `c` cancels (asks first), `r` refreshes. |
| **Timetable** | `3` | The day's classes as a timeline, with the running (`NOW`) or next (`NEXT`) class highlighted. |
| **Attendance** | `4` | Overall, this-month and per-subject attendance, how many classes you can skip or must attend, and a per-subject log. |
| **Defaults** | `5` | Gate pass type, default range, from/to time, reason, day filter, mode, auto-approve and skip duplicates. Changes **save automatically**. This view also holds the **weekly auto-run** cron toggle (`t`), a dry run (`x`) and the recent `cron.log` (`l`). |

Switch views with `1`–`5`, `F1`–`F5` or `Tab` / `Shift+Tab`. Press `?` in any view to see its shortcuts.

### Time selector

**From time** and **To time** in Defaults are steppers, not text boxes, so you can't enter an invalid time:

```
▸ From time        ◂   1:00 AM  ▸   ←→ 30m · [ ] 15m · space AM/PM
  To time          11:00 PM  ·  22h window
```

| Key | Effect |
| --- | --- |
| `←` / `→` | −/+ 30 minutes (off-grid times snap to the half hour) |
| `[` / `]` or `Shift+←` / `Shift+→` | −/+ 15 minutes |
| `h` / `H` (or `+` / `-`) | +/− 1 hour |
| `a` / `p` | set AM / PM |
| `Space` / `Enter` | flip AM ↔ PM |

Times wrap around midnight. Each step is saved to `config.json` straight away in the same `"h:mm AM/PM"` format as before (`"1:00 AM"`, `"11:30 PM"`). The To row shows how long the window is, and warns if it ends before From time.

### Daily timetable

```
◂  Thu, 17 Dec 2026  ▸   Today                       3 classes  ·  1 cancelled

9:00 – 9:50 AM   ┃  Data Structures                        NOW   ✓ Attended
Period 1 · 50m   ┃  Prof. Rao · Lab 2

10:00 – 10:50 AM ┃  Discrete Maths                                 CANCELLED
Period 2 · 50m   ┃  Dr. Sen
```

* `←` / `→` previous / next day, `[` / `]` (or `Shift+←/→`) a week back / ahead, `t` back to today, `↑` / `↓` scroll a long day, `r` refresh the day.
* Each class shows its time, length, subject, faculty · room · topic, and badges: `NOW` or `NEXT` for today, a green `✓ Attended` once attendance is marked, and `CANCELLED` (dimmed) for cancelled periods.
* Holidays show the holiday's name and type. A day without classes says *No classes scheduled for this day*.
* Days load when you first open the tab and are kept in memory. Stepping back and forth doesn't fetch them again, and holding an arrow key waits until you stop before fetching. `r` always fetches again.

### Attendance tracker

```
OVERALL                   THIS MONTH                 TARGET
84.2%  128/152            88.0%  22/25               75%  minimum
███████████████████░░░░   █████████████████████░░░   1 subject below

  SUBJECT                     ATTENDANCE          CLASSES  MARGIN
▸ Data Structures             ████████░░   82.4%  28/34    can skip +3
  Operating Systems           ███████░░░   70.0%  21/30    attend +6
  Discrete Maths              ████████░░   75.0%  15/20    on edge
```

* The target is the institute's `minAttPer`, or 75% if none is set. Bars are green when you're at least 5 points above target, yellow within 5 points, and red below.
* **Margin**: `can skip +k` is the most classes you can miss in a row and stay at the target, i.e. the largest `k` with `present / (total + k) ≥ target`. `attend +k` is how many classes in a row you must attend to get back, i.e. the smallest `k` with `(present + k) / (total + k) ≥ target`. `on edge` means one more absence takes you below the target.
* `↑` / `↓` choose a subject. `Enter` opens its **attendance log** (date, time, present/absent, leave type and status). In the log, `f` switches between *Absent*, *Present* and *All*, and `Esc` / `Backspace` goes back. `r` refreshes.

> **Upgrading from 0.1.x:** timetable and attendance need program details that older `session.json` files don't have. The app fetches them with one fresh sign-in when it can. If it can't, these tabs ask you to press **Ctrl+L** and sign in again with your email & password once.

### One config for everything

All defaults live in `~/.config/camu-gatepass-tui/config.json`:

```json
{
  "base_url": "https://student.camu.in",
  "pass_cd": "WEEK_END_PASS",
  "pass_name": "Week End Gate Pass",
  "default_range_days": 7,
  "from_time": "1:00 AM",
  "to_time": "11:00 PM",
  "reason": "outing",
  "day_filter": "every_day",
  "apply_mode": "per_day",
  "auto_approve": true,
  "skip_existing": true,
  "start_offset_days": 1,
  "num_days": 7
}
```

The TUI and the weekly cron job (`--run-weekly`) read this same file, so changing a default in the app also changes what cron does. An older `cron.json` is migrated automatically.

## Signing in

The app signs in with the details in `~/.config/camu-gatepass-tui/cron.env` (saved with `0600` permissions when *Remember* is checked), with `.env` (see `.env.example`), or through the login screen (`Ctrl+L` or `camu --login`). The session cookie is cached in `session.json` (also `0600`), so `/login/validate` is called rarely.

### Rate-limited (HTTP 429)?

You can import the `connect.sid` cookie from a browser tab that is already signed in:

```bash
camu --set-cookie            # paste the value when prompted (keeps it out of shell history)
camu --set-cookie 's%3A…'    # or pass it directly
```

Or press `Ctrl+K` on the login screen and paste the cookie there. Cookie import reuses the student details cached by one earlier successful sign-in.

## Headless CLI flags

```bash
camu --approve-pending
camu --cron-status
camu --cron-enable
camu --cron-disable
camu --run-weekly --dry-run
camu --run-weekly
camu --check-auth
camu --set-cookie [VALUE|-]
camu --help
```
