mod academics;
mod api;
mod app;
mod config;
mod cron;
mod ui;

use app::App;
use crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io;
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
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

    let args: Vec<String> = std::env::args().collect();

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
        let (ctx, types, passes, session) = match (email, password) {
            (Some(e), Some(p)) if !e.trim().is_empty() && !p.is_empty() => {
                let (_c, ctx, types, passes, reused) = api::login_or_restore(&base_url, &e, &p)?;
                (ctx, types, passes, if reused { "cached" } else { "fresh" })
            }
            _ => {
                let (_c, ctx, types, passes, _email) = api::restore_saved_session(Some(&base_url))
                    .map_err(|e| format!("{e} Set CAMU_EMAIL/CAMU_PASSWORD or import a cookie with --set-cookie."))?;
                (ctx, types, passes, "cookie")
            }
        };
        println!(
            "OK: {} (role={}, StuID={}, types={}, existing_passes={}, session={session})",
            ctx.student_name,
            ctx.user_type,
            ctx.stu_id,
            types.len(),
            passes.len(),
        );
        return Ok(());
    }

    let force_login = args.iter().any(|a| a == "--login");

    install_panic_hook();
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableBracketedPaste)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let res = run_loop(&mut terminal, force_login);

    restore_terminal(&mut terminal)?;
    res?;
    Ok(())
}

fn run_loop(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, force_login: bool) -> io::Result<()> {
    let mut app = App::new(force_login);

    while !app.should_quit {
        app.on_tick();
        terminal.draw(|f| ui::draw(f, &app))?;

        if event::poll(Duration::from_millis(80))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => app.handle_key(key),
                Event::Paste(text) => app.handle_paste(&text),
                _ => {}
            }
        }
    }
    Ok(())
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), DisableBracketedPaste, LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}

fn install_panic_hook() {
    let original = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen);
        original(info);
    }));
}

const HELP: &str = "camu — apply & parent-approve MyCamu gate passes

USAGE
  camu                      open the TUI (uses saved defaults from ~/.config/camu-gatepass-tui/config.json)
  camu --login              open the TUI on the sign-in screen

VIEWS (1–5, F1–F5 or tab)
  1 Run · 2 Passes · 3 Timetable · 4 Attendance · 5 Defaults      press ? in any view for its keys

HEADLESS
  --approve-pending         approve every pending (SUB) gate pass
  --run-weekly [--dry-run]  apply the next week using your saved defaults (what cron runs)
  --cron-enable             install the weekly cron job (Thu 2:00 PM IST)
  --cron-disable            remove the weekly cron job
  --cron-status             show cron status and the next run
  --check-auth              verify credentials or the cached session
  --set-cookie [VALUE|-]    import a browser connect.sid cookie into the cached session
                            (use when /login/validate is rate-limited; reads stdin if VALUE is omitted)
  -h, --help                show this help
";
