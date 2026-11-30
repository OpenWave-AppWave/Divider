//! Writes the benchmark workloads and `manifest.json` (contracts/workloads.md, cli.md).

use std::path::PathBuf;
use std::process::ExitCode;

use divider_desktop::workloads::{Manifest, SUITE, write_workload};

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (Some(dir), rest) = (args.next(), args.collect::<Vec<_>>()) else {
        eprintln!("usage: divider-workloads <out-dir> [--with-dump]");
        return ExitCode::from(2);
    };
    let with_dump = match rest.as_slice() {
        [] => false,
        [flag] if flag == "--with-dump" => true,
        _ => {
            eprintln!("usage: divider-workloads <out-dir> [--with-dump]");
            return ExitCode::from(2);
        }
    };
    let dir = PathBuf::from(dir);
    match run(&dir, with_dump) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("divider-workloads: {error}");
            ExitCode::from(2)
        }
    }
}

fn run(dir: &std::path::Path, with_dump: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut workloads = Vec::new();
    for spec in SUITE {
        let entry = if spec.shipped || with_dump {
            eprintln!("writing {}", spec.file);
            write_workload(dir, spec)?
        } else {
            // Not shipped: write it to a scratch file only to record its checksum and digest.
            eprintln!("measuring {} (not shipped)", spec.file);
            let entry = write_workload(dir, spec)?;
            std::fs::remove_file(dir.join(spec.file))?;
            entry
        };
        workloads.push(entry);
    }
    let manifest = Manifest {
        version: Manifest::VERSION,
        generator: format!("divider-workloads {}", env!("CARGO_PKG_VERSION")),
        workloads,
    };
    let json = serde_json::to_string_pretty(&manifest).map_err(std::io::Error::other)?;
    std::fs::write(dir.join("manifest.json"), json + "\n")?;
    eprintln!("wrote {}", dir.join("manifest.json").display());
    Ok(())
}
