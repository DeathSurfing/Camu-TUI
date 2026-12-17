# Camu-TUI

A calm terminal UI for MyCamu (`student.camu.in`): apply and parent-approve gate passes across a date range, apply for an **OD, Medical Leave or Leave** (full day, half day or period-wise) and cancel it again, browse the **timetable** as a day timeline or a week grid, keep an eye on **attendance**, and apply a **period-wise OD** for any class you were marked absent in. It can also run the gate-pass job weekly through cron.

## Install & Run

**Homebrew** (macOS on Apple Silicon or Intel, and Linux) — shell completions included:

```bash
brew install DeathSurfing/tap/camu
camu
```

**Cargo:**

```bash
cargo install camu-tui --locked
camu
```

Or install from source:

```bash
cargo install --path .
camu
```

Prebuilt tarballs (`camu-vX.Y.Z-<target>.tar.gz` for `aarch64-apple-darwin`, `x86_64-apple-darwin` and `x86_64-unknown-linux-gnu`, plus `SHA256SUMS.txt`) are attached to every [GitHub release](https://github.com/DeathSurfing/Camu-TUI/releases).

### Updating

```bash
camu update --check   # is there a newer version on crates.io? (changes nothing)
camu update           # upgrade: `brew upgrade camu` for Homebrew installs, else `cargo install camu-tui --locked`
camu --version        # camu 0.6.0
```

The TUI also checks crates.io in the background — at most once a day, cached in `~/.config/camu-gatepass-tui/update-check.json`, silently skipped when offline — and shows a subtle `↑ v0.6.0 available` tag on the top bar. The command palette then offers **Update camu-tui (v0.6.0 available)**, which quits and runs the upgrade in your normal terminal. Set `CAMU_NO_UPDATE_CHECK=1` to turn the check off.

### Shell completions

`camu completions zsh|bash|fish` prints a completion script covering every subcommand (`bar`, `update`, `completions`) and flag. Homebrew installs them for you; otherwise:

```bash
# zsh (~/.zshrc)
eval "$(camu completions zsh)"

# bash (~/.bashrc)
eval "$(camu completions bash)"

# fish
camu completions fish > ~/.config/fish/completions/camu.fish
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
| **Defaults** | `6` | Gate pass type, default range, from/to time, reason, day filter, mode, auto-approve, skip duplicates, minimum attendance and **colour theme**. Changes **save automatically**. This view also holds the **weekly auto-run** cron toggle (`t`), a dry run (`x`) and the recent `cron.log` (`l`). |

Switch views with `1`–`6`, `F1`–`F6` or `Tab` / `Shift+Tab`. Press `?` in any view to see its shortcuts, `Ctrl+P` for the command palette, or just click. On an 80-column terminal the tabs shorten to `1 Run  2 Pass  3 Leave  4 Time  5 Att  6 Def`.

### Command palette (`Ctrl+P`)

Press **`Ctrl+P`** in any view to fuzzy-search everything the TUI can do, then press `Enter` to run it:

```
╭ commands ────────────────────────────────────────────────────────────────╮
│ › os                                                             6 of 31 │
│ ──────────────────────────────────────────────────────────────────────── │
│ ▸  SUBJECT  Attendance: Operating Systems (70.0% · attend +6)            │
│    VIEW     Go to Passes                                              2  │
│    SUBJECT  Attendance: Professional Ethics (0.0% · no classes)          │
│                                        ↵ run   ↑↓ tab select   esc close │
╰──────────────────────────────────────────────────────────────────────────╯
```

* Type a few letters in any order of words (`tokyo`, `go def`, `cron`, `os`). Matching is case-insensitive and fuzzy: the letters only have to appear in order. Matches at the start of a word, runs of consecutive letters and exact prefixes rank first, and the matched letters are highlighted.
* `↑` / `↓` or `Tab` / `Shift+Tab` move the selection, `PgUp` / `PgDn` jump a page and `Enter` runs the command. `Esc` or `Ctrl+P` closes the palette without running anything. The query is a real text field with cursor editing, and `Cmd+V` / `Ctrl+V` paste into it.
* The commands are rebuilt from the app's current state every time, so they are always accurate:
  * **Views:** `Go to Run`, `Go to Passes`, `Go to Leave / OD`, `Go to Timetable`, `Go to Attendance`, `Go to Defaults`.
  * **Actions:** `Run gate pass batch`, `Approve all pending passes`, `Reset run dates to defaults`, `Apply OD` / `Apply Medical Leave` / `Apply Leave` (opens the Leave tab with that type picked and the Reason field focused), `Toggle Timetable Day / Week`, `Timetable: Jump to Today`, `Toggle weekly cron (currently ON/OFF)`, `Dry-run weekly cron`, `Refresh all data`, `Clear local cache`, `Update camu-tui (vX.Y.Z available)` (only when a newer release is out), `Sign in / Switch account`, `Toggle Help (?)` and `Quit`.
  * **Themes:** all six, with the active one marked `✓ current`. Picking one recolours the TUI and saves it to `config.json`.
  * **Subjects:** once attendance has loaded, one entry per subject, such as `Attendance: Operating Systems (82.4% · can skip +3)`. Picking one switches to **5 Attendance** and opens that subject's attendance log.
* Each row shows a category badge (`VIEW`, `ACTION`, `THEME`, `SUBJECT`) and, on the right, the key that does the same thing (`Ctrl+S`, `w`, `t` …).

### Mouse

The TUI captures the mouse, and every click target is recorded from the layout as it is drawn, so clicks land exactly on what you see at any terminal size.

| Where | Click | Wheel |
| --- | --- | --- |
| Top bar | a tab label switches to that view; the `CRON ON/OFF` pill opens Defaults on the Cron row | |
| **Run** | Start / End rows focus them, `‹` / `›` step a day, `6 edit` opens Defaults, `▶ Run` starts the batch, `l back to plan` closes the log | scrolls the plan or the run log |
| **Passes** | a row selects that pass | moves the selection |
| **Leave** | a row focuses it; `‹` / `›` cycle Type, Scope and Session or step a date; period checkboxes toggle; the Reason field focuses; `▶ Apply` submits; a Recent row selects it | moves through the form, the periods or Recent |
| **Timetable** | `◂` / `▸` step a day (or a week in the grid); `Day · Week` switches the layout; in the week grid a day column selects that day, and clicking the selected day opens it in the Day view | scrolls the day or the week grid |
| **Attendance** | a subject row selects it (click it again to open its log); in the log, `Absent` / `Present` / `All` filter it, `◂ Subject` goes back, a row selects it, and clicking a selected absent class opens the quick-OD dialog | moves through the subjects or the log |
| **Defaults** | a row focuses it (click the focused row again to change or edit it); checkboxes toggle; `‹ ›` / `◂ ▸` step cyclers, the theme, minimum attendance, range days and times; the AM/PM chip flips | moves through the settings |
| **Sign-in** | Portal / Email / Password / Cookie fields focus; the Remember checkbox toggles; `Sign in` submits; the `ctrl+k` hint switches to session-cookie mode | |
| Dialogs | `y` / `any key` buttons in cancel confirmations; the OD dialog's leave-type `‹ ›`, period checkboxes, Reason field, `↵ apply` and `esc close`; clicking a palette row runs it | moves the palette or OD period selection |

A dialog always gets clicks first. Clicking outside the command palette, help, a cancel confirmation or the OD dialog closes it. Mouse moves and drags are ignored. To select text with the mouse while the TUI is running, hold `Shift` (or `Option` in macOS Terminal / iTerm2).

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

### Colour themes

**6 Defaults → Theme** cycles through six palettes with `←` / `→` (or `Enter` / `Space`). The whole TUI recolours immediately and the choice is saved to `config.json` as `"theme"`:

| Theme | `config.json` | Look |
|---|---|---|
| Default | `default` | the original cyan / green / yellow / red, in your terminal's own colours |
| Tokyo Night | `tokyo_night` | indigo-blue `#7aa2f7`, green `#9ece6a`, amber `#e0af68`, coral `#f7768e` |
| Catppuccin Mocha | `catppuccin_mocha` | mauve `#cba6f7` / blue `#89b4fa`, green `#a6e3a1`, yellow `#f9e2af`, red `#f38ba8` |
| Gruvbox | `gruvbox` | yellow `#fabd2f` / aqua `#8ec07c`, green `#b8bb26`, orange `#fe8019`, red `#fb4934` |
| Nord | `nord` | frost `#88c0d0`, green `#a3be8c`, yellow `#ebcb8b`, red `#bf616a` |
| Minimal Mono | `minimal_mono` | white on grey with muted status tints, for high-contrast or monochrome setups |

Named themes use 24-bit colour. Configs without a `"theme"` key, or with a name the app doesn't know, use `default`.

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
  "num_days": 7,
  "theme": "default"
}
```

The TUI and the weekly cron job (`--run-weekly`) read this same file, so changing a default in the app also changes what cron does. An older `cron.json` is migrated automatically.

## Offline-first cache

`camu` remembers the last data it saw from MyCamu in `~/.config/camu-gatepass-tui/cache.json` (`0600`, written atomically): pass types, leave types, gate passes, leaves & ODs, attendance and the attendance logs you opened, plus the timetables of the 14 most recent days and 4 most recent weeks. The snapshot is tagged with the portal and the student, so switching accounts or portals never shows someone else's data.

When there is a saved session for your portal (and email, if one is configured) and a matching snapshot, `camu` opens straight on your data — instantly, even with no network — and reconnects in the background:

```text
 camu   1 Run  2 Pass 1  3 Leave  4 Time  5 Att  6 Def     Jane Doe   CRON OFF
───────────────────────────────────────────────────────────── ⠋ cached 8m ago ──
```

* **`⠋ cached 8m ago`** — the data is from the cache and a refresh is running. The tag disappears as soon as live data arrives; everything on screen is then refetched quietly.
* **`offline · cached 8m ago`** (amber) — MyCamu couldn't be reached, was rate-limited (HTTP 429) or had a server error. The cached data stays up; press `r` or `Ctrl+R` (or click the tag) to retry. Views with nothing cached say so instead of spinning.
* Only a genuinely rejected session or wrong credentials send you back to the sign-in screen.

Every piece of live data that arrives is written back to the cache. The command palette has **Refresh all data** and **Clear local cache** (deletes `cache.json`; it refills as data loads). `camu --login` skips the cache.

## Signing in

The app signs in with the details in `~/.config/camu-gatepass-tui/cron.env` (saved with `0600` permissions when *Remember* is checked), with `.env` (see `.env.example`), or through the login screen (`Ctrl+L` or `camu --login`). The session cookie is cached in `session.json` (also `0600`), so `/login/validate` is called rarely.

### Rate-limited (HTTP 429)?

You can import the `connect.sid` cookie from a browser tab that is already signed in:

```bash
camu --set-cookie            # paste the value when prompted (keeps it out of shell history)
camu --set-cookie 's%3A…'    # or pass it directly
```

Or press `Ctrl+K` on the login screen and paste the cookie there. Cookie import reuses the student details cached by one earlier successful sign-in.

## Status bar: `camu bar`

`camu bar` prints one line about your day for a menu bar or status line (`camu --bar` works too):

```text
Now: Operating Systems (22m left) · LH-204 | Att: 81.4%
Next: Operating Systems in 14m · LH-204 | Att: 81.4%
Holiday: Republic Day | Att: 81.4%
Classes done · Att: 81.4% · 2 below 75% · 1 pending
```

| Flag | Output |
|---|---|
| *(none)* | the single line above |
| `--json` | `{"text", "state": "now"\|"next"\|"done"\|"holiday"\|"free"\|"offline", "class": {subject, room, start, end, in_minutes, left_minutes}, "attendance": {overall_pct, present, total, min_pct, below_target}, "pending_passes", "cached", "stale", "updated_at", "error"}` |
| `--swiftbar` | a SwiftBar / xbar plugin: the title (`OS in 14m · 81.4%`), then today's periods with times and rooms, attendance with the subjects below target and how many classes to attend, and *Open Camu TUI* / *Refresh* items |
| `--ttl SECS` | refresh from MyCamu at most once per `SECS` (default `300`) |
| `--no-cache` | refresh now |

Bars poll often, so `camu bar` keeps the day's timetable, attendance and pending-pass count in `~/.config/camu-gatepass-tui/bar-cache.json` (`0600`) and asks MyCamu at most once per `--ttl`. A failed refresh isn't retried for at least a minute, and only one process refreshes at a time. Refreshes reuse `session.json` the same way the TUI does. If there is no session, or MyCamu can't be reached, you get `camu: sign in`, `camu: rate-limited` or the last data marked with `~`. The exit code is still 0, so the bar keeps working.

```bash
# tmux (~/.tmux.conf)
set -g status-interval 30
set -g status-right '#(camu bar)'

# SketchyBar (sketchybarrc)
sketchybar --add item camu right \
           --set camu update_freq=30 script='sketchybar --set camu label="$(camu bar)"'

# SwiftBar / xbar: save as ~/SwiftBar/camu.1m.sh and chmod +x
#!/bin/sh
exec /usr/local/bin/camu bar --swiftbar
```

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
camu bar [--json|--swiftbar] [--ttl SECS] [--no-cache]
camu update [--check]
camu completions zsh|bash|fish
camu --version
camu --help
```

## Releasing

Pushing a `v*` tag runs `.github/workflows/release.yml`: `cargo test` and `cargo clippy --all-targets -- -D warnings`, release builds for `aarch64-apple-darwin`, `x86_64-apple-darwin` (cross-compiled on the Apple Silicon runner) and `x86_64-unknown-linux-gnu`, `camu-vX.Y.Z-<target>.tar.gz` archives (binary + `README.md` + `LICENSE`) with `SHA256SUMS.txt` on a GitHub release, and a `Formula/camu.rb` filled in with that version and its checksums (attached to the release). If the `HOMEBREW_TAP_TOKEN` secret is set, the formula is also pushed to [`DeathSurfing/homebrew-tap`](https://github.com/DeathSurfing/homebrew-tap); without it that step is skipped.
