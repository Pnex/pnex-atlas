//! The command of pnex-atlas: `geo ingest` and `geo index` for the Build, `geo run` for the Run
//! (`docs/architecture/overview.md` §3.1).

mod build;
mod publish;

use std::path::PathBuf;
use std::time::Duration;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

const USAGE: &str = "usage:
  geo ingest --week <2026-W51> --region <be>   Sources -> Places table
  geo index  --week <2026-W51> --region <be>   Places table -> Index, Artifact
  geo publish --week <2026-W51> --region <be>  Artifact, torrent and Places table -> PNEX_ATLAS_BUCKET
  geo run                                         serve the Artifact at PNEX_ATLAS_ARTIFACT";

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match command(&args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("geo: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn command(args: &[String]) -> Result<(), Error> {
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["run"] => run(),
        [name @ ("ingest" | "index" | "publish"), "--week", week, "--region", region] | [name @ ("ingest" | "index" | "publish"), "--region", region, "--week", week] => {
            let build = build::Build::new(week, region)?;
            match name {
                "ingest" => build.ingest(),
                "index" => build.index(),
                _ => build.publish(),
            }
        }
        _ => Err(USAGE.into()),
    }
}

/// `PNEX_ATLAS_ARTIFACT` is the URL of an Artifact or of a Channel (`docs/architecture/storage.md` §6.1).
fn run() -> Result<(), Error> {
    let url = std::env::var("PNEX_ATLAS_ARTIFACT").map_err(|_| "PNEX_ATLAS_ARTIFACT is not set: the URL of an Artifact or of a Channel (s3://… or file:///…)")?;
    let cache = PathBuf::from(std::env::var_os("PNEX_ATLAS_CACHE_DIR").unwrap_or("/var/cache/geo".into()));
    let poll = std::env::var("PNEX_ATLAS_ARTIFACT_POLL").map_or(Ok(300), |s| s.parse()).map_err(|_| "PNEX_ATLAS_ARTIFACT_POLL is not a number of seconds")?;
    let runtime = tokio::runtime::Runtime::new()?;
    // In a container, the process has the id 1: without a handler, it ignores SIGTERM during the load.
    let loading = runtime.spawn(async {
        if let Ok(mut stop) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            stop.recv().await;
            std::process::exit(0);
        }
    });
    let live = server::follow(&url, &cache, Duration::from_secs(poll))?;
    loading.abort();
    Ok(runtime.block_on(server::serve(live))?)
}
