//! The reverse query of `query/reverse.js` (`pelias/api`, MIT) on the `cell` field (D7): the Places in a
//! circle, sorted by distance.

use s2::cap::Cap;
use s2::cellid::CellID;
use s2::latlng::LatLng;
use s2::region::RegionCoverer;
use s2::s1::{Angle, Rad};
use tantivy::query::{BooleanQuery, EnableScoring, Occur, Query, TermQuery};
use tantivy::schema::{IndexRecordOption, Schema};
use tantivy::{DocAddress, Searcher, Term};

/// The S2 levels of the `cell` field: about 10 km, 2.5 km, 600 m and 150 m.
pub const LEVELS: [u64; 4] = [10, 12, 14, 16];

/// Lucene `EARTH_MEAN_RADIUS`, in meters.
const EARTH_MEAN_RADIUS: f64 = 6_371_008.771_4;

/// The `cell` terms of one point.
pub fn cells(lat: f64, lon: f64) -> [u64; 4] {
    let leaf = CellID::from(LatLng::from_degrees(lat, lon));
    LEVELS.map(|l| leaf.parent(l).0)
}

/// Lucene `GeoEncodingUtils`: Elasticsearch compares the doc values, which keep 32 bits per coordinate.
fn quantize(v: f64, range: f64) -> f64 {
    let step = range / (1u64 << 32) as f64;
    (v / step).floor() * step
}

/// Lucene `SloppyMath.haversinMeters`, as the `geo_distance` query uses it.
fn haversin(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let h =
        ((lat2 - lat1).to_radians() / 2.0).sin().powi(2) + lat1.to_radians().cos() * lat2.to_radians().cos() * ((lon2 - lon1).to_radians() / 2.0).sin().powi(2);
    2.0 * EARTH_MEAN_RADIUS * h.sqrt().asin()
}

/// Elasticsearch `GeoUtils.planeDistance`, as the `plane` distance sort uses it.
fn plane(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let x = (lon2 - lon1).to_radians() * ((lat2 + lat1) / 2.0).to_radians().cos();
    let y = (lat2 - lat1).to_radians();
    (x * x + y * y).sqrt() * EARTH_MEAN_RADIUS
}

/// `view/boundary_gid.js`: a Place with `id` in one of its `parent.*_id` fields.
pub fn parent_id(schema: &Schema, id: &str) -> Box<dyn Query> {
    any_parent(schema, crate::PLACETYPES.iter().copied(), id)
}

/// A Place with one of `ids` in its `parent.country_id` or `parent.dependency_id` field.
pub fn parent_country(schema: &Schema, ids: &[String]) -> Box<dyn Query> {
    let fields = ["parent_country_id", "parent_dependency_id"].map(|f| schema.get_field(f).expect("field of the schema"));
    Box::new(BooleanQuery::new(
        ids.iter()
            .flat_map(|id| {
                fields.map(|field| -> (Occur, Box<dyn Query>) {
                    (Occur::Should, Box::new(TermQuery::new(Term::from_field_text(field, id), IndexRecordOption::Basic)))
                })
            })
            .collect(),
    ))
}

fn any_parent<'a>(schema: &Schema, placetypes: impl Iterator<Item = &'a str>, id: &str) -> Box<dyn Query> {
    Box::new(BooleanQuery::new(
        placetypes
            .map(|pt| -> (Occur, Box<dyn Query>) {
                let field = schema.get_field(&format!("parent_{pt}_id")).expect("field of the schema");
                (Occur::Should, Box::new(TermQuery::new(Term::from_field_text(field, id), IndexRecordOption::Basic)))
            })
            .collect(),
    ))
}

/// One hit of `nearby`: the `plane` distance in meters, and the document.
pub type Hit = (f64, DocAddress);

/// The Places of one Partition at `radius_km` or less from the point, with one of `layers` and one of `sources`
/// (no filter when empty), and that match each query of `filters`, nearest first, at most `size`.
#[allow(clippy::too_many_arguments)]
pub fn nearby(
    searcher: &Searcher,
    schema: &Schema,
    lat: f64,
    lon: f64,
    radius_km: f64,
    layers: &[String],
    sources: &[String],
    filters: &[Box<dyn Query>],
    size: usize,
) -> tantivy::Result<Vec<Hit>> {
    // Each Place has a term for its cell of level 10. With the regions of the world, almost no Partition has one near the point.
    if radius_km <= 10.0 {
        let coverer = RegionCoverer { min_level: 10, max_level: 10, level_mod: 1, max_cells: 32 };
        let cell = schema.get_field("cell").expect("field of the schema");
        let mut found = false;
        for c in coverer.covering(&cap(lat, lon, radius_km)).0 {
            found |= searcher.doc_freq(&Term::from_field_u64(cell, c.0))? > 0;
        }
        if !found {
            return Ok(Vec::new());
        }
    }
    // A smaller circle first: when it holds `size` Places, they are the nearest ones, and a dense area reads fewer
    // documents.
    for r in [radius_km / 16.0, radius_km / 4.0] {
        let mut hits = within(searcher, schema, lat, lon, r, layers, sources, filters)?;
        // The filter uses `haversin` and the sort uses `plane`: keep a margin of 0.1 % for the difference.
        if hits.iter().filter(|h| h.0 <= r * 1000.0 * 0.999).count() >= size {
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));
            hits.truncate(size);
            return Ok(hits);
        }
    }
    let mut hits = within(searcher, schema, lat, lon, radius_km, layers, sources, filters)?;
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    hits.truncate(size);
    Ok(hits)
}

fn cap(lat: f64, lon: f64, radius_km: f64) -> Cap {
    Cap::from_center_angle(&LatLng::from_degrees(lat, lon).into(), &Angle::from(Rad(radius_km * 1000.0 / EARTH_MEAN_RADIUS)))
}

/// The Places of one cell. Not a `TermSetQuery`: it reads the dictionary of the cells one node after the other, up to 15 MB.
fn of_cell(term: Term) -> Box<dyn Query> {
    Box::new(TermQuery::new(term, IndexRecordOption::Basic))
}

/// The largest circle that `in_cells` takes: about 100 cells of level 10.
const CELLS_KM: f64 = 50.0;

/// The Places in the cells that touch this circle, for a query that then measures the distance. `None`: the circle is too
/// large. `Some(None)`: this Partition has no Place there.
pub(crate) fn in_cells(searcher: &Searcher, circle: Option<(f64, f64, f64)>) -> tantivy::Result<Option<Option<Box<dyn Query>>>> {
    let Some((lat, lon, km)) = circle.filter(|c| c.2 <= CELLS_KM) else { return Ok(None) };
    let Ok(cell) = searcher.schema().get_field("cell") else { return Ok(None) };
    let coverer = RegionCoverer { min_level: 10, max_level: 10, level_mod: 1, max_cells: 32 };
    let mut terms = Vec::new();
    // A margin: the distance of the query uses another formula.
    for c in coverer.covering(&cap(lat, lon, km * 1.01)).0 {
        let term = Term::from_field_u64(cell, c.0);
        if searcher.doc_freq(&term)? > 0 {
            terms.push(term);
        }
    }
    Ok(Some(crate::search::any_at(terms.into_iter().map(of_cell).collect())))
}

/// All the Places of one Partition in the circle, in no order.
#[allow(clippy::too_many_arguments)]
fn within(
    searcher: &Searcher,
    schema: &Schema,
    lat: f64,
    lon: f64,
    radius_km: f64,
    layers: &[String],
    sources: &[String],
    filters: &[Box<dyn Query>],
) -> tantivy::Result<Vec<Hit>> {
    let coverer = RegionCoverer { min_level: 10, max_level: 16, level_mod: 2, max_cells: 32 };
    // The covering cells are at the levels of `LEVELS`: a term query finds the Places in them.
    let cells: Vec<u64> = coverer.covering(&cap(lat, lon, radius_km)).0.into_iter().map(|c| c.0).collect();
    let mut hits = Vec::new();
    for ([plat, plon], address) in of_cells(searcher, schema, &cells, layers, sources, filters)? {
        if haversin(lat, lon, plat, plon) <= radius_km * 1000.0 {
            hits.push((plane(lat, lon, plat, plon), address));
        }
    }
    Ok(hits)
}

/// The cells of level 10 that touch the circle around each point: for `along`.
pub fn cells_near(points: impl Iterator<Item = [f64; 2]>, radius_km: f64) -> Vec<u64> {
    let coverer = RegionCoverer { min_level: 10, max_level: 10, level_mod: 1, max_cells: 32 };
    let cells: std::collections::BTreeSet<u64> = points.flat_map(|[lat, lon]| coverer.covering(&cap(lat, lon, radius_km)).0).map(|c| c.0).collect();
    cells.into_iter().collect()
}

/// The Places of one Partition in `cells` (level 10), with their latitude and longitude.
pub fn along(
    searcher: &Searcher,
    schema: &Schema,
    cells: &[u64],
    layers: &[String],
    sources: &[String],
    filters: &[Box<dyn Query>],
) -> tantivy::Result<Vec<([f64; 2], DocAddress)>> {
    let field = schema.get_field("cell").expect("field of the schema");
    let mut known = Vec::new();
    for c in cells {
        if searcher.doc_freq(&Term::from_field_u64(field, *c))? > 0 {
            known.push(*c);
        }
    }
    of_cells(searcher, schema, &known, layers, sources, filters)
}

fn of_cells(
    searcher: &Searcher,
    schema: &Schema,
    cells: &[u64],
    layers: &[String],
    sources: &[String],
    filters: &[Box<dyn Query>],
) -> tantivy::Result<Vec<([f64; 2], DocAddress)>> {
    let field = |n: &str| schema.get_field(n).expect("field of the schema");
    let terms = cells.iter().map(|c| of_cell(Term::from_field_u64(field("cell"), *c)));
    let Some(cells) = crate::search::any(terms.collect()) else { return Ok(Vec::new()) };
    let mut must: Vec<(Occur, Box<dyn Query>)> = vec![(Occur::Must, cells)];
    for (name, values) in [("layer", layers), ("source", sources)] {
        if !values.is_empty() {
            let any = values
                .iter()
                .map(|v| -> (Occur, Box<dyn Query>) {
                    (Occur::Should, Box::new(TermQuery::new(Term::from_field_text(field(name), v), IndexRecordOption::Basic)))
                })
                .collect();
            must.push((Occur::Must, Box::new(BooleanQuery::new(any))));
        }
    }
    must.extend(filters.iter().map(|f| (Occur::Must, f.box_clone())));
    let weight = BooleanQuery::new(must).weight(EnableScoring::disabled_from_searcher(searcher))?;
    let mut hits = Vec::new();
    for (segment, reader) in searcher.segment_readers().iter().enumerate() {
        let fast = reader.fast_fields();
        let (lats, lons) = (fast.f64("lat")?, fast.f64("lon")?);
        let mut ids = Vec::new();
        weight.for_each_no_score(reader, &mut |some| ids.extend_from_slice(some))?;
        // One position after the other, a new city waited for 40 reads of the Object store.
        if touch::is_enabled() && ids.len() > 1 {
            crate::search::ahead(&ids.chunks(ids.len().div_ceil(16)).collect::<Vec<_>>(), |ids| {
                ids.iter().for_each(|id| _ = (lats.first(*id), lons.first(*id)))
            });
        }
        for id in ids {
            let (Some(plat), Some(plon)) = (lats.first(id), lons.first(id)) else { continue };
            hits.push(([quantize(plat, 180.0), quantize(plon, 360.0)], DocAddress::new(segment as u32, id)));
        }
    }
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_nest_and_distances() {
        let c = cells(50.8466, 4.3528);
        assert!(c.windows(2).all(|w| CellID(w[1]).parent(CellID(w[0]).level()).0 == w[0]));
        // Two points in Brussels, about 270 m apart.
        let (h, p) = (haversin(50.8466, 4.3528, 50.8450, 4.3500), plane(50.8466, 4.3528, 50.8450, 4.3500));
        assert!((h - 268.0).abs() < 5.0 && (h - p).abs() < 0.01, "{h} {p}");
    }
}
