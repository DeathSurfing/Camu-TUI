mod api;
mod app;
mod cron;
mod ui;

use app::App;
use crossterm::event::{self, Event, KeyEventKind};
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
        let mut cfg = cron::load_config();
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
        let base_url = std::env::var("CAMU_BASE_URL").unwrap_or_else(|_| api::DEFAULT_BASE_URL.to_string());
        let email = std::env::var("CAMU_EMAIL")
            .or_else(|_| std::env::var("CAMU_PARENT_EMAIL"))
            .map_err(|_| "Set CAMU_EMAIL and CAMU_PASSWORD to use --check-auth")?;
        let password = std::env::var("CAMU_PASSWORD")
            .or_else(|_| std::env::var("CAMU_PARENT_PASSWORD"))
            .map_err(|_| "Set CAMU_EMAIL and CAMU_PASSWORD to use --check-auth")?;
        let mut client = api::CamuClient::new(&base_url)?;
        let ctx = client.login(&email, &password)?;
        let types = client.get_gatepass_types()?;
        let passes = client.list_gatepasses(&ctx.stu_id)?;
        println!(
            "OK: {} (role={}, StuID={}, types={}, existing_passes={})",
            ctx.student_name,
            ctx.user_type,
            ctx.stu_id,
            types.len(),
            passes.len()
        );
        return Ok(());
    }

    let force_login = args.iter().any(|a| a == "--login");

    install_panic_hook();
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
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

        if event::poll(Duration::from_millis(80))?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            app.handle_key(key);
        }
    }
    Ok(())
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}

fn install_panic_hook() {
    let original = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        original(info);
    }));
}
