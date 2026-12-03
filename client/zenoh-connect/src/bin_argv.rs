//! Early argv gate for env-configured bins (client / e2e-probe).
//!
//! Guarantees: `-h`/`--help` alone prints usage and exits 0 before network/login;
//! allowlisted non-help flags continue boot; any other argv (including help mixed
//! with flags) exits 2 without booting.
//! Non-guarantees: full CLI parsing; subcommands; clap compatibility.
//!
//! `early_cli_or_exit*` callers must pass `usage` ending with `\n` (`print!` / `eprint!`
//! do not append a trailing newline).

/// Classified argv after skipping argv[0].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EarlyCli {
    /// No arguments — continue boot.
    Continue,
    /// Solely `-h` / `--help` — print usage, exit 0.
    Help,
    /// `-h`/`--help` combined with other args — print usage + error, exit 2.
    HelpMixed(String),
    /// Unexpected args (no help) — print error only, exit 2.
    Unexpected(String),
}

fn is_help(arg: &str) -> bool {
    arg == "-h" || arg == "--help"
}

/// Classify process args (already without program name).
///
/// `allowed` non-help flags are treated as continue-boot when every arg is either
/// help or in the allowlist (help alone → [`EarlyCli::Help`]; help+other → mixed).
pub fn classify_args_allowing<I, S>(args: I, allowed: &[&str]) -> EarlyCli
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    if args.is_empty() {
        return EarlyCli::Continue;
    }

    let (help, other): (Vec<_>, Vec<_>) = args.iter().partition(|a| is_help(a));
    if !help.is_empty() {
        if other.is_empty() {
            return EarlyCli::Help;
        }
        return EarlyCli::HelpMixed(format!(
            "error: -h/--help cannot be combined with other arguments: {}\nConfiguration uses environment variables.",
            other
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }

    let unknown: Vec<&str> = other
        .iter()
        .map(|s| s.as_str())
        .filter(|a| !allowed.iter().any(|ok| ok == a))
        .collect();
    if unknown.is_empty() {
        return EarlyCli::Continue;
    }

    EarlyCli::Unexpected(format!(
        "error: unexpected argument(s): {}\nConfiguration uses environment variables. Try --help.",
        unknown.join(" ")
    ))
}

/// Classify with an empty allowlist (help only).
pub fn classify_args<I, S>(args: I) -> EarlyCli
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    classify_args_allowing(args, &[])
}

fn exit_on_early_cli(usage: &str, classified: EarlyCli) {
    match classified {
        EarlyCli::Continue => {}
        EarlyCli::Help => {
            print!("{usage}");
            std::process::exit(0);
        }
        EarlyCli::HelpMixed(msg) => {
            eprint!("{usage}");
            eprintln!("{msg}");
            std::process::exit(2);
        }
        EarlyCli::Unexpected(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    }
}

/// Exit before boot when argv asks for help or passes unsupported flags.
///
/// `usage` must end with `\n`. It is printed to stdout on sole `-h`/`--help`, or to
/// stderr when help is mixed with other arguments.
pub fn early_cli_or_exit(usage: &str) {
    early_cli_or_exit_allowing(usage, &[]);
}

/// Like [`early_cli_or_exit`], but allowlisted flags continue boot.
pub fn early_cli_or_exit_allowing(usage: &str, allowed: &[&str]) {
    exit_on_early_cli(
        usage,
        classify_args_allowing(std::env::args().skip(1), allowed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_continues() {
        assert_eq!(classify_args(None::<&str>), EarlyCli::Continue);
        assert_eq!(classify_args(Vec::<&str>::new()), EarlyCli::Continue);
    }

    #[test]
    fn help_alone() {
        assert_eq!(classify_args(["-h"]), EarlyCli::Help);
        assert_eq!(classify_args(["--help"]), EarlyCli::Help);
    }

    #[test]
    fn both_help_flags_alone_is_help() {
        assert_eq!(classify_args(["-h", "--help"]), EarlyCli::Help);
        assert_eq!(classify_args(["--help", "-h"]), EarlyCli::Help);
    }

    #[test]
    fn help_mixed_is_error() {
        match classify_args(["--help", "--bogus"]) {
            EarlyCli::HelpMixed(msg) => {
                assert!(msg.contains("-h/--help cannot be combined"));
                assert!(msg.contains("--bogus"));
            }
            other => panic!("expected HelpMixed, got {other:?}"),
        }
        match classify_args(["foo", "-h"]) {
            EarlyCli::HelpMixed(msg) => {
                assert!(msg.contains("-h/--help cannot be combined"));
                assert!(msg.contains("foo"));
            }
            other => panic!("expected HelpMixed, got {other:?}"),
        }
    }

    #[test]
    fn unknown_is_error() {
        match classify_args(["--bogus"]) {
            EarlyCli::Unexpected(msg) => {
                assert!(msg.contains("--bogus"));
                assert!(msg.contains("Try --help"));
            }
            other => panic!("expected Unexpected, got {other:?}"),
        }
    }

    #[test]
    fn allowlisted_flag_continues() {
        assert_eq!(
            classify_args_allowing(["--xremulator"], &["--xremulator"]),
            EarlyCli::Continue
        );
    }

    #[test]
    fn allowlisted_plus_unknown_is_error() {
        match classify_args_allowing(["--xremulator", "--bogus"], &["--xremulator"]) {
            EarlyCli::Unexpected(msg) => {
                assert!(msg.contains("--bogus"));
                assert!(!msg.contains("--xremulator"));
            }
            other => panic!("expected Unexpected, got {other:?}"),
        }
    }
}
