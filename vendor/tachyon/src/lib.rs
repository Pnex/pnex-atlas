//! Tachyon: a geocoder for the whole world that runs on a small server.
//!
//! The crate is the engine behind the `tachyon` command: [`build`] turns sources into shards, [`format`] reads
//! them in place, [`search`] answers one query in one shard and [`world`] routes a query to the shards it
//! concerns and merges their answers.
pub mod batch;
pub mod build;
pub mod category;
pub mod dump;
#[cfg(feature = "ffi")]
pub mod ffi;
pub mod format;
pub mod load;
pub mod memo;
pub mod osm;
pub mod register;
pub mod register_at;
pub mod scan;
pub mod search;
pub mod serve;
pub mod stage;
pub mod text;
pub mod txt;
pub mod world;
