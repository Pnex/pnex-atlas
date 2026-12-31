//! The ingest Stages: one module per Source (`docs/architecture/ingestion.md`).

pub mod csv;
pub mod license;
pub mod oa;
pub mod osm;
mod par;
pub mod polylines;
pub mod postal_cities;
pub mod wof;
