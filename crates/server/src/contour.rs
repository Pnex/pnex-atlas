//! The areas of a grid of numbers where the number is `limit` or less, as polygons of GeoJSON.

#[cfg(feature = "routing")]
use std::collections::BTreeMap;

#[cfg(feature = "routing")]
type Ring = Vec<[f64; 2]>;

/// The side of a cell: from the corner `(x, y)` to the right (`false`) or up (`true`).
#[cfg(feature = "routing")]
type Side = (usize, usize, bool);

/// `values` has `width` numbers for each row, from the south to the north. `place` gives the coordinates of a position of the
/// grid. The numbers on the edge of the grid must be more than `limit`: each ring is then complete.
#[cfg(feature = "routing")]
pub(crate) fn polygons(values: &[f64], width: usize, limit: f64, place: impl Fn(f64, f64) -> [f64; 2]) -> Vec<Vec<Ring>> {
    let at = |x: usize, y: usize| values[y * width + x];
    let inside = |x: usize, y: usize| at(x, y) <= limit;
    // Each line of the contour goes from one side of a cell to another, with the area on its left.
    let mut next: BTreeMap<Side, Side> = BTreeMap::new();
    for y in 0..(values.len() / width).saturating_sub(1) {
        for x in 0..width - 1 {
            let (south, east, north, west) = ((x, y, false), (x + 1, y, true), (x, y + 1, false), (x, y, true));
            // In a counterclockwise turn, the area ends at a side (`out`) or starts again at it.
            let turn = [(inside(x, y), south), (inside(x + 1, y), east), (inside(x + 1, y + 1), north), (inside(x, y + 1), west)];
            let changes: Vec<(bool, Side)> = (0..4).filter(|&i| turn[i].0 != turn[(i + 1) % 4].0).map(|i| turn[i]).collect();
            for (i, (area, side)) in changes.iter().enumerate() {
                // With two corners of the area on a diagonal, each corner has its line.
                if *area {
                    next.insert(*side, changes[(i + changes.len() - 1) % changes.len()].1);
                }
            }
        }
    }
    let point = |(x, y, up): Side| {
        let (a, b) = (at(x, y), if up { at(x, y + 1) } else { at(x + 1, y) });
        let t = ((limit - a) / (b - a)).clamp(0.0, 1.0);
        if up { place(x as f64, y as f64 + t) } else { place(x as f64 + t, y as f64) }
    };
    let (mut outer, mut holes): (Vec<(f64, Vec<Ring>)>, Vec<Ring>) = (Vec::new(), Vec::new());
    while let Some((start, mut side)) = next.pop_first() {
        let mut ring = vec![point(start)];
        while side != start {
            ring.push(point(side));
            let Some(after) = next.remove(&side) else { break };
            side = after;
        }
        ring.push(ring[0]);
        let area = shoelace(&ring);
        if area > 0.0 { outer.push((area, vec![ring])) } else { holes.push(ring) }
    }
    outer.sort_by(|a, b| a.0.total_cmp(&b.0));
    for hole in holes {
        // The smallest polygon around it: an island can be in a hole.
        if let Some((_, polygon)) = outer.iter_mut().find(|(_, p)| contains(&p[0], hole[0])) {
            polygon.push(hole);
        }
    }
    // The largest one first.
    outer.into_iter().rev().map(|(_, polygon)| polygon).collect()
}

/// Positive for a ring that turns counterclockwise.
pub(crate) fn shoelace(ring: &[[f64; 2]]) -> f64 {
    let o = ring[0];
    ring.windows(2).map(|w| (w[0][0] - o[0]) * (w[1][1] - o[1]) - (w[1][0] - o[0]) * (w[0][1] - o[1])).sum()
}

pub(crate) fn contains(ring: &[[f64; 2]], p: [f64; 2]) -> bool {
    let crosses = |w: &&[[f64; 2]]| (w[0][1] > p[1]) != (w[1][1] > p[1]) && p[0] < (w[1][0] - w[0][0]) * (p[1] - w[0][1]) / (w[1][1] - w[0][1]) + w[0][0];
    ring.windows(2).filter(crosses).count() % 2 == 1
}

#[cfg(all(test, feature = "routing"))]
mod tests {
    use super::*;

    #[test]
    fn rings_holes_and_diagonals() {
        // A circle with a hole, and an island in the hole.
        let n = 41;
        let far = |i: usize| ((i % n) as f64 - 20.0).hypot((i / n) as f64 - 20.0);
        let grid: Vec<f64> = (0..n * n).map(|i| if far(i) < 5.0 { far(i) / 5.0 * 2.0 } else { (far(i) - 12.0).abs() / 4.0 }).collect();
        let found = polygons(&grid, n, 1.0, |x, y| [x, y]);
        assert_eq!(found.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1]);
        let area = |r: &Ring| shoelace(r) / 2.0;
        for (ring, radius, sign) in [(&found[0][0], 16.0f64, 1.0), (&found[0][1], 8.0, -1.0), (&found[1][0], 2.5, 1.0)] {
            let wanted = sign * std::f64::consts::PI * radius * radius;
            assert!((area(ring) / wanted - 1.0).abs() < 0.05, "{} {wanted}", area(ring));
            assert_eq!(ring.first(), ring.last());
        }
        // Two cells that touch at a corner.
        let grid = [9.0, 9.0, 9.0, 9.0, 9.0, 0.0, 9.0, 9.0, 9.0, 9.0, 0.0, 9.0, 9.0, 9.0, 9.0, 9.0];
        let found = polygons(&grid, 4, 1.0, |x, y| [x, y]);
        assert!(found.len() == 2 && found.iter().all(|p| p.len() == 1 && p[0].len() == 5), "{found:?}");
        assert!(polygons(&[9.0; 16], 4, 1.0, |x, y| [x, y]).is_empty());
    }
}
