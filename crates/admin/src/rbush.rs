//! Port of `rbush` 2.0.2 `load` and `search` with `quickselect` 1.1.1 (both ISC, Vladimir Agafonkin).
//! `polygon-lookup` returns the first polygon in the order of `search`, so the order is part of the
//! Pelias result when two polygons of one layer contain the point.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BBox {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl BBox {
    const EMPTY: BBox = BBox { min_x: f64::INFINITY, min_y: f64::INFINITY, max_x: f64::NEG_INFINITY, max_y: f64::NEG_INFINITY };

    fn extend(&mut self, b: &BBox) {
        self.min_x = self.min_x.min(b.min_x);
        self.min_y = self.min_y.min(b.min_y);
        self.max_x = self.max_x.max(b.max_x);
        self.max_y = self.max_y.max(b.max_y);
    }
    fn intersects(&self, b: &BBox) -> bool {
        b.min_x <= self.max_x && b.min_y <= self.max_y && b.max_x >= self.min_x && b.max_y >= self.min_y
    }
    fn contains(&self, b: &BBox) -> bool {
        self.min_x <= b.min_x && self.min_y <= b.min_y && b.max_x <= self.max_x && b.max_y <= self.max_y
    }
}

enum Children<T> {
    Leaf(Vec<(BBox, T)>),
    Inner(Vec<Node<T>>),
}

struct Node<T> {
    bbox: BBox,
    children: Children<T>,
}

pub struct RBush<T> {
    root: Node<T>,
}

const MAX_ENTRIES: usize = 9;
const MIN_ENTRIES: usize = 4; // max(2, ceil(9 × 0.4))

impl<T: Clone> RBush<T> {
    /// `rbush().load(items)` on an empty tree.
    pub fn load(items: Vec<(BBox, T)>) -> RBush<T> {
        if items.len() < MIN_ENTRIES {
            // `insert` one by one into the empty root leaf: no split below 10 items.
            let mut bbox = BBox::EMPTY;
            items.iter().for_each(|(b, _)| bbox.extend(b));
            return RBush { root: Node { bbox, children: Children::Leaf(items) } };
        }
        let n = items.len();
        let mut items = items;
        RBush { root: build(&mut items, 0, n - 1, 0) }
    }

    /// All the items, in the order of `search`.
    pub fn order(&self) -> Vec<T> {
        let mut result = Vec::new();
        all(&self.root, &mut result);
        result.into_iter().cloned().collect()
    }

    /// `search(bbox)`: the items whose bbox intersects `bbox`, in the `rbush` order.
    pub fn search(&self, bbox: &BBox) -> Vec<&T> {
        let mut result = Vec::new();
        if !bbox.intersects(&self.root.bbox) {
            return result;
        }
        let mut stack: Vec<&Node<T>> = Vec::new();
        let mut node = Some(&self.root);
        while let Some(n) = node {
            match &n.children {
                Children::Leaf(items) => result.extend(items.iter().filter(|(b, _)| bbox.intersects(b)).map(|(_, t)| t)),
                Children::Inner(nodes) => {
                    for c in nodes.iter().filter(|c| bbox.intersects(&c.bbox)) {
                        if bbox.contains(&c.bbox) {
                            all(c, &mut result);
                        } else {
                            stack.push(c);
                        }
                    }
                }
            }
            node = stack.pop();
        }
        result
    }
}

/// `_all`: every item under `node`, in the `rbush` order.
fn all<'a, T>(node: &'a Node<T>, result: &mut Vec<&'a T>) {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        match &n.children {
            Children::Leaf(items) => result.extend(items.iter().map(|(_, t)| t)),
            Children::Inner(nodes) => stack.extend(nodes.iter()),
        }
    }
}

fn build<T: Clone>(items: &mut [(BBox, T)], left: usize, right: usize, height: u32) -> Node<T> {
    let n = right - left + 1;
    let mut m = MAX_ENTRIES;
    if n <= m {
        let leaf = items[left..=right].to_vec();
        let mut bbox = BBox::EMPTY;
        leaf.iter().for_each(|(b, _)| bbox.extend(b));
        return Node { bbox, children: Children::Leaf(leaf) };
    }
    let mut height = height;
    if height == 0 {
        height = ((n as f64).ln() / (m as f64).ln()).ceil() as u32;
        m = (n as f64 / (m as f64).powi(height as i32 - 1)).ceil() as usize;
    }
    let n2 = (n as f64 / m as f64).ceil() as usize;
    let n1 = n2 * (m as f64).sqrt().ceil() as usize;
    let by_x = |a: &(BBox, T), b: &(BBox, T)| a.0.min_x - b.0.min_x;
    let by_y = |a: &(BBox, T), b: &(BBox, T)| a.0.min_y - b.0.min_y;
    multi_select(items, left, right, n1, &by_x);
    let mut children = Vec::new();
    let mut i = left;
    while i <= right {
        let right2 = (i + n1 - 1).min(right);
        multi_select(items, i, right2, n2, &by_y);
        let mut j = i;
        while j <= right2 {
            let right3 = (j + n2 - 1).min(right2);
            children.push(build(items, j, right3, height - 1));
            j += n2;
        }
        i += n1;
    }
    let mut bbox = BBox::EMPTY;
    children.iter().for_each(|c| bbox.extend(&c.bbox));
    Node { bbox, children: Children::Inner(children) }
}

fn multi_select<T: Clone>(arr: &mut [T], left: usize, right: usize, n: usize, cmp: &impl Fn(&T, &T) -> f64) {
    let mut stack = vec![left, right];
    while let (Some(right), Some(left)) = (stack.pop(), stack.pop()) {
        if right - left <= n {
            continue;
        }
        let mid = left + ((right - left) as f64 / n as f64 / 2.0).ceil() as usize * n;
        quickselect(arr, mid, left as i64, right as i64, cmp);
        stack.extend([left, mid, mid, right]);
    }
}

/// `quickselect` 1.1.1 (Floyd-Rivest).
fn quickselect<T: Clone>(arr: &mut [T], k: usize, mut left: i64, mut right: i64, cmp: &impl Fn(&T, &T) -> f64) {
    let k = k as i64;
    while right > left {
        if right - left > 600 {
            let n = (right - left + 1) as f64;
            let m = (k - left + 1) as f64;
            let z = n.ln();
            let s = 0.5 * (2.0 * z / 3.0).exp();
            let sd = 0.5 * (z * s * (n - s) / n).sqrt() * if m - n / 2.0 < 0.0 { -1.0 } else { 1.0 };
            let new_left = left.max((k as f64 - m * s / n + sd).floor() as i64);
            let new_right = right.min((k as f64 + (n - m) * s / n + sd).floor() as i64);
            quickselect(arr, k as usize, new_left, new_right, cmp);
        }
        let t = arr[k as usize].clone();
        let (mut i, mut j) = (left, right);
        arr.swap(left as usize, k as usize);
        if cmp(&arr[right as usize], &t) > 0.0 {
            arr.swap(left as usize, right as usize);
        }
        while i < j {
            arr.swap(i as usize, j as usize);
            i += 1;
            j -= 1;
            while cmp(&arr[i as usize], &t) < 0.0 {
                i += 1;
            }
            while cmp(&arr[j as usize], &t) > 0.0 {
                j -= 1;
            }
        }
        if cmp(&arr[left as usize], &t) == 0.0 {
            arr.swap(left as usize, j as usize);
        } else {
            j += 1;
            arr.swap(j as usize, right as usize);
        }
        if j <= k {
            left = j + 1;
        }
        if k <= j {
            right = j - 1;
        }
    }
}
