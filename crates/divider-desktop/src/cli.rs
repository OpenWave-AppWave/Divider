//! Command line of `divider-desktop` (contracts/cli.md).

use std::path::PathBuf;

/// What the user asked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    /// Force the opaque fallback.
    pub opaque: bool,
    /// The demo workspace (spec 008): canned sessions, no host connection.
    pub demo: bool,
    /// Replay panes to open instead of reopening this computer's sessions.
    pub replays: Vec<PathBuf>,
    /// SSH host (config name or `user@host`) of a remote pane opened at start; in `--bench`
    /// it enables the SC-003 echo-latency scenario.
    pub remote: Option<String>,
    /// Benchmark mode, when set.
    pub bench: Option<BenchOptions>,
    /// Started by the launcher after it rolled back from this version (spec 013).
    pub rolled_back: Option<String>,
}

/// Benchmark flags.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BenchOptions {
    pub workloads: Option<PathBuf>,
    pub out: Option<PathBuf>,
    /// Scenario ids to run; empty means all.
    pub only: Vec<String>,
    /// Windows Terminal's time for the 100 MB dump, seconds.
    pub wt_dump_secs: Option<f64>,
}

/// The parse result.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

pub const USAGE: &str = "\
Usage:
  divider-desktop [--opaque] [--remote <ssh-host>] [--replay <file>]...
  divider-desktop --demo [--opaque]
  divider-desktop --bench [--workloads <dir>] [--out <dir>] [--only <id>[,<id>...]]
                  [--wt-dump-secs <seconds>] [--remote <ssh-host>] [--opaque]
  divider-desktop --help | --version";

/// Parses the arguments after the program name.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut options = Options::default();
    let mut bench = false;
    let mut flags = BenchOptions::default();
    let mut bench_only_flag = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .filter(|v| !v.starts_with("--"))
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match arg.as_str() {
            "--help" | "-h" => return Ok(Command::Help),
            "--version" | "-V" => return Ok(Command::Version),
            "--demo" => options.demo = true,
            "--opaque" => options.opaque = true,
            "--replay" => options.replays.push(PathBuf::from(value("--replay")?)),
            "--remote" => {
                if options.remote.is_some() {
                    return Err("--remote can be given once".into());
                }
                options.remote = Some(value("--remote")?);
            }
            "--bench" => bench = true,
            "--rolled-back" => options.rolled_back = Some(value("--rolled-back")?),
            "--workloads" => {
                flags.workloads = Some(PathBuf::from(value("--workloads")?));
                bench_only_flag.get_or_insert("--workloads");
            }
            "--out" => {
                flags.out = Some(PathBuf::from(value("--out")?));
                bench_only_flag.get_or_insert("--out");
            }
            "--only" => {
                let list = value("--only")?;
                flags.only = list
                    .split(',')
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .collect();
                if flags.only.is_empty() {
                    return Err("--only needs at least one scenario id".into());
                }
                bench_only_flag.get_or_insert("--only");
            }
            "--wt-dump-secs" => {
                let text = value("--wt-dump-secs")?;
                let secs: f64 = text
                    .parse()
                    .ok()
                    .filter(|s: &f64| s.is_finite() && *s > 0.0)
                    .ok_or_else(|| {
                        format!("--wt-dump-secs needs a positive number, got {text:?}")
                    })?;
                flags.wt_dump_secs = Some(secs);
                bench_only_flag.get_or_insert("--wt-dump-secs");
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if options.demo && (bench || options.remote.is_some() || !options.replays.is_empty()) {
        return Err("--demo cannot be combined with --bench, --remote or --replay".into());
    }
    if bench {
        if !options.replays.is_empty() {
            return Err("--replay cannot be combined with --bench".into());
        }
        options.bench = Some(flags);
    } else if let Some(flag) = bench_only_flag {
        return Err(format!("{flag} needs --bench"));
    }
    Ok(Command::Run(options))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, String> {
        parse(args.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn rolled_back_names_the_failed_version() {
        let Ok(Command::Run(options)) = run(&["--rolled-back", "0.3.0-preview.4"]) else {
            panic!("expected a run");
        };
        assert_eq!(options.rolled_back.as_deref(), Some("0.3.0-preview.4"));
        assert!(run(&["--rolled-back"]).is_err());
    }

    #[test]
    fn no_arguments_is_a_normal_run() {
        assert_eq!(run(&[]), Ok(Command::Run(Options::default())));
    }

    #[test]
    fn remote_opens_one_host_and_combines_with_bench() {
        let Ok(Command::Run(options)) = run(&["--remote", "vps"]) else {
            panic!("expected a run");
        };
        assert_eq!(options.remote.as_deref(), Some("vps"));
        let Ok(Command::Run(options)) = run(&["--bench", "--remote", "me@vps"]) else {
            panic!("expected a run");
        };
        assert_eq!(options.remote.as_deref(), Some("me@vps"));
        assert!(options.bench.is_some());
        assert!(run(&["--remote"]).unwrap_err().contains("needs a value"));
        assert!(
            run(&["--remote", "a", "--remote", "b"])
                .unwrap_err()
                .contains("once")
        );
    }

    #[test]
    fn replays_repeat_and_opaque_applies() {
        let Ok(Command::Run(options)) =
            run(&["--replay", "a.vt", "--opaque", "--replay", "b.cast"])
        else {
            panic!("expected a run");
        };
        assert!(options.opaque);
        assert_eq!(
            options.replays,
            vec![PathBuf::from("a.vt"), PathBuf::from("b.cast")]
        );
        assert_eq!(options.bench, None);
    }

    #[test]
    fn bench_flags_are_parsed() {
        let Ok(Command::Run(options)) = run(&[
            "--bench",
            "--workloads",
            "w",
            "--out",
            "o",
            "--only",
            "flood_dense, dump_100mb,",
            "--wt-dump-secs",
            "12.5",
        ]) else {
            panic!("expected a run");
        };
        let bench = options.bench.unwrap();
        assert_eq!(bench.workloads, Some(PathBuf::from("w")));
        assert_eq!(bench.out, Some(PathBuf::from("o")));
        assert_eq!(bench.only, vec!["flood_dense", "dump_100mb"]);
        assert_eq!(bench.wt_dump_secs, Some(12.5));
    }

    #[test]
    fn errors_name_the_problem() {
        let cases: &[(&[&str], &str)] = &[
            (&["--replay"], "--replay needs a value"),
            (&["--replay", "--opaque"], "--replay needs a value"),
            (&["--frobnicate"], "unknown argument"),
            (&["--only", "x"], "--only needs --bench"),
            (&["--bench", "--only", ","], "at least one"),
            (&["--bench", "--wt-dump-secs", "abc"], "positive number"),
            (&["--bench", "--wt-dump-secs", "-3"], "positive number"),
            (&["--bench", "--replay", "a.vt"], "cannot be combined"),
        ];
        for (args, expected) in cases {
            let error = run(args).unwrap_err();
            assert!(error.contains(expected), "{args:?}: {error}");
        }
    }

    #[test]
    fn demo_stands_alone() {
        let Ok(Command::Run(options)) = run(&["--demo", "--opaque"]) else {
            panic!("expected a run");
        };
        assert!(options.demo && options.opaque);
        for args in [
            &["--demo", "--bench"][..],
            &["--demo", "--remote", "vps"],
            &["--replay", "a.vt", "--demo"],
        ] {
            assert!(run(args).unwrap_err().contains("--demo cannot"), "{args:?}");
        }
    }

    #[test]
    fn help_and_version_win() {
        assert_eq!(run(&["--opaque", "--help"]), Ok(Command::Help));
        assert_eq!(run(&["--version"]), Ok(Command::Version));
    }
}
