//! The command of pnex-atlas: `geo ingest`, `geo index` and `geo route` for the Build, `geo run` for the Run
//! (`docs/architecture/overview.md` §3.1).

mod build;
mod publish;

use std::path::PathBuf;
use std::time::Duration;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

const USAGE: &str = "usage:
  geo ingest --week <2026-W51> --region <be>   Sources -> Places table
  geo index  --week <2026-W51> --region <be>   Places table -> Index, Artifact
  geo route  --week <2026-W51> --region <be>   OSM -> Artifact of the Router
  geo basemap --week <2026-W51> --region <be>  PMTiles, styles, fonts, icons -> Artifact of the Basemap
  geo publish --week <2026-W51> --region <be>  Artifact, torrent and Places table -> PNEX_ATLAS_BUCKET
  geo run                                         serve PNEX_ATLAS_ARTIFACT (Geocoder), PNEX_ATLAS_ROUTING_ARTIFACT (Router), PNEX_ATLAS_BASEMAP_ARTIFACT (Basemap)";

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
        [name @ ("ingest" | "index" | "route" | "basemap" | "publish"), "--week", week, "--region", region] | [name @ ("ingest" | "index" | "route" | "basemap" | "publish"), "--region", region, "--week", week] => {
            let build = build::Build::new(week, region)?;
            match name {
                "ingest" => build.ingest(),
                "index" => build.index(),
                "route" => build.route(),
                "basemap" => build.basemap(),
                _ => build.publish(),
            }
        }
        _ => Err(USAGE.into()),
    }
}

/// `PNEX_ATLAS_ARTIFACT` starts the Geocoder, `PNEX_ATLAS_ROUTING_ARTIFACT` the Router (D92), and `PNEX_ATLAS_BASEMAP_ARTIFACT`
/// the Basemap (D97). Each one is the URL of an Artifact or of a Channel, or the name of a region (D102). Several are possible (`docs/architecture/storage.md` §3.4).
fn run() -> Result<(), Error> {
    // Compose and Helm give an empty value for a Service that is off.
    let url = |service: &str, name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty()).map(|v| build::locations(service, &v)).transpose();
    let urls = server::Locations {
        geocoder: url("geo", "PNEX_ATLAS_ARTIFACT")?,
        router: url("valhalla", "PNEX_ATLAS_ROUTING_ARTIFACT")?,
        basemap: url("basemap", "PNEX_ATLAS_BASEMAP_ARTIFACT")?,
    };
    if urls.geocoder.is_none() && urls.router.is_none() && urls.basemap.is_none() {
        return Err("PNEX_ATLAS_ARTIFACT (Geocoder), PNEX_ATLAS_ROUTING_ARTIFACT (Router) and PNEX_ATLAS_BASEMAP_ARTIFACT (Basemap) are not set: give the URL of an Artifact or Channel to one of them or more (s3://…, https://… or file:///…), or the name of a region (fr)".into());
    }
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
    let app = server::open(&urls, &cache, Duration::from_secs(poll))?;
    loading.abort();
    Ok(runtime.block_on(server::serve(app))?)
}
