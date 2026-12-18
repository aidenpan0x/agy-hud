use agy_hud::commands::{is_subcommand, run_subcommand};
use agy_hud::execute_statusline_input;
use std::io::{IsTerminal, Read};
use std::process::ExitCode;

const MAX_STDIN_BYTES: u64 = 4 * 1024 * 1024;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // 1. CLI Management Subcommand Mode (strict non-zero exit code on errors)
    if let Some(first) = args.first()
        && is_subcommand(first)
    {
        return match run_subcommand(&args) {
            Ok(lines) => {
                for line in lines {
                    println!("{line}");
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("agy-hud: {err}");
                ExitCode::FAILURE
            }
        };
    }

    // 2. Statusline Pipe Mode (always exit 0 to prevent host statusLine circuit-breaker)
    if is_hud_disabled() {
        return ExitCode::SUCCESS;
    }

    let extra_cmd = parse_extra_cmd_flag(&args);
    let raw_stdin = read_stdin_nonblocking_if_tty();
    let lines = execute_statusline_input(&raw_stdin, extra_cmd.as_deref());
    for line in lines {
        println!("{line}");
    }
    ExitCode::SUCCESS
}

fn is_hud_disabled() -> bool {
    std::env::var("AGY_HUD_DISABLE").as_deref() == Ok("1")
        || std::env::var("CLAUDE_HUD_DISABLE").as_deref() == Ok("1")
}

fn parse_extra_cmd_flag(args: &[String]) -> Option<String> {
    let mut idx = 0usize;
    while idx < args.len() {
        if args[idx] == "--extra-cmd" {
            return args.get(idx + 1).cloned();
        }
        if let Some(inline) = args[idx].strip_prefix("--extra-cmd=") {
            return Some(inline.to_owned());
        }
        idx += 1;
    }
    None
}

fn read_stdin_nonblocking_if_tty() -> String {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return String::new();
    }
    let mut buf = Vec::new();
    if stdin.take(MAX_STDIN_BYTES).read_to_end(&mut buf).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&buf).into_owned()
}
