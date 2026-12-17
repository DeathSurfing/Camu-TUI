//! `camu completions <zsh|bash|fish>`: ready-to-eval shell completion scripts (no extra crates).

/// `(flag, description)` for the top-level `camu` command.
pub const ROOT_FLAGS: &[(&str, &str)] = &[
    ("--login", "open the TUI on the sign-in screen"),
    ("--approve-pending", "approve every pending gate pass"),
    ("--run-weekly", "apply next week with your saved defaults"),
    ("--dry-run", "with --run-weekly: show what would be applied"),
    ("--cron-enable", "install the weekly cron job"),
    ("--cron-disable", "remove the weekly cron job"),
    ("--cron-status", "show cron status and the next run"),
    ("--check-auth", "verify credentials or the cached session"),
    ("--set-cookie", "import a browser connect.sid cookie"),
    ("--bar", "status-bar feed (same as `camu bar`)"),
    ("--version", "print the version"),
    ("--help", "show help"),
];

/// `(name, description)` subcommands.
pub const SUBCOMMANDS: &[(&str, &str)] = &[
    ("bar", "one-line status-bar feed (tmux, SwiftBar, SketchyBar)"),
    ("update", "upgrade camu (Homebrew or cargo)"),
    ("completions", "print a shell completion script"),
];

pub const BAR_FLAGS: &[(&str, &str)] = &[
    ("--json", "JSON output"),
    ("--swiftbar", "SwiftBar plugin output"),
    ("--xbar", "xbar plugin output"),
    ("--plain", "plain one-line output"),
    ("--ttl", "refresh MyCamu at most once per SECS"),
    ("--no-cache", "refresh now"),
    ("--help", "show bar help"),
];

pub const UPDATE_FLAGS: &[(&str, &str)] = &[
    ("--check", "only check for a newer version"),
    ("--help", "show update help"),
];

pub const SHELLS: &[&str] = &["zsh", "bash", "fish"];

pub const USAGE: &str = "usage: camu completions <zsh|bash|fish>

  zsh:   echo 'eval \"$(camu completions zsh)\"' >> ~/.zshrc
  bash:  echo 'eval \"$(camu completions bash)\"' >> ~/.bashrc
  fish:  camu completions fish > ~/.config/fish/completions/camu.fish
";

/// The completion script for `shell`, or a clean error for anything else.
pub fn generate(shell: &str) -> Result<String, String> {
    match shell.trim().to_ascii_lowercase().as_str() {
        "zsh" => Ok(zsh()),
        "bash" => Ok(bash()),
        "fish" => Ok(fish()),
        "" => Err(format!("camu completions: missing shell\n\n{USAGE}")),
        other => Err(format!("camu completions: unsupported shell '{other}' (expected zsh, bash or fish)\n\n{USAGE}")),
    }
}

/// `camu completions …` from `main`: returns the process exit code.
pub fn run_cli(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{USAGE}");
        return 0;
    }
    match generate(args.first().map(String::as_str).unwrap_or("")) {
        Ok(script) => {
            print!("{script}");
            0
        }
        Err(e) => {
            eprint!("{e}");
            2
        }
    }
}

fn words(list: &[(&str, &str)]) -> String {
    list.iter().map(|(w, _)| *w).collect::<Vec<_>>().join(" ")
}

/// Escapes `'`, `[`, `]` and `:` for a zsh `_arguments` / `_describe` spec.
fn zsh_desc(d: &str) -> String {
    d.replace('\'', "'\\''").replace('[', "\\[").replace(']', "\\]").replace(':', "\\:")
}

fn zsh() -> String {
    let mut root = String::new();
    for (f, d) in ROOT_FLAGS {
        let spec = match *f {
            "--set-cookie" => format!("    '{f}=[{}]:cookie value:' \\\n", zsh_desc(d)),
            "--version" => format!("    '(-V --version)'{{-V,--version}}'[{}]' \\\n", zsh_desc(d)),
            "--help" => format!("    '(-h --help)'{{-h,--help}}'[{}]' \\\n", zsh_desc(d)),
            _ => format!("    '{f}[{}]' \\\n", zsh_desc(d)),
        };
        root.push_str(&spec);
    }
    let subs = SUBCOMMANDS
        .iter()
        .map(|(n, d)| format!("        '{n}:{}'", zsh_desc(d)))
        .collect::<Vec<_>>()
        .join("\n");
    let flags = |list: &[(&str, &str)]| {
        list.iter()
            .map(|(f, d)| match *f {
                "--ttl" => format!("            '{f}[{}]:seconds:' \\", zsh_desc(d)),
                _ => format!("            '{f}[{}]' \\", zsh_desc(d)),
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!(
        r#"#compdef camu
# zsh completion for camu — eval "$(camu completions zsh)" or save as _camu on your $fpath

_camu() {{
    local curcontext="$curcontext" state line
    typeset -A opt_args
    local -a subcommands
    subcommands=(
{subs}
    )

    _arguments -C \
{root}    '1: :->cmd' \
    '*:: :->args'

    case $state in
        cmd)
            _describe -t commands 'camu command' subcommands
            ;;
        args)
            case $line[1] in
                bar)
                    _arguments \
{bar}
                        && return 0
                    ;;
                update)
                    _arguments \
{update}
                        && return 0
                    ;;
                completions)
                    _arguments '1:shell:(zsh bash fish)' && return 0
                    ;;
            esac
            ;;
    esac
}}

if [ "$funcstack[1]" = "_camu" ]; then
    _camu "$@"
else
    compdef _camu camu
fi
"#,
        bar = flags(BAR_FLAGS),
        update = flags(UPDATE_FLAGS),
    )
}

fn bash() -> String {
    format!(
        r#"# bash completion for camu — eval "$(camu completions bash)"
_camu() {{
    local cur prev cmd
    COMPREPLY=()
    cur="${{COMP_WORDS[COMP_CWORD]}}"
    prev="${{COMP_WORDS[COMP_CWORD-1]}}"
    cmd="${{COMP_WORDS[1]}}"

    case "$cmd" in
        bar)
            if [ "$prev" = "--ttl" ]; then
                COMPREPLY=( $(compgen -W "60 300 600 900" -- "$cur") )
            else
                COMPREPLY=( $(compgen -W "{bar}" -- "$cur") )
            fi
            return 0
            ;;
        update)
            COMPREPLY=( $(compgen -W "{update}" -- "$cur") )
            return 0
            ;;
        completions)
            [ "$COMP_CWORD" -eq 2 ] && COMPREPLY=( $(compgen -W "{shells}" -- "$cur") )
            return 0
            ;;
    esac

    if [ "$COMP_CWORD" -eq 1 ]; then
        COMPREPLY=( $(compgen -W "{subs} {root} -V -h" -- "$cur") )
    else
        COMPREPLY=( $(compgen -W "{root}" -- "$cur") )
    fi
    return 0
}}
complete -F _camu camu
"#,
        bar = words(BAR_FLAGS),
        update = words(UPDATE_FLAGS),
        shells = SHELLS.join(" "),
        subs = words(SUBCOMMANDS),
        root = words(ROOT_FLAGS),
    )
}

fn fish_desc(d: &str) -> String {
    d.replace('\\', "\\\\").replace('\'', "\\'")
}

fn fish() -> String {
    let mut out = String::from(
        "# fish completion for camu — camu completions fish > ~/.config/fish/completions/camu.fish\n\
         complete -c camu -f\n",
    );
    let subs = words(SUBCOMMANDS);
    for (n, d) in SUBCOMMANDS {
        out.push_str(&format!(
            "complete -c camu -n 'not __fish_seen_subcommand_from {subs}' -a {n} -d '{}'\n",
            fish_desc(d)
        ));
    }
    for (f, d) in ROOT_FLAGS {
        let long = f.trim_start_matches("--");
        let short = match *f {
            "--version" => " -s V",
            "--help" => " -s h",
            _ => "",
        };
        let arg = if *f == "--set-cookie" { " -r" } else { "" };
        out.push_str(&format!(
            "complete -c camu -n 'not __fish_seen_subcommand_from {subs}' -l {long}{short}{arg} -d '{}'\n",
            fish_desc(d)
        ));
    }
    for (f, d) in BAR_FLAGS {
        let arg = if *f == "--ttl" { " -r" } else { "" };
        out.push_str(&format!(
            "complete -c camu -n '__fish_seen_subcommand_from bar' -l {}{arg} -d '{}'\n",
            f.trim_start_matches("--"),
            fish_desc(d)
        ));
    }
    for (f, d) in UPDATE_FLAGS {
        out.push_str(&format!(
            "complete -c camu -n '__fish_seen_subcommand_from update' -l {} -d '{}'\n",
            f.trim_start_matches("--"),
            fish_desc(d)
        ));
    }
    out.push_str(&format!(
        "complete -c camu -n '__fish_seen_subcommand_from completions' -a '{}' -d 'shell'\n",
        SHELLS.join(" ")
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_FLAGS: &[&str] = &[
        "--json",
        "--swiftbar",
        "--xbar",
        "--ttl",
        "--no-cache",
        "--check",
        "--run-weekly",
        "--dry-run",
        "--cron-enable",
        "--cron-disable",
        "--cron-status",
        "--approve-pending",
        "--set-cookie",
        "--check-auth",
        "--login",
        "--version",
        "--help",
    ];

    /// Fish writes long flags without their dashes (`-l json`).
    fn has_flag(script: &str, shell: &str, flag: &str) -> bool {
        match shell {
            "fish" => script.contains(&format!("-l {}", flag.trim_start_matches("--"))),
            _ => script.contains(flag),
        }
    }

    #[test]
    fn every_shell_covers_all_subcommands_and_flags() {
        for shell in SHELLS {
            let script = generate(shell).unwrap();
            assert!(script.ends_with('\n'), "{shell}");
            for sub in ["bar", "update", "completions"] {
                assert!(script.contains(sub), "{shell} is missing {sub}");
            }
            for flag in KEY_FLAGS {
                assert!(has_flag(&script, shell, flag), "{shell} is missing {flag}");
            }
            for s in SHELLS {
                assert!(script.contains(s), "{shell} offers the shell name {s}");
            }
        }
    }

    #[test]
    fn scripts_have_their_shell_specific_hooks() {
        let zsh = generate("zsh").unwrap();
        assert!(zsh.starts_with("#compdef camu"));
        assert!(zsh.contains("compdef _camu camu") && zsh.contains("_arguments") && zsh.contains("'(-V --version)'"));
        // Every zsh spec line is properly quoted (an odd number of quotes breaks `eval`).
        for line in zsh.lines().filter(|l| l.trim_start().starts_with("'--")) {
            assert_eq!(line.matches('\'').count() % 2, 0, "{line}");
        }
        let bash = generate("bash").unwrap();
        assert!(bash.contains("complete -F _camu camu") && bash.contains("compgen -W"));
        assert!(bash.contains("${COMP_WORDS[COMP_CWORD]}"), "braces are not mangled by format!");
        let fish = generate("fish").unwrap();
        assert!(fish.contains("complete -c camu -f"));
        assert!(fish.contains("-l version -s V") && fish.contains("-l help -s h"));
        assert!(fish.contains("__fish_seen_subcommand_from bar' -l ttl -r"));
        assert_eq!(generate(" ZSH ").unwrap(), zsh, "shell names are case-insensitive");
    }

    #[test]
    fn unknown_or_missing_shell_is_a_clean_error() {
        let err = generate("powershell").unwrap_err();
        assert!(err.contains("unsupported shell 'powershell'") && err.contains("usage: camu completions"));
        assert!(generate("").unwrap_err().contains("missing shell"));
    }
}
