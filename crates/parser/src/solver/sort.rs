//! Port of the `Array.prototype.sort` of V8 (`third_party/v8/builtins/array-sort.tq`, a TimSort).
//!
//! The comparator of `Parser.scoreAndSort` is not a total order (two solutions with the same
//! score and a locality both come first), so the result depends on the sort algorithm.
//! To give the same order as Node, this is the same algorithm, step by step.

const MIN_GALLOP: usize = 7;

/// Sort `v` as `v.sort(cmp)` in V8. `cmp(a, b) < 0` puts `a` before `b`. NaN counts as 0.
pub fn sort_by<T>(v: &mut Vec<T>, mut cmp: impl FnMut(&T, &T) -> f64) {
    if v.len() < 2 {
        return;
    }
    let mut idx: Vec<u32> = (0..v.len() as u32).collect();
    {
        let mut c = |x: u32, y: u32| {
            let r = cmp(&v[x as usize], &v[y as usize]);
            if r.is_nan() { 0.0 } else { r }
        };
        TimSort { cmp: &mut c, min_gallop: MIN_GALLOP, runs: vec![] }.sort(&mut idx);
    }
    let mut old: Vec<Option<T>> = v.drain(..).map(Some).collect();
    v.extend(idx.iter().map(|&i| old[i as usize].take().unwrap()));
}

struct TimSort<'a> {
    cmp: &'a mut dyn FnMut(u32, u32) -> f64,
    min_gallop: usize,
    /// (base, length) of the pending runs
    runs: Vec<(usize, usize)>,
}

fn min_run_length(mut n: usize) -> usize {
    let mut r = 0;
    while n >= 64 {
        r |= n & 1;
        n >>= 1;
    }
    n + r
}

impl TimSort<'_> {
    fn lt(&mut self, x: u32, y: u32) -> bool {
        (self.cmp)(x, y) < 0.0
    }

    fn sort(&mut self, a: &mut [u32]) {
        let mut low = 0;
        let mut remaining = a.len();
        let min_run = min_run_length(remaining);
        while remaining != 0 {
            let mut run = self.count_and_make_run(a, low, low + remaining);
            if run < min_run {
                let forced = min_run.min(remaining);
                self.binary_insertion_sort(a, low, low + run, low + forced);
                run = forced;
            }
            self.runs.push((low, run));
            self.merge_collapse(a);
            low += run;
            remaining -= run;
        }
        while self.runs.len() > 1 {
            let mut n = self.runs.len() - 2;
            if n > 0 && self.runs[n - 1].1 < self.runs[n + 1].1 {
                n -= 1;
            }
            self.merge_at(a, n);
        }
    }

    fn count_and_make_run(&mut self, a: &mut [u32], low_arg: usize, high: usize) -> usize {
        let low = low_arg + 1;
        if low == high {
            return 1;
        }
        let mut run = 2;
        let descending = self.lt(a[low], a[low - 1]);
        let mut previous = a[low];
        for &current in &a[low + 1..high] {
            let order = (self.cmp)(current, previous);
            if descending && order >= 0.0 || !descending && order < 0.0 {
                break;
            }
            previous = current;
            run += 1;
        }
        if descending {
            a[low_arg..low_arg + run].reverse();
        }
        run
    }

    fn binary_insertion_sort(&mut self, a: &mut [u32], low: usize, start: usize, high: usize) {
        let start = if low == start { start + 1 } else { start };
        for start in start..high {
            let pivot = a[start];
            let (mut left, mut right) = (low, start);
            while left < right {
                let mid = left + ((right - left) >> 1);
                if self.lt(pivot, a[mid]) {
                    right = mid;
                } else {
                    left = mid + 1;
                }
            }
            a.copy_within(left..start, left + 1);
            a[left] = pivot;
        }
    }

    fn invariant(&self, n: usize) -> bool {
        n < 2 || self.runs[n - 2].1 > self.runs[n - 1].1 + self.runs[n].1
    }

    fn merge_collapse(&mut self, a: &mut [u32]) {
        while self.runs.len() > 1 {
            let mut n = self.runs.len() - 2;
            if !self.invariant(n + 1) || !self.invariant(n) {
                if self.runs[n - 1].1 < self.runs[n + 1].1 {
                    n -= 1;
                }
                self.merge_at(a, n);
            } else if self.runs[n].1 <= self.runs[n + 1].1 {
                self.merge_at(a, n);
            } else {
                break;
            }
        }
    }

    fn merge_at(&mut self, a: &mut [u32], i: usize) {
        let (base_a, len_a) = self.runs[i];
        let (base_b, len_b) = self.runs[i + 1];
        self.runs[i].1 = len_a + len_b;
        self.runs.remove(i + 1);

        let k = self.gallop_right(a, a[base_b], base_a, len_a, 0);
        let (base_a, len_a) = (base_a + k, len_a - k);
        if len_a == 0 {
            return;
        }
        let len_b = self.gallop_left(a, a[base_a + len_a - 1], base_b, len_b, len_b - 1);
        if len_b == 0 {
            return;
        }
        if len_a <= len_b {
            self.merge_low(a, base_a, len_a, base_b, len_b);
        } else {
            self.merge_high(a, base_a, len_a, base_b, len_b);
        }
    }

    /// The leftmost position in the sorted `arr[base..base+length]` where `key` goes.
    fn gallop_left(&mut self, arr: &[u32], key: u32, base: usize, length: usize, hint: usize) -> usize {
        let (base, length, hint) = (base as isize, length as isize, hint as isize);
        let at = |i: isize| arr[i as usize];
        let (mut last_ofs, mut offset) = (0isize, 1isize);
        if self.lt(at(base + hint), key) {
            let max_ofs = length - hint;
            while offset < max_ofs {
                if !self.lt(at(base + hint + offset), key) {
                    break;
                }
                last_ofs = offset;
                offset = (offset << 1) + 1;
            }
            offset = offset.min(max_ofs);
            last_ofs += hint;
            offset += hint;
        } else {
            let max_ofs = hint + 1;
            while offset < max_ofs {
                if self.lt(at(base + hint - offset), key) {
                    break;
                }
                last_ofs = offset;
                offset = (offset << 1) + 1;
            }
            offset = offset.min(max_ofs);
            (last_ofs, offset) = (hint - offset, hint - last_ofs);
        }
        last_ofs += 1;
        while last_ofs < offset {
            let m = last_ofs + ((offset - last_ofs) >> 1);
            if self.lt(at(base + m), key) {
                last_ofs = m + 1;
            } else {
                offset = m;
            }
        }
        offset as usize
    }

    /// The rightmost position in the sorted `arr[base..base+length]` where `key` goes.
    fn gallop_right(&mut self, arr: &[u32], key: u32, base: usize, length: usize, hint: usize) -> usize {
        let (base, length, hint) = (base as isize, length as isize, hint as isize);
        let at = |i: isize| arr[i as usize];
        let (mut last_ofs, mut offset) = (0isize, 1isize);
        if self.lt(key, at(base + hint)) {
            let max_ofs = hint + 1;
            while offset < max_ofs {
                if !self.lt(key, at(base + hint - offset)) {
                    break;
                }
                last_ofs = offset;
                offset = (offset << 1) + 1;
            }
            offset = offset.min(max_ofs);
            (last_ofs, offset) = (hint - offset, hint - last_ofs);
        } else {
            let max_ofs = length - hint;
            while offset < max_ofs {
                if self.lt(key, at(base + hint + offset)) {
                    break;
                }
                last_ofs = offset;
                offset = (offset << 1) + 1;
            }
            offset = offset.min(max_ofs);
            last_ofs += hint;
            offset += hint;
        }
        last_ofs += 1;
        while last_ofs < offset {
            let m = last_ofs + ((offset - last_ofs) >> 1);
            if self.lt(key, at(base + m)) {
                offset = m;
            } else {
                last_ofs = m + 1;
            }
        }
        offset as usize
    }

    fn merge_low(&mut self, a: &mut [u32], base_a: usize, mut len_a: usize, base_b: usize, mut len_b: usize) {
        let temp = a[base_a..base_a + len_a].to_vec();
        let (mut dest, mut ct, mut cb) = (base_a, 0, base_b);
        a[dest] = a[cb];
        dest += 1;
        cb += 1;
        // true: Succeed, false: CopyB
        let succeed = 'merge: {
            len_b -= 1;
            if len_b == 0 {
                break 'merge true;
            }
            if len_a == 1 {
                break 'merge false;
            }
            let mut min_gallop = self.min_gallop;
            loop {
                let (mut wins_a, mut wins_b) = (0, 0);
                loop {
                    if self.lt(a[cb], temp[ct]) {
                        a[dest] = a[cb];
                        (dest, cb, wins_b, wins_a) = (dest + 1, cb + 1, wins_b + 1, 0);
                        len_b -= 1;
                        if len_b == 0 {
                            break 'merge true;
                        }
                        if wins_b >= min_gallop {
                            break;
                        }
                    } else {
                        a[dest] = temp[ct];
                        (dest, ct, wins_a, wins_b) = (dest + 1, ct + 1, wins_a + 1, 0);
                        len_a -= 1;
                        if len_a == 1 {
                            break 'merge false;
                        }
                        if wins_a >= min_gallop {
                            break;
                        }
                    }
                }
                min_gallop += 1;
                let mut first = true;
                while wins_a >= MIN_GALLOP || wins_b >= MIN_GALLOP || first {
                    first = false;
                    min_gallop = (min_gallop - 1).max(1);
                    self.min_gallop = min_gallop;
                    wins_a = self.gallop_right(&temp, a[cb], ct, len_a, 0);
                    if wins_a > 0 {
                        a[dest..dest + wins_a].copy_from_slice(&temp[ct..ct + wins_a]);
                        dest += wins_a;
                        ct += wins_a;
                        len_a -= wins_a;
                        if len_a == 1 {
                            break 'merge false;
                        }
                        if len_a == 0 {
                            break 'merge true;
                        }
                    }
                    a[dest] = a[cb];
                    dest += 1;
                    cb += 1;
                    len_b -= 1;
                    if len_b == 0 {
                        break 'merge true;
                    }
                    wins_b = self.gallop_left(a, temp[ct], cb, len_b, 0);
                    if wins_b > 0 {
                        a.copy_within(cb..cb + wins_b, dest);
                        dest += wins_b;
                        cb += wins_b;
                        len_b -= wins_b;
                        if len_b == 0 {
                            break 'merge true;
                        }
                    }
                    a[dest] = temp[ct];
                    dest += 1;
                    ct += 1;
                    len_a -= 1;
                    if len_a == 1 {
                        break 'merge false;
                    }
                }
                min_gallop += 1;
                self.min_gallop = min_gallop;
            }
        };
        if succeed {
            a[dest..dest + len_a].copy_from_slice(&temp[ct..ct + len_a]);
        } else {
            // the last element of run A goes at the end of the merge
            a.copy_within(cb..cb + len_b, dest);
            a[dest + len_b] = temp[ct];
        }
    }

    fn merge_high(&mut self, a: &mut [u32], base_a: usize, mut len_a: usize, base_b: usize, mut len_b: usize) {
        let temp = a[base_b..base_b + len_b].to_vec();
        // signed: the cursors can go to base_a - 1 and -1
        let mut dest = (base_b + len_b - 1) as isize;
        let mut ct = len_b as isize - 1;
        let mut ca = (base_a + len_a - 1) as isize;
        let u = |i: isize| i as usize;
        a[u(dest)] = a[u(ca)];
        dest -= 1;
        ca -= 1;
        // true: Succeed, false: CopyA
        let succeed = 'merge: {
            len_a -= 1;
            if len_a == 0 {
                break 'merge true;
            }
            if len_b == 1 {
                break 'merge false;
            }
            let mut min_gallop = self.min_gallop;
            loop {
                let (mut wins_a, mut wins_b) = (0, 0);
                loop {
                    if self.lt(temp[u(ct)], a[u(ca)]) {
                        a[u(dest)] = a[u(ca)];
                        (dest, ca, wins_a, wins_b) = (dest - 1, ca - 1, wins_a + 1, 0);
                        len_a -= 1;
                        if len_a == 0 {
                            break 'merge true;
                        }
                        if wins_a >= min_gallop {
                            break;
                        }
                    } else {
                        a[u(dest)] = temp[u(ct)];
                        (dest, ct, wins_b, wins_a) = (dest - 1, ct - 1, wins_b + 1, 0);
                        len_b -= 1;
                        if len_b == 1 {
                            break 'merge false;
                        }
                        if wins_b >= min_gallop {
                            break;
                        }
                    }
                }
                min_gallop += 1;
                let mut first = true;
                while wins_a >= MIN_GALLOP || wins_b >= MIN_GALLOP || first {
                    first = false;
                    min_gallop = (min_gallop - 1).max(1);
                    self.min_gallop = min_gallop;
                    let k = self.gallop_right(a, temp[u(ct)], base_a, len_a, len_a - 1);
                    wins_a = len_a - k;
                    if wins_a > 0 {
                        dest -= wins_a as isize;
                        ca -= wins_a as isize;
                        a.copy_within(u(ca + 1)..u(ca + 1) + wins_a, u(dest + 1));
                        len_a -= wins_a;
                        if len_a == 0 {
                            break 'merge true;
                        }
                    }
                    a[u(dest)] = temp[u(ct)];
                    dest -= 1;
                    ct -= 1;
                    len_b -= 1;
                    if len_b == 1 {
                        break 'merge false;
                    }
                    let k = self.gallop_left(&temp, a[u(ca)], 0, len_b, len_b - 1);
                    wins_b = len_b - k;
                    if wins_b > 0 {
                        dest -= wins_b as isize;
                        ct -= wins_b as isize;
                        a[u(dest + 1)..u(dest + 1) + wins_b].copy_from_slice(&temp[u(ct + 1)..u(ct + 1) + wins_b]);
                        len_b -= wins_b;
                        if len_b == 1 {
                            break 'merge false;
                        }
                        if len_b == 0 {
                            break 'merge true;
                        }
                    }
                    a[u(dest)] = a[u(ca)];
                    dest -= 1;
                    ca -= 1;
                    len_a -= 1;
                    if len_a == 0 {
                        break 'merge true;
                    }
                }
                min_gallop += 1;
                self.min_gallop = min_gallop;
            }
        };
        if succeed {
            if len_b > 0 {
                let d = u(dest - (len_b as isize - 1));
                a[d..d + len_b].copy_from_slice(&temp[..len_b]);
            }
        } else {
            // the first element of run B goes at the front of the merge
            dest -= len_a as isize;
            ca -= len_a as isize;
            a.copy_within(u(ca + 1)..u(ca + 1) + len_a, u(dest + 1));
            a[u(dest)] = temp[u(ct)];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With a total order, the result must be the stable sort of the std library.
    #[test]
    fn same_as_stable_sort() {
        let mut seed = 42u64;
        for n in [0, 1, 2, 5, 31, 64, 65, 200, 1000, 5000] {
            let mut v: Vec<(u32, u32)> = (0..n)
                .map(|i| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    ((seed >> 33) as u32 % 50, i)
                })
                .collect();
            // runs of sorted data make the galloping mode work
            if n > 100 {
                v[10..60].sort();
            }
            let mut expected = v.clone();
            expected.sort_by_key(|x| x.0);
            sort_by(&mut v, |a, b| a.0 as f64 - b.0 as f64);
            assert_eq!(v, expected, "n = {n}");
        }
    }
}
