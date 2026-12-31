//! The command of pnex-atlas: `geo ingest`, `geo index` and `geo route` for the Build, `geo run` for the Run
//! (`docs/architecture/overview.md` §3.1).

mod build;
mod csv;
mod group;
mod publish;

use std::path::PathBuf;
use std::time::Duration;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

const USAGE: &str = "usage:
  geo ingest --week <2026-W51> --region <be>   Sources -> Places table
  geo index  --week <2026-W51> --region <be>   Places table -> Index, Artifact
  geo route  --week <2026-W51> --region <be>   OSM -> Artifact of the Router
  geo basemap --week <2026-W51> --region <be>  PMTiles, styles, fonts, icons -> Artifact of the Basemap
  geo transit --week <2026-W51> --region <be>  GTFS files -> Artifact of the Transit Service
  geo group  --week <2026-W51> --region <europe-west>  Artifacts of the regions -> Artifact of the Group (groups.json)
  geo group  --week <2026-W51> --region areas-world    Artifacts of the Groups -> the areas of the world in one file
  geo csv --from <folder> --to <own.tar>       CSV files of the operator -> small Artifact, with the Admin areas of PNEX_ATLAS_ARTIFACT
  geo publish --week <2026-W51> --region <be>  Artifact, torrent and Places table -> PNEX_ATLAS_BUCKET
  geo run                                         serve PNEX_ATLAS_ARTIFACT (Geocoder), PNEX_ATLAS_ROUTING_ARTIFACT (Router), PNEX_ATLAS_BASEMAP_ARTIFACT (Basemap),
                                                  PNEX_ATLAS_TRANSIT_ARTIFACT (Transit)";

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
        ["csv", "--from", folder, "--to", out] => csv::build(folder.as_ref(), out.as_ref()),
        ["group", "--week", week, "--region", name] => group::build(week, name),
        [name @ ("ingest" | "index" | "route" | "basemap" | "transit" | "publish"), "--week", week, "--region", region]
        | [name @ ("ingest" | "index" | "route" | "basemap" | "transit" | "publish"), "--region", region, "--week", week] => {
            let build = build::Build::new(week, region)?;
            match name {
                "ingest" => build.ingest(),
                "index" => build.index(),
                "route" => build.route(),
                "basemap" => build.basemap(),
                "transit" => build.transit(),
                _ => build.publish(),
            }
        }
        _ => Err(USAGE.into()),
    }
}

/// `PNEX_ATLAS_ARTIFACT` starts the Geocoder, `PNEX_ATLAS_ROUTING_ARTIFACT` the Router (D92), `PNEX_ATLAS_BASEMAP_ARTIFACT`
/// the Basemap (D97), and `PNEX_ATLAS_TRANSIT_ARTIFACT` the Transit Service (D164). Each one is the URL of an Artifact or of a Channel, or the name of a region (D102). Several are possible (`docs/architecture/storage.md` §3.4).
fn run() -> Result<(), Error> {
    // Compose and Helm give an empty value for a Service that is off.
    let url = |service: &str, name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty()).map(|v| build::locations(service, &v)).transpose();
    let urls = server::Locations {
        geocoder: url("geo", "PNEX_ATLAS_ARTIFACT")?,
        router: url("valhalla", "PNEX_ATLAS_ROUTING_ARTIFACT")?,
        basemap: url("basemap", "PNEX_ATLAS_BASEMAP_ARTIFACT")?,
        transit: url("transit", "PNEX_ATLAS_TRANSIT_ARTIFACT")?,
    };
    if [&urls.geocoder, &urls.router, &urls.basemap, &urls.transit].iter().all(|u| u.is_none()) {
        return Err("PNEX_ATLAS_ARTIFACT (Geocoder), PNEX_ATLAS_ROUTING_ARTIFACT (Router), PNEX_ATLAS_BASEMAP_ARTIFACT (Basemap) and PNEX_ATLAS_TRANSIT_ARTIFACT (Transit) are not set: give the URL of an Artifact or Channel to one of them or more (s3://…, https://… or file:///…), or the name of a region (fr)".into());
    }
    open_files();
    let cache = PathBuf::from(std::env::var_os("PNEX_ATLAS_CACHE_DIR").unwrap_or("/var/cache/geo".into()));
    let poll = std::env::var("PNEX_ATLAS_ARTIFACT_POLL").map_or(Ok(300), |s| s.parse()).map_err(|_| "PNEX_ATLAS_ARTIFACT_POLL is not a number of seconds")?;
    let runtime = tokio::runtime::Runtime::new()?;
    let app = server::open(&urls, &cache, Duration::from_secs(poll))?;
    let end = runtime.block_on(server::serve(app));
    storage::save();
    Ok(end?)
}

/// Asks for the largest number of open files: the world needs many thousands, and Docker starts a process with 1024.
fn open_files() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let limit = getrlimit(Resource::Nofile);
    if let Err(e) = setrlimit(Resource::Nofile, Rlimit { current: limit.maximum, ..limit }) {
        eprintln!("the limit of open files stays at {:?}: {e}", limit.current);
    }
}
