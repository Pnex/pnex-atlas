//! The typo scans' first tests, over a range of the dictionary (P3 of the plan).
//!
//! A typo scan looks at every word with the same first letter: its length first (a byte a word), then its letter
//! mask and its letter pairs (8 bytes each), and only the few that pass get an edit distance. These tests are
//! written so the compiler can do 32 lengths at once: the lengths of a block of 32 words become one bit mask, and
//! the masks of the words that pass are tested with plain bit arithmetic. The same code is compiled twice, for
//! every x86-64 and for one with AVX2 and POPCNT, and the second is chosen at run time when the processor has
//! them. `scalar_*` are the loops this replaced, kept as the tests' reference.

/// A word's letter mask as stored: 64 bits, or folded onto 32 (`text::fold_mask`, with the query's mask folded
/// the same way). Widened, a folded mask is tested with the same arithmetic.
pub trait Mask: Copy {
    fn wide(self) -> u64;
}
impl Mask for u64 {
    #[inline(always)]
    fn wide(self) -> u64 {
        self
    }
}
impl Mask for u32 {
    #[inline(always)]
    fn wide(self) -> u64 {
        self as u64
    }
}

/// More than `n` bits set, without counting them.
#[inline(always)]
fn more_than(mut x: u64, n: usize) -> bool {
    for _ in 0..n {
        x &= x.wrapping_sub(1);
    }
    x != 0
}

/// Lengths in a block of 32: bit j set when `lens[j]` is in [a, a + span].
#[inline(always)]
fn block_bits(lens: &[u8], a: u8, span: u8) -> u32 {
    let mut bits = 0u32;
    for (j, &l) in lens.iter().enumerate() {
        bits |= ((l.wrapping_sub(a) <= span) as u32) << j;
    }
    bits
}

/// Hardware POPCNT variant of `typo_body` (used when `popcnt` or ARM64 `cnt` is available).
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn typo_body_popcnt<M: Mask>(lens: &[u8], masks: &[M], pairs: &[u64], lo: usize, hi: usize, a: u8, b: u8, qm: u64, qp: u64, maxd: usize, out: &mut Vec<u32>) {
    if b < a || lo >= hi {
        return;
    }
    let span = b - a;
    let maxd32 = maxd as u32;
    let maxp32 = (3 * maxd) as u32;
    let has_pairs = !pairs.is_empty();
    let mut base = lo;
    while base < hi {
        let end = (base + 32).min(hi);
        let mut bits = block_bits(&lens[base..end], a, span);
        while bits != 0 {
            let i = base + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let m = masks[i].wide();
            if (qm & !m).count_ones() > maxd32 || (m & !qm).count_ones() > maxd32 || (has_pairs && (qp & !pairs[i]).count_ones() > maxp32) {
                continue;
            }
            out.push(i as u32);
        }
        base = end;
    }
}

/// Hardware POPCNT variant of `prefix_body`.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn prefix_body_popcnt<M: Mask>(lens: &[u8], masks: &[M], pairs: &[u64], lo: usize, hi: usize, longer: u8, qm: u64, qp: u64, out: &mut Vec<u32>) {
    if longer == u8::MAX || lo >= hi {
        return;
    }
    let a = longer + 1;
    let span = u8::MAX - a;
    let has_pairs = !pairs.is_empty();
    let mut base = lo;
    while base < hi {
        let end = (base + 32).min(hi);
        let mut bits = block_bits(&lens[base..end], a, span);
        while bits != 0 {
            let i = base + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if (qm & !masks[i].wide()).count_ones() > 1 || (has_pairs && (qp & !pairs[i]).count_ones() > 3) {
                continue;
            }
            out.push(i as u32);
        }
        base = end;
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn typo_body<M: Mask>(lens: &[u8], masks: &[M], pairs: &[u64], lo: usize, hi: usize, a: u8, b: u8, qm: u64, qp: u64, maxd: usize, out: &mut Vec<u32>) {
    if b < a || lo >= hi {
        return;
    }
    let span = b - a;
    let has_pairs = !pairs.is_empty();
    let mut base = lo;
    while base < hi {
        let end = (base + 32).min(hi);
        let mut bits = block_bits(&lens[base..end], a, span);
        while bits != 0 {
            let i = base + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let m = masks[i].wide();
            if more_than(qm & !m, maxd) || more_than(m & !qm, maxd) || (has_pairs && more_than(qp & !pairs[i], 3 * maxd)) {
                continue;
            }
            out.push(i as u32);
        }
        base = end;
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn prefix_body<M: Mask>(lens: &[u8], masks: &[M], pairs: &[u64], lo: usize, hi: usize, longer: u8, qm: u64, qp: u64, out: &mut Vec<u32>) {
    if longer == u8::MAX || lo >= hi {
        return;
    }
    let a = longer + 1;
    let span = u8::MAX - a;
    let has_pairs = !pairs.is_empty();
    let mut base = lo;
    while base < hi {
        let end = (base + 32).min(hi);
        let mut bits = block_bits(&lens[base..end], a, span);
        while bits != 0 {
            let i = base + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if more_than(qm & !masks[i].wide(), 1) || (has_pairs && more_than(qp & !pairs[i], 3)) {
                continue;
            }
            out.push(i as u32);
        }
        base = end;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn avx2_block_bits32(ptr: *const u8, va: std::arch::x86_64::__m256i, vspan: std::arch::x86_64::__m256i) -> u32 {
    use std::arch::x86_64::*;
    let v = _mm256_loadu_si256(ptr as *const __m256i);
    let diff = _mm256_sub_epi8(v, va);
    let clamped = _mm256_min_epu8(diff, vspan);
    let ok = _mm256_cmpeq_epi8(diff, clamped);
    _mm256_movemask_epi8(ok) as u32
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,popcnt,bmi1")]
#[allow(clippy::too_many_arguments)]
unsafe fn typo_avx2<M: Mask>(lens: &[u8], masks: &[M], pairs: &[u64], lo: usize, hi: usize, a: u8, b: u8, qm: u64, qp: u64, maxd: usize, out: &mut Vec<u32>) {
    use std::arch::x86_64::*;
    if b < a || lo >= hi {
        return;
    }
    let span = b - a;
    let maxd32 = maxd as u32;
    let maxp32 = (3 * maxd) as u32;
    let va = _mm256_set1_epi8(a as i8);
    let vspan = _mm256_set1_epi8(span as i8);
    let mut base = lo;
    if !pairs.is_empty() {
        while base + 32 <= hi {
            let mut bits = avx2_block_bits32(lens.as_ptr().add(base), va, vspan);
            while bits != 0 {
                let i = base + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let m = masks[i].wide();
                if (qm & !m).count_ones() > maxd32 || (m & !qm).count_ones() > maxd32 || (qp & !pairs[i]).count_ones() > maxp32 {
                    continue;
                }
                out.push(i as u32);
            }
            base += 32;
        }
    } else {
        while base + 32 <= hi {
            let mut bits = avx2_block_bits32(lens.as_ptr().add(base), va, vspan);
            while bits != 0 {
                let i = base + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let m = masks[i].wide();
                if (qm & !m).count_ones() > maxd32 || (m & !qm).count_ones() > maxd32 {
                    continue;
                }
                out.push(i as u32);
            }
            base += 32;
        }
    }
    if base < hi {
        typo_body_popcnt(lens, masks, pairs, base, hi, a, b, qm, qp, maxd, out);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,popcnt,bmi1")]
#[allow(clippy::too_many_arguments)]
unsafe fn prefix_avx2<M: Mask>(lens: &[u8], masks: &[M], pairs: &[u64], lo: usize, hi: usize, longer: u8, qm: u64, qp: u64, out: &mut Vec<u32>) {
    use std::arch::x86_64::*;
    if longer == u8::MAX || lo >= hi {
        return;
    }
    let a = longer + 1;
    let span = u8::MAX - a;
    let va = _mm256_set1_epi8(a as i8);
    let vspan = _mm256_set1_epi8(span as i8);
    let mut base = lo;
    if !pairs.is_empty() {
        while base + 32 <= hi {
            let mut bits = avx2_block_bits32(lens.as_ptr().add(base), va, vspan);
            while bits != 0 {
                let i = base + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if (qm & !masks[i].wide()).count_ones() > 1 || (qp & !pairs[i]).count_ones() > 3 {
                    continue;
                }
                out.push(i as u32);
            }
            base += 32;
        }
    } else {
        while base + 32 <= hi {
            let mut bits = avx2_block_bits32(lens.as_ptr().add(base), va, vspan);
            while bits != 0 {
                let i = base + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if (qm & !masks[i].wide()).count_ones() > 1 {
                    continue;
                }
                out.push(i as u32);
            }
            base += 32;
        }
    }
    if base < hi {
        prefix_body_popcnt(lens, masks, pairs, base, hi, longer, qm, qp, out);
    }
}

/// ARM64 NEON 16-lane length filter + hardware `cnt` popcount.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
unsafe fn neon_block_bits16(ptr: *const u8, va: std::arch::aarch64::uint8x16_t, vspan: std::arch::aarch64::uint8x16_t, vbit: std::arch::aarch64::uint8x16_t) -> u16 {
    use std::arch::aarch64::*;
    let v = vld1q_u8(ptr);
    let diff = vsubq_u8(v, va);
    let ok = vcleq_u8(diff, vspan);
    let masked = vandq_u8(ok, vbit);
    let lo = vaddv_u8(vget_low_u8(masked)) as u16;
    let hi = vaddv_u8(vget_high_u8(masked)) as u16;
    lo | (hi << 8)
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(clippy::too_many_arguments)]
unsafe fn typo_neon<M: Mask>(lens: &[u8], masks: &[M], pairs: &[u64], lo: usize, hi: usize, a: u8, b: u8, qm: u64, qp: u64, maxd: usize, out: &mut Vec<u32>) {
    use std::arch::aarch64::*;
    if b < a || lo >= hi {
        return;
    }
    let span = b - a;
    let maxd32 = maxd as u32;
    let maxp32 = (3 * maxd) as u32;
    let va = vdupq_n_u8(a);
    let vspan = vdupq_n_u8(span);
    let bit_arr: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
    let vbit = vld1q_u8(bit_arr.as_ptr());
    let has_pairs = !pairs.is_empty();
    let mut base = lo;
    while base + 16 <= hi {
        let mut bits = neon_block_bits16(lens.as_ptr().add(base), va, vspan, vbit) as u32;
        while bits != 0 {
            let i = base + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let m = masks[i].wide();
            if (qm & !m).count_ones() > maxd32 || (m & !qm).count_ones() > maxd32 || (has_pairs && (qp & !pairs[i]).count_ones() > maxp32) {
                continue;
            }
            out.push(i as u32);
        }
        base += 16;
    }
    if base < hi {
        typo_body_popcnt(lens, masks, pairs, base, hi, a, b, qm, qp, maxd, out);
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(clippy::too_many_arguments)]
unsafe fn prefix_neon<M: Mask>(lens: &[u8], masks: &[M], pairs: &[u64], lo: usize, hi: usize, longer: u8, qm: u64, qp: u64, out: &mut Vec<u32>) {
    use std::arch::aarch64::*;
    if longer == u8::MAX || lo >= hi {
        return;
    }
    let a = longer + 1;
    let span = u8::MAX - a;
    let va = vdupq_n_u8(a);
    let vspan = vdupq_n_u8(span);
    let bit_arr: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
    let vbit = vld1q_u8(bit_arr.as_ptr());
    let has_pairs = !pairs.is_empty();
    let mut base = lo;
    while base + 16 <= hi {
        let mut bits = neon_block_bits16(lens.as_ptr().add(base), va, vspan, vbit) as u32;
        while bits != 0 {
            let i = base + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if (qm & !masks[i].wide()).count_ones() > 1 || (has_pairs && (qp & !pairs[i]).count_ones() > 3) {
                continue;
            }
            out.push(i as u32);
        }
        base += 16;
    }
    if base < hi {
        prefix_body_popcnt(lens, masks, pairs, base, hi, longer, qm, qp, out);
    }
}

#[cfg(target_arch = "aarch64")]
fn fast_neon() -> bool {
    use std::sync::OnceLock;
    static FAST: OnceLock<bool> = OnceLock::new();
    *FAST.get_or_init(|| std::env::var_os("TACHYON_NO_SIMD").is_none() && std::env::var_os("ORTOLAN_NO_SIMD").is_none())
}

#[cfg(target_arch = "x86_64")]
fn fast() -> bool {
    use std::sync::OnceLock;
    static FAST: OnceLock<bool> = OnceLock::new();
    *FAST.get_or_init(|| {
        std::env::var_os("TACHYON_NO_SIMD").is_none() && std::env::var_os("ORTOLAN_NO_SIMD").is_none()
            && is_x86_feature_detected!("avx2")
            && is_x86_feature_detected!("popcnt")
            && is_x86_feature_detected!("bmi1")
    })
}

/// The words in [lo, hi) of length a..=b whose letters and pairs are within `maxd` typos of the query word's
/// (`qm`, `qp`), in order, appended to `out`.
#[allow(clippy::too_many_arguments)]
pub fn typo<M: Mask>(lens: &[u8], masks: &[M], pairs: &[u64], lo: usize, hi: usize, a: u8, b: u8, qm: u64, qp: u64, maxd: usize, out: &mut Vec<u32>) {
    #[cfg(target_arch = "x86_64")]
    if fast() {
        // SAFETY: the processor has AVX2, POPCNT and BMI1 (checked once above)
        return unsafe { typo_avx2(lens, masks, pairs, lo, hi, a, b, qm, qp, maxd, out) };
    }
    #[cfg(target_arch = "aarch64")]
    if fast_neon() {
        // SAFETY: NEON is mandatory on aarch64
        return unsafe { typo_neon(lens, masks, pairs, lo, hi, a, b, qm, qp, maxd, out) };
    }
    typo_body(lens, masks, pairs, lo, hi, a, b, qm, qp, maxd, out)
}

/// The words in [lo, hi) longer than `longer` that have the query word's letters but one and its pairs but three:
/// the candidates for a typo in a word still being typed, in order, appended to `out`.
#[allow(clippy::too_many_arguments)]
pub fn prefix<M: Mask>(lens: &[u8], masks: &[M], pairs: &[u64], lo: usize, hi: usize, longer: u8, qm: u64, qp: u64, out: &mut Vec<u32>) {
    #[cfg(target_arch = "x86_64")]
    if fast() {
        // SAFETY: as above
        return unsafe { prefix_avx2(lens, masks, pairs, lo, hi, longer, qm, qp, out) };
    }
    #[cfg(target_arch = "aarch64")]
    if fast_neon() {
        // SAFETY: NEON is mandatory on aarch64
        return unsafe { prefix_neon(lens, masks, pairs, lo, hi, longer, qm, qp, out) };
    }
    prefix_body(lens, masks, pairs, lo, hi, longer, qm, qp, out)
}

/// The loop `typo` replaced.
#[allow(clippy::too_many_arguments)]
pub fn scalar_typo<M: Mask>(lens: &[u8], masks: &[M], pairs: &[u64], lo: usize, hi: usize, a: u8, b: u8, qm: u64, qp: u64, maxd: usize) -> Vec<u32> {
    let mut out = Vec::new();
    for (k, _) in lens[lo..hi].iter().enumerate().filter(|(_, &l)| l >= a && l <= b) {
        let i = lo + k;
        let m = masks[i].wide();
        if (qm & !m).count_ones() as usize > maxd || (m & !qm).count_ones() as usize > maxd || (qp & !pairs[i]).count_ones() as usize > 3 * maxd {
            continue;
        }
        out.push(i as u32);
    }
    out
}

/// The loop `prefix` replaced.
#[allow(clippy::too_many_arguments)]
pub fn scalar_prefix<M: Mask>(lens: &[u8], masks: &[M], pairs: &[u64], lo: usize, hi: usize, longer: u8, qm: u64, qp: u64) -> Vec<u32> {
    let mut out = Vec::new();
    for (k, _) in lens[lo..hi].iter().enumerate().filter(|(_, &l)| l > longer) {
        let i = lo + k;
        if (qm & !masks[i].wide()).count_ones() <= 1 && (qp & !pairs[i]).count_ones() <= 3 {
            out.push(i as u32);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_as_the_loops_they_replaced() {
        // a dictionary of pseudo-random words: lengths, masks and pairs with few bits, as real words have
        let n = 5000;
        let mut s = 12345u64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        let lens: Vec<u8> = (0..n).map(|_| (next() % 20) as u8).collect();
        let masks: Vec<u64> = (0..n).map(|_| next() & next() & next()).collect();
        let pairs: Vec<u64> = (0..n).map(|_| next() & next() & next()).collect();
        for t in 0..300 {
            let qm = next() & next() & next();
            let qp = next() & next() & next();
            let lo = (next() % n as u64) as usize;
            let hi = (lo + (next() % 900) as usize).min(n);
            let len = (t % 18) as u8 + 1;
            for maxd in 1..=2usize {
                let (a, b) = (len.saturating_sub(maxd as u8), len + maxd as u8);
                let mut got = Vec::new();
                typo(&lens, &masks, &pairs, lo, hi, a, b, qm, qp, maxd, &mut got);
                assert_eq!(got, scalar_typo(&lens, &masks, &pairs, lo, hi, a, b, qm, qp, maxd));
                let mut got = Vec::new();
                typo_body(&lens, &masks, &pairs, lo, hi, a, b, qm, qp, maxd, &mut got);
                assert_eq!(got, scalar_typo(&lens, &masks, &pairs, lo, hi, a, b, qm, qp, maxd));
            }
            let mut got = Vec::new();
            prefix(&lens, &masks, &pairs, lo, hi, len, qm, qp, &mut got);
            assert_eq!(got, scalar_prefix(&lens, &masks, &pairs, lo, hi, len, qm, qp));
            let mut got = Vec::new();
            prefix_body(&lens, &masks, &pairs, lo, hi, len, qm, qp, &mut got);
            assert_eq!(got, scalar_prefix(&lens, &masks, &pairs, lo, hi, len, qm, qp));
        }
        // the edges: 255 and 0
        let mut got = Vec::new();
        prefix(&[255, 254, 0], &[0u64; 3], &[0; 3], 0, 3, 254, 0, 0, &mut got);
        assert_eq!(got, vec![0]);
    }

    #[test]
    fn folded_masks_pass_every_word_the_whole_masks_pass() {
        let fold = |m: u64| (m | m >> 32) as u32;
        let n = 5000;
        let mut s = 777u64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        let lens: Vec<u8> = (0..n).map(|_| (next() % 20) as u8).collect();
        let masks: Vec<u64> = (0..n).map(|_| next() & next() & next()).collect();
        let folded: Vec<u32> = masks.iter().map(|&m| fold(m)).collect();
        let pairs: Vec<u64> = (0..n).map(|_| next() & next() & next()).collect();
        let mut more = 0;
        for t in 0..300 {
            let (qm, qp) = (next() & next() & next(), next() & next() & next());
            let qf = fold(qm) as u64;
            let (lo, len) = ((next() % n as u64) as usize, (t % 18) as u8 + 1);
            let hi = (lo + (next() % 900) as usize).min(n);
            for maxd in 1..=2usize {
                let (a, b) = (len.saturating_sub(maxd as u8), len + maxd as u8);
                let whole = scalar_typo(&lens, &masks, &pairs, lo, hi, a, b, qm, qp, maxd);
                let mut got = Vec::new();
                typo(&lens, &folded, &pairs, lo, hi, a, b, qf, qp, maxd, &mut got);
                assert_eq!(got, scalar_typo(&lens, &folded, &pairs, lo, hi, a, b, qf, qp, maxd));
                assert!(whole.iter().all(|i| got.binary_search(i).is_ok()));
                more += got.len() - whole.len();
            }
            let whole = scalar_prefix(&lens, &masks, &pairs, lo, hi, len, qm, qp);
            let mut got = Vec::new();
            prefix(&lens, &folded, &pairs, lo, hi, len, qf, qp, &mut got);
            assert!(whole.iter().all(|i| got.binary_search(i).is_ok()));
        }
        assert!(more > 0, "random masks this dense must fold some letters together");
    }
}
