# Camu-TUI

Rust terminal UI to apply and parent-approve MyCamu (`student.camu.in`) gate passes across a date range, with a toggleable weekly cron job.

## Features

- **Single parent login** — creates gate passes on behalf of the student (`Type: "parent"`) and immediately approves them in the same session.
- **Date range batching (`[F1] Apply Range`)** — apply across any inclusive start/end date range with day filters (`Every day`, `Weekends only`, `Weekdays only`), `One pass per day` or `Single spanning pass` mode, automatic duplicate-date skipping, live preview, and progress bar.
- **Existing passes (`[F2] Passes`)** — browse recent gate passes, approve pending passes (`a`), cancel active passes (`c` + `y`), and refresh (`r`).
- **Weekly cron toggle (`[F3] Cron`)** — enable/disable a `crontab` job (`0 14 * * 4`, every Thursday at 2:00 PM IST) that applies and parent-approves the entire following week (Fri–Thu, 7 days), sync settings from the form (`s`), run a live dry-run (`x`), and inspect `~/.config/camu-gatepass-tui/cron.log`.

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

Credentials can be entered in the TUI login screen, loaded from `.env` (see `.env.example`), or loaded automatically from `~/.config/camu-gatepass-tui/cron.env` (`0600` permissions) once cron is enabled.

## Headless CLI flags

```bash
camu --approve-pending
camu --cron-status
camu --cron-enable
camu --cron-disable
camu --run-weekly --dry-run
camu --run-weekly
camu --check-auth
```
