mod academics;
mod api;
mod app;
mod bar;
mod cache;
mod clipboard;
mod completions;
mod config;
mod cron;
mod hitmap;
mod leave;
mod palette;
mod theme;
mod ui;
mod update;

use app::App;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyEventKind,
    MouseButton, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io;
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();

    // Offline, credential-free commands first: no .env / session files are touched.
    match args.get(1).map(String::as_str) {
        Some("--version" | "-V") => {
            println!("camu {}", update::CURRENT_VERSION);
            return Ok(());
        }
        Some("completions") => std::process::exit(completions::run_cli(&args[2..])),
        Some("update") => std::process::exit(update::run_cli(&args[2..])),
        _ => {}
    }

    // Load .env from current dir, next to executable, or ~/.config/camu-gatepass-tui/cron.env
    let _ = dotenvy::dotenv();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let _ = dotenvy::from_path(dir.join(".env"));
    }
    if let Ok(creds) = cron::creds_path()
        && creds.is_file()
    {
        let _ = dotenvy::from_path(creds);
    }

    // Status-bar feed: always one quick line (or JSON / SwiftBar), never a crash.
    if bar::is_invocation(&args) {
        let (out, code) = bar::run(&args[1..]);
        if code == 0 {
            println!("{out}");
        } else {
            eprintln!("{out}");
        }
        std::process::exit(code);
    }

    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return Ok(());
    }

    if let Some(pos) = args.iter().position(|a| a == "--set-cookie" || a.starts_with("--set-cookie=")) {
        let inline = args[pos].strip_prefix("--set-cookie=").map(str::to_string);
        let value = match inline.or_else(|| args.get(pos + 1).filter(|v| !v.starts_with("--")).cloned()) {
            Some(v) if v != "-" => v,
            _ => {
                use std::io::{BufRead, IsTerminal, Write};
                if io::stdin().is_terminal() {
                    eprint!("Paste the connect.sid cookie value and press Enter: ");
                    let _ = io::stderr().flush();
                }
                let mut line = String::new();
                io::stdin().lock().read_line(&mut line)?;
                line
            }
        };
        let saved = api::import_session_cookie(&value)?;
        println!(
            "Session cookie saved for {} ({}). Run `camu` or `camu --check-auth` to verify.",
            saved.ctx.student_name, saved.email
        );
        return Ok(());
    }

    if args.iter().any(|a| a == "--approve-pending") {
        let lines = cron::approve_all_pending_headless()?;
        for line in lines {
            println!("{line}");
        }
        return Ok(());
    }

    if args.iter().any(|a| a == "--run-weekly") {
        let dry_run = args.iter().any(|a| a == "--dry-run");
        let lines = cron::run_weekly_batch(dry_run)?;
        for line in lines {
            println!("{line}");
        }
        return Ok(());
    }

    if args.iter().any(|a| a == "--cron-enable") {
        let mut cfg = config::load();
        if let Ok(url) = std::env::var("CAMU_BASE_URL")
            && !url.trim().is_empty()
        {
            cfg.base_url = url;
        }
        let email = std::env::var("CAMU_EMAIL")
            .or_else(|_| std::env::var("CAMU_PARENT_EMAIL"))
            .ok();
        let password = std::env::var("CAMU_PASSWORD")
            .or_else(|_| std::env::var("CAMU_PARENT_PASSWORD"))
            .ok();
        let creds = match (email.as_deref(), password.as_deref()) {
            (Some(e), Some(p)) if !e.trim().is_empty() && !p.is_empty() => Some((e, p)),
            _ => None,
        };
        let st = cron::enable_cron(&cfg, creds)?;
        println!("Weekly cron ENABLED ({})", cron::CRON_SCHEDULE);
        if let Some(line) = st.crontab_line {
            println!("  {line}");
        }
        return Ok(());
    }

    if args.iter().any(|a| a == "--cron-disable") {
        cron::disable_cron()?;
        println!("Weekly cron DISABLED (removed from crontab).");
        return Ok(());
    }

    if args.iter().any(|a| a == "--cron-status") {
        let st = cron::get_status();
        println!("Enabled: {}", st.enabled);
        println!("Next:    {}", cron::next_thursday_2pm_label());
        if let Some(line) = st.crontab_line {
            println!("Entry:   {line}");
        }
        return Ok(());
    }

    if args.iter().any(|a| a == "--check-auth") {
        let cfg = config::load();
        let base_url = std::env::var("CAMU_BASE_URL").unwrap_or(cfg.base_url);
        let email = std::env::var("CAMU_EMAIL").or_else(|_| std::env::var("CAMU_PARENT_EMAIL")).ok();
        let password = std::env::var("CAMU_PASSWORD").or_else(|_| std::env::var("CAMU_PARENT_PASSWORD")).ok();
        let (ctx, types, book, session) = match (email, password) {
            (Some(e), Some(p)) if !e.trim().is_empty() && !p.is_empty() => {
                let (_c, ctx, types, book, reused) = api::login_or_restore(&base_url, &e, &p)?;
                (ctx, types, book, if reused { "cached" } else { "fresh" })
            }
            _ => {
                let (_c, ctx, types, book, _email) = api::restore_saved_session(Some(&base_url))
                    .map_err(|e| format!("{e} Set CAMU_EMAIL/CAMU_PASSWORD or import a cookie with --set-cookie."))?;
                (ctx, types, book, "cookie")
            }
        };
        println!(
            "OK: {} (role={}, StuID={}, types={}, existing_passes={}, leaves={}, session={session})",
            ctx.student_name,
            ctx.user_type,
            ctx.stu_id,
            types.len(),
            book.passes.len(),
            book.leaves.len(),
        );
        return Ok(());
    }

    let force_login = args.iter().any(|a| a == "--login");

    install_panic_hook();
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableBracketedPaste, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let res = run_loop(&mut terminal, force_login);

    restore_terminal(&mut terminal)?;
    // "Update camu-tui" from the command palette: upgrade once the terminal is back to normal.
    if let Some(latest) = res? {
        std::process::exit(update::install(&latest));
    }
    Ok(())
}

/// Runs the TUI; returns the version to upgrade to when the user picked "Update camu-tui".
fn run_loop(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, force_login: bool) -> io::Result<Option<String>> {
    let mut app = App::new(force_login);

    while !app.should_quit {
        app.on_tick();
        terminal.draw(|f| ui::draw(f, &app))?;

        if event::poll(Duration::from_millis(80))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => app.handle_key(key),
                Event::Paste(text) => app.handle_paste(&text),
                // Clicks and the wheel only: pointer moves / drags would just redraw for nothing.
                Event::Mouse(mouse)
                    if matches!(
                        mouse.kind,
                        MouseEventKind::Down(MouseButton::Left) | MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                    ) =>
                {
                    app.handle_mouse(mouse)
                }
                _ => {}
            }
        }
    }
    Ok(app.update_on_exit.take())
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), DisableMouseCapture, DisableBracketedPaste, LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}

fn install_panic_hook() {
    let original = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste, LeaveAlternateScreen);
        original(info);
    }));
}

const HELP: &str = "camu — MyCamu gate passes, leave / OD, timetable and attendance

USAGE
  camu                      open the TUI (uses saved defaults from ~/.config/camu-gatepass-tui/config.json)
  camu --login              open the TUI on the sign-in screen
  camu update [--check]     upgrade camu (brew upgrade camu, or cargo install camu-tui --locked);
                            --check only reports whether a newer version is on crates.io
  camu completions SHELL    print a zsh | bash | fish completion script
  camu -V, --version        print the version

OFFLINE-FIRST CACHE
  The last data seen (passes, leaves, leave types, attendance + logs, the last 14 days and 4 weeks
  of timetables) is kept in ~/.config/camu-gatepass-tui/cache.json (0600, per account & portal).
  With a saved session, camu opens on it instantly — even offline — and refreshes in the background:
    ⠋ cached 8m ago             refreshing; the tag disappears once live data arrives
    offline · cached 8m ago     MyCamu unreachable / rate-limited; r or ctrl+r retries
  Command palette: Refresh all data · Clear local cache.

UPDATES
  The TUI checks crates.io at most once a day in the background (update-check.json) and shows
  `v0.6.0 available` in the top bar; the palette's `Update camu-tui` upgrades on exit.
  Set CAMU_NO_UPDATE_CHECK=1 to turn the check off.

SHELL COMPLETIONS
  zsh:   eval \"$(camu completions zsh)\"       (add to ~/.zshrc)
  bash:  eval \"$(camu completions bash)\"      (add to ~/.bashrc)
  fish:  camu completions fish > ~/.config/fish/completions/camu.fish
  Homebrew installs all three automatically.

VIEWS (1–6, F1–F6 or tab / shift+tab)
  1 Run · 2 Passes · 3 Leave · 4 Timetable · 5 Attendance · 6 Defaults      press ? in any view for its keys

COMMAND PALETTE (ctrl+p)
  Fuzzy-search every view and action: type a few letters (`tokyo`, `os att`, `cron`), ↑/↓ or tab to pick,
  ↵ runs it, esc or ctrl+p closes. Covers views, run / approve / reset dates, Apply OD · Medical · Leave,
  Day/Week and today, the cron toggle and dry run, all six themes, each attendance subject (opens its log),
  refresh all data, clear local cache, update camu-tui (when a newer version is out), sign in, help and quit.

MOUSE
  Click tabs, the CRON pill, rows, checkboxes, ‹ › / ◂ ▸ steppers, Day · Week, ▶ Run / ▶ Apply and modal
  buttons; click a selected subject / week day / absent class again to open it; click outside a dialog to
  close it; the wheel scrolls lists, logs and the palette. Hold shift (option on macOS) to select text.

TIMETABLE
  4 Timetable → w toggles the Day timeline ↔ the Week grid (Mon–Sat, plus Sun when it has classes).
  ←/→ ±1 day (crosses into the next/previous week), [ ] or shift+←/→ ±1 week, t today, r refresh.
  Week grid: ↑/↓ j/k pgup/pgdn scroll, ↵ opens the selected day in the Day view.

LEAVE / OD
  3 Leave → pick Type (OD · Medical Leave · Leave …) and Scope (Full day · Half day · Period-wise),
  set the dates (←/→ ±1 day, shift ±7, e types one), type or paste (cmd/ctrl+v) a reason,
  then ↵ on ▶ Apply or ctrl+s.  ↓ past Apply (or l) browses recent leaves; c cancels a submitted one.
  Quick OD: 5 Attendance → ↵ on a subject → ↵ on an absent class.

STATUS BAR  (macOS menu bar · SketchyBar · SwiftBar / xbar · tmux)
  camu bar                  one line: `Next: Operating Systems in 14m · LH-204 | Att: 81.4%`
  camu bar --json           JSON (text, state, class, attendance, pending_passes, cached, updated_at)
  camu bar --swiftbar       SwiftBar / xbar plugin output (title + today's periods dropdown)
  camu bar --ttl SECS       refresh MyCamu at most once per SECS (default 300; cached in bar-cache.json)
  camu bar --no-cache       refresh now (reuses the saved session)      also: camu --bar …
    tmux:       set -g status-right '#(camu bar)'   ·   set -g status-interval 30
    SwiftBar:   ~/SwiftBar/camu.1m.sh  →  #!/bin/sh  +  exec camu bar --swiftbar

THEMES
  6 Defaults → Theme: Default · Tokyo Night · Catppuccin Mocha · Gruvbox · Nord · Minimal Mono
  (←/→ or ↵ cycles; the whole TUI recolours live and the choice is saved to config.json)

HEADLESS
  --approve-pending         approve every pending (SUB) gate pass
  --run-weekly [--dry-run]  apply the next week using your saved defaults (what cron runs)
  --cron-enable             install the weekly cron job (Thu 2:00 PM IST)
  --cron-disable            remove the weekly cron job
  --cron-status             show cron status and the next run
  --check-auth              verify credentials or the cached session
  --set-cookie [VALUE|-]    import a browser connect.sid cookie into the cached session
                            (use when /login/validate is rate-limited; reads stdin if VALUE is omitted)
  -V, --version             print the version
  -h, --help                show this help
";
