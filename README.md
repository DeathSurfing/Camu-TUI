# Camu-TUI

A calm terminal UI for MyCamu (`student.camu.in`): apply and parent-approve gate passes across a date range, apply for an **OD, Medical Leave or Leave** (full day, half day or period-wise) and cancel it again, browse the **timetable** as a day timeline or a week grid, keep an eye on **attendance**, and apply a **period-wise OD** for any class you were marked absent in. It can also run the gate-pass job weekly through cron.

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
| **Leave** | `3` | Apply for an **OD**, **Medical Leave**, **Leave** (or any other leave type your institute has) for a full day, half day or chosen periods, and browse / cancel your recent leaves & ODs. |
| **Timetable** | `4` | The day's classes as a timeline, with the running (`NOW`) or next (`NEXT`) class highlighted. Press `w` for the **week grid** (Mon–Sat, plus Sunday when it has classes). |
| **Attendance** | `5` | Overall, this-month and per-subject attendance, how many classes you can skip or must attend, and a per-subject log where `Enter` on an absent class applies an OD for that period. |
| **Defaults** | `6` | Gate pass type, default range, from/to time, reason, day filter, mode, auto-approve and skip duplicates. Changes **save automatically**. This view also holds the **weekly auto-run** cron toggle (`t`), a dry run (`x`) and the recent `cron.log` (`l`). |

Switch views with `1`–`6`, `F1`–`F6` or `Tab` / `Shift+Tab`. Press `?` in any view to see its shortcuts. On an 80-column terminal the tabs shorten to `1 Run  2 Pass  3 Leave  4 Time  5 Att  6 Def`.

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
◂  Thu, 17 Dec 2026  ▸   Today          3 classes  ·  1 cancelled    Day · Week   w

9:00 – 9:50 AM   ┃  Data Structures                        NOW   ✓ Attended
Period 1 · 50m   ┃  Prof. Rao · Lab 2

10:00 – 10:50 AM ┃  Discrete Maths                                 CANCELLED
Period 2 · 50m   ┃  Dr. Sen
```

* `←` / `→` previous / next day, `[` / `]` (or `Shift+←/→`) a week back / ahead, `t` back to today, `↑` / `↓` scroll a long day, `r` refresh the day, `w` switch to the week grid.
* Each class shows its time, length, subject, faculty · room · topic, and badges: `NOW` or `NEXT` for today, a green `✓ Attended` once attendance is marked, and `CANCELLED` (dimmed) for cancelled periods.
* Holidays show the holiday's name and type. A day without classes says *No classes scheduled for this day*.
* Days load when you first open the tab and are kept in memory. Stepping back and forth doesn't fetch them again, and holding an arrow key waits until you stop before fetching. `r` always fetches again.

### Weekly timetable grid

Press `w` on the Timetable tab to switch between the **Day** timeline and the **Week** grid (the `Day · Week` switcher on the right of the header shows which one is active).

```
◂  14 – 20 Dec 2026  ▸   This week                6 classes  ·  1 cancelled  ·  4 holidays    Day · Week   w

       TIME  Mon 14           Tue 15           Wed 16           ▸ Thu 17 ●       Fri 18           Sat 19
───────────────────────────────────────────────────────────────────────────────────────────────────────────
    all day                                    Founders' Day                     Tech Fest        Tech Fest
  9:00–9:50  Data Structures                                    Data Structures                   Saturday Seminar
             Lab 2                                              Lab 2

10:00–10:50                   Discrete Maths                    Discrete Maths
                                                                cancelled

▸ Thu, 17 Dec 2026   Today  ·  2 classes · 1 cancelled                                                ↵ open day
  9:00 Data Structures  ·  10:00 Discrete Maths  ·  2:00 Compiler Design Lab
```

* One row per start time, one column per day. Columns are Monday to Saturday; Sunday is added when it has a class or holiday, or when it's the selected day.
* The selected day is marked `▸` (and underlined in the header rule), today has a `●`, and the running class is green. Cancelled classes are dimmed and struck through. Holidays appear in an amber **all day** row.
* Narrow terminals show start times (`9:00 AM`) and one line per class; wider ones show ranges (`9:00–9:50`) and the room under each class.
* The strip at the bottom names the selected day in words, its holiday, and every class with its full title, so a truncated cell is never a mystery.
* `←` / `→` move the selected day (stepping past Sunday or Monday moves to the next or previous week), `[` / `]` or `Shift+←/→` jump a week, `t` goes back to today, `↑` / `↓` (`j` / `k`, `PgUp` / `PgDn`) scroll a long week, `Enter` opens the selected day in the Day view, and `r` refreshes the week.
* Weeks come from one `POST /api/Timetable/get` call with `schdlTyp: "showCurWeek"` and `start` / `end` set to Monday and Sunday. They're cached by week, fetched only once at a time, and wait 250 ms after you stop stepping, just like days. Signing in again clears them.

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
* `↑` / `↓` choose a subject. `Enter` opens its **attendance log** (date, time, present/absent, leave type and status). In the log, `↑` / `↓` (or `j` / `k`, `PgUp` / `PgDn`, `g` / `G`) move the highlighted row, `f` switches between *Absent* (the default), *Present* and *All*, and `Esc` / `Backspace` goes back. `r` refreshes.

### Leave / OD

```
APPLY LEAVE / OD                     ctrl+s apply   RECENT LEAVES & ODS            3 total   l browse

  Type     ‹ OD ›                                     Fri 18 Dec   OD         Hackathon   ● Submitted
  Scope    ‹ Period-wise ›                            Tue 08 Dec   OD         Hackathon   ● Rejected
  Start    ‹ Thu, 17 December 2026 ›                  Tue 01 Dec   Medical…   Fever       ● Approved
  End      ‹ Thu, 17 December 2026 ›  ·  1 day
  Periods  1 of 5 selected  ·  space toggle · a all
           [ ] Period 2  10:00 – 10:50 AM  Discrete Maths
           [✓] Period 3  11:00 – 11:50 AM  Operating Systems
▸ Reason   Smart India Hackathon finals at IIT Delhi

   ▶ Apply OD    1 period
```

On wide terminals the form and **Recent leaves & ODs** sit side by side; at 80×24 the list moves below the form.

* **Type**: `←` / `→` or `Space` cycles the institute's active `STUD_LEAVE_TYPE`s. Until they load (or if MyCamu sends none) you get **OD**, **Medical Leave** and **Leave**; OD is picked by default, and your pick carries over once the institute's codes arrive.
* **Scope**: **Full day**, **Half day** or **Period-wise** (`←` / `→` or `Space`).
  * **Full day**: Start and End. End starts on the same day and follows Start forward; moving End before Start pulls Start back.
  * **Half day**: Start, End, the half day itself (**Half on**, kept between Start and End) and the **Session** (`AM` / `PM`; `a` / `p` also set it).
  * **Period-wise**: Start, End and a checklist of that range's periods (`POST /api/Timetable/get` with `getUniqPrds: true`). `Space` toggles the highlighted period and `a` selects or clears them all. Periods load 250 ms after you stop changing dates and are cached per range, so holding `←` / `→` never spams MyCamu.
* **Dates**: `←` / `→` ±1 day, `Shift+←` / `Shift+→` (or `[` / `]`) ±7 days, `e` types one (`17 Dec 2026`, `Thu, 17 December 2026`, `2026-12-17`, `17/12/2026` …), `t` jumps back to today.
* **Reason**: a full text field (cursor keys, `Home` / `End`, `Ctrl+W` / `Ctrl+U`). `Cmd+V` (bracketed paste, from any row) and `Ctrl+V` (`pbpaste` on macOS) paste into it, line breaks become single spaces, and `Ctrl+Y` copies it. Digits and `q` are just text here; `Enter` / `Esc` leave the field.
* **Apply**: `Enter` on **▶ Apply OD** or `Ctrl+S` from anywhere on the form. Problems (no reason, no period, half day outside the range, periods still loading) show in red above the button. On success you get a toast (`Applied OD for Thu, 17 Dec 2026`), the reason clears, and the list refreshes so the new leave appears at once.
* **Recent leaves & ODs** come from the same `POST /api/Leave/getAllleave/` call that loads gate passes (the records with `isGatepass: false`), so they cost no extra requests. `↓` past Apply (or `l`) moves into the list; `↑` / `↓` choose, and a rejected leave shows its rejection reason. `c` cancels a leave when MyCamu allows it (`CancelBool`, and not already *Cancelled* or *Approved*) after a confirmation popup (`y` cancels, any other key keeps it); it calls `GET /api/Leave/changeStus/<_id>/<refId>`. `Esc` returns to the form and `r` refreshes.

The request is `POST /api/Leave/crtLv` with MyCamu's own fields: `LvTy`, `FrDt` / `ToDt` (`YYYY-MM-DD`), `Rson`, `GateOutPass: false`, `PerTy: "Student"`, `PerId`, `PerNm`, `InId`, `HstleReq`, `loggedInId`, `timezoneOffSet`, empty `Attachments` / `atcmnt`, plus `Type` and `stuId` for parent accounts. Full day sends `PtAb: ""`, `Sson: ""`, `periods: []`; half day sends `PtAb: "<date>"` and `Sson: "AM" | "PM"`; period-wise sends `periods: ["<period _id>", …]`.

### Period-wise OD

See an absence you were actually on duty for? Highlight it in the attendance log and press **`Enter`**. The header shows `↵ apply OD` whenever the selected row is an absent class without an active leave. On a present class, or one that already has a leave, `Enter` tells you why instead of opening anything.

```
╭ apply OD · period-wise ────────────────────────────────────────────╮
│ Subject   Operating Systems                                        │
│ Date      Thu, 10 Dec 2026                                         │
│ Time      11:00 – 11:50 AM                                         │
│ Leave     ‹ OD ›  On Duty  tab change                              │
│                                                                    │
│ PERIODS  1 of 5 selected · matched by time                         │
│   [ ] Period 2  10:00 – 10:50 AM   Discrete Maths                  │
│   [✓] Period 3  11:00 – 11:50 AM   Operating Systems               │
│                                                                    │
│ Reason    Smart India Hackathon finals at IIT Delhi                │
│                                                                    │
│              ↵ apply   esc close   ↑↓ space periods   ctrl+v paste │
╰────────────────────────────────────────────────────────────────────╯
```

* The class's period is **already selected** and the cursor starts in **Reason**, so usually you just type or paste a reason and press `Enter`.
* The period is found by period id, then by start/end time (a double lab class selects both of its periods), then by period or subject name. If the day has only one period, that one is selected. Otherwise you pick it yourself.
* `↑` / `↓` move into the period list, `Space` toggles a period (you can add other periods on the same day), `↓` past the last period goes back to Reason, and typing anything jumps back there too.
* The leave type defaults to **OD** (or the institute's *On Duty* type). `Tab` / `Shift+Tab` (or `←` / `→` in the period list) switch to Medical Leave, Leave or another active `STUD_LEAVE_TYPE`. For whole days, half days or date ranges, use the **Leave** tab (`3`).
* **Copy & paste:** `Cmd+V` / your terminal's paste (bracketed paste) and `Ctrl+V` (reads `pbpaste` on macOS) both paste into the Reason field, and into any other text field in the app. Line breaks in a pasted reason become single spaces. `Ctrl+Y` copies the field's text (never a password or cookie).
* `Enter` applies, and `Esc` closes only the popup. On success you get a toast (`OD applied for Thu, 10 Dec 2026`) and the subject's log reloads to show the new leave. If MyCamu rejects it (holiday, suspension, attendance already present, booking window passed, a leave already on that period), the reason stays in the popup so you can fix it and try again.
* Leave types and each day's periods are fetched once per session and kept in memory. `Ctrl+R` inside the popup retries a failed load.

Under the hood, this uses the same calls as MyCamu's own leave form: `POST /api/rapplication/getAllEnterperises` (leave types), `POST /api/Timetable/get` with `getUniqPrds: true` (the day's periods), and `POST /api/Leave/crtLv` with `FrDt` = `ToDt` = that day, `periods: [<period _id>]`, `LvTy` and `Rson`.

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
