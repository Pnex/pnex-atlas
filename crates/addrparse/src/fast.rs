//! The forward pass of the model in plain Rust, for one text: the same scores as `Model::forward`, without the
//! cost of the candle operations (about 0.5 ms for one text).

// The rows of `DIM` values read as rows: `chunks_exact(DIM)` is clearer than `as_chunks::<DIM>()`.
#![allow(clippy::chunks_exact_to_as_chunks)]

use super::{DIM, HEADS, LABELS, LAYERS};
use candle_core::{Device, Result, Tensor};
use std::collections::HashMap;

/// 8 sums in parallel: LLVM makes SIMD code of it. One sum in order (`zip().sum()`) stays scalar.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = [0f32; 8];
    let ((ca, ra), (cb, rb)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    let tail: f32 = ra.iter().zip(rb).map(|(x, y)| x * y).sum();
    for (x, y) in ca.iter().zip(cb) {
        for k in 0..8 {
            acc[k] += x[k] * y[k];
        }
    }
    acc.iter().sum::<f32>() + tail
}

/// `Y = X W^T + b` for all the words at once. `wt` is W^T: (in, out), made at the load.
struct Linear {
    wt: Vec<f32>,
    b: Vec<f32>,
}

/// `y_i = b + sum_k x_i[k] * wt_k` for each row `i`. The outputs go by tiles of 32 that stay in registers for
/// the whole loop on `k`: with a store of `y` at each `k`, the loads and stores limit the speed.
#[inline(always)]
fn kernel(wt: &[f32], b: &[f32], x: &[f32], y: &mut [f32], fma: bool) {
    const TILE: usize = 32;
    let out = b.len();
    let n = wt.len() / out;
    let l = x.len() / n;
    let mul_add = |a: f32, w: f32, acc: f32| if fma { a.mul_add(w, acc) } else { acc + a * w };
    let mut t = 0;
    while t + TILE <= out {
        // Two rows at once: each tile of `wt` is read one time for the two rows.
        let mut i = 0;
        while i < l {
            let two = i + 1 < l;
            let mut acc0 = [0f32; TILE];
            let mut acc1 = [0f32; TILE];
            acc0.copy_from_slice(&b[t..t + TILE]);
            acc1.copy_from_slice(&b[t..t + TILE]);
            for k in 0..n {
                let w: &[f32; TILE] = wt[k * out + t..k * out + t + TILE].try_into().unwrap();
                let a0 = x[i * n + k];
                let a1 = if two { x[(i + 1) * n + k] } else { 0.0 };
                for j in 0..TILE {
                    acc0[j] = mul_add(a0, w[j], acc0[j]);
                    acc1[j] = mul_add(a1, w[j], acc1[j]);
                }
            }
            y[i * out + t..i * out + t + TILE].copy_from_slice(&acc0);
            if two {
                y[(i + 1) * out + t..(i + 1) * out + t + TILE].copy_from_slice(&acc1);
            }
            i += 2;
        }
        t += TILE;
    }
    for i in 0..l {
        for o in t..out {
            y[i * out + o] = b[o] + (0..n).map(|k| x[i * n + k] * wt[k * out + o]).sum::<f32>();
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
fn kernel_avx2(wt: &[f32], b: &[f32], x: &[f32], y: &mut [f32]) {
    kernel(wt, b, x, y, true)
}

impl Linear {
    fn new(w: Vec<f32>, b: Vec<f32>) -> Self {
        let out = b.len();
        let n = w.len() / out;
        let mut wt = vec![0f32; w.len()];
        for o in 0..out {
            for k in 0..n {
                wt[k * out + o] = w[o * n + k];
            }
        }
        Linear { wt, b }
    }

    /// `x`: (l, in), `y`: (l, out), row-major.
    fn apply(&self, x: &[f32], y: &mut [f32]) {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")
        {
            // SAFETY: the CPU has AVX2 and FMA.
            return unsafe { kernel_avx2(&self.wt, &self.b, x, y) };
        }
        kernel(&self.wt, &self.b, x, y, false)
    }
}

struct Norm {
    w: Vec<f32>,
    b: Vec<f32>,
}

impl Norm {
    /// Each row of `x` (rows of `self.w.len()` values).
    fn apply(&self, x: &[f32], y: &mut [f32]) {
        let d = self.w.len();
        for (x, y) in x.chunks_exact(d).zip(y.chunks_exact_mut(d)) {
            let mean = x.iter().sum::<f32>() / d as f32;
            let var = x.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / d as f32;
            let r = 1.0 / (var + 1e-5).sqrt();
            for k in 0..d {
                y[k] = (x[k] - mean) * r * self.w[k] + self.b[k];
            }
        }
    }
}

struct Layer {
    ln1: Norm,
    qkv: Linear,
    o: Linear,
    ln2: Norm,
    ff1: Linear,
    ff2: Linear,
}

pub struct Weights {
    /// The table of the parts in int8, one scale per row: 8 MB in place of 33 MB, and fewer cache misses.
    parts: Vec<i8>,
    scales: Vec<f32>,
    position: Vec<f32>,
    layers: Vec<Layer>,
    ln: Norm,
    out: Linear,
}

/// The `gelu` of candle: the tanh form.
fn gelu(x: f32) -> f32 {
    0.5 * x * (1.0 + tanh((2.0 / std::f32::consts::PI).sqrt() * (x + 0.044715 * x * x * x)))
}

/// A Padé approximant of `tanh`, error below 1e-4: `f32::tanh` of libm took a third of the parse.
fn tanh(x: f32) -> f32 {
    if x.abs() > 4.97 {
        return x.signum();
    }
    let x2 = x * x;
    let p = x * (135135.0 + x2 * (17325.0 + x2 * (378.0 + x2)));
    let q = 135135.0 + x2 * (62370.0 + x2 * (3150.0 + x2 * 28.0));
    p / q
}

/// Rows of `DIM` values to int8, with the scale `max |v| / 127` per row.
pub fn quantize(t: &[f32]) -> (Vec<i8>, Vec<f32>) {
    let mut q = Vec::with_capacity(t.len());
    let scales = t
        .chunks_exact(DIM)
        .map(|r| {
            let c = r.iter().fold(0f32, |m, v| m.max(v.abs())) / 127.0;
            q.extend(
                r.iter()
                    .map(|v| if c > 0.0 { (v / c).round() as i8 } else { 0 }),
            );
            c
        })
        .collect();
    (q, scales)
}

impl Weights {
    /// The weights of a safetensors file: the training output (`parts.weight` in f32) or the packed form
    /// (`parts.q` in int8 and `parts.scale`).
    pub fn load(bytes: &[u8]) -> Result<Self> {
        let t: HashMap<String, Tensor> =
            candle_core::safetensors::load_buffer(bytes, &Device::Cpu)?;
        let v = |k: &str| -> Result<Vec<f32>> {
            t.get(k)
                .ok_or_else(|| candle_core::Error::Msg(format!("no {k}")))?
                .flatten_all()?
                .to_vec1()
        };
        let lin = |k: &str| -> Result<Linear> {
            Ok(Linear::new(
                v(&format!("{k}.weight"))?,
                v(&format!("{k}.bias"))?,
            ))
        };
        let norm = |k: &str| -> Result<Norm> {
            Ok(Norm {
                w: v(&format!("{k}.weight"))?,
                b: v(&format!("{k}.bias"))?,
            })
        };
        let layers = (0..LAYERS)
            .map(|i| {
                let p = format!("layer{i}");
                Ok(Layer {
                    ln1: norm(&format!("{p}.ln1"))?,
                    qkv: lin(&format!("{p}.qkv"))?,
                    o: lin(&format!("{p}.o"))?,
                    ln2: norm(&format!("{p}.ln2"))?,
                    ff1: lin(&format!("{p}.ff1"))?,
                    ff2: lin(&format!("{p}.ff2"))?,
                })
            })
            .collect::<Result<_>>()?;
        let (parts, scales) = match t.get("parts.q") {
            Some(q) => (
                q.to_vec1::<u8>()?.into_iter().map(|b| b as i8).collect(),
                v("parts.scale")?,
            ),
            None => quantize(&v("parts.weight")?),
        };
        Ok(Weights {
            parts,
            scales,
            position: v("position.weight")?,
            layers,
            ln: norm("ln")?,
            out: lin("out")?,
        })
    }

    /// The scores of the labels for each word. `parts`: the output of `features`.
    pub fn scores(&self, parts: &[Vec<u32>]) -> Vec<Vec<f32>> {
        let l = parts.len();
        let mut x = vec![0f32; l * DIM];
        for (j, ids) in parts.iter().enumerate() {
            let v = &mut x[j * DIM..(j + 1) * DIM];
            v.copy_from_slice(&self.position[j * DIM..(j + 1) * DIM]);
            for &id in ids {
                let (e, c) = (
                    &self.parts[id as usize * DIM..(id as usize + 1) * DIM],
                    self.scales[id as usize],
                );
                v.iter_mut().zip(e).for_each(|(a, &b)| *a += c * b as f32);
            }
        }
        let dh = DIM / HEADS;
        let scale = 1.0 / (dh as f32).sqrt();
        let mut h = vec![0f32; l * DIM];
        let mut a = vec![0f32; l * DIM];
        let mut o = vec![0f32; l * DIM];
        let mut f = vec![0f32; l * 2 * DIM];
        let mut qkv = vec![0f32; l * 3 * DIM];
        let mut s = vec![0f32; l];
        for layer in &self.layers {
            layer.ln1.apply(&x, &mut h);
            layer.qkv.apply(&h, &mut qkv);
            a.fill(0.0);
            for i in 0..l {
                for hd in 0..HEADS {
                    let q = &qkv[i * 3 * DIM + hd * dh..i * 3 * DIM + (hd + 1) * dh];
                    for (j, s) in s.iter_mut().enumerate() {
                        *s = dot(
                            q,
                            &qkv[j * 3 * DIM + DIM + hd * dh..j * 3 * DIM + DIM + (hd + 1) * dh],
                        ) * scale;
                    }
                    let m = s.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
                    let mut z = 0.0;
                    s.iter_mut().for_each(|v| {
                        *v = (*v - m).exp();
                        z += *v;
                    });
                    let ai = &mut a[i * DIM + hd * dh..i * DIM + (hd + 1) * dh];
                    for (j, w) in s.iter().enumerate() {
                        let vj = &qkv[j * 3 * DIM + 2 * DIM + hd * dh
                            ..j * 3 * DIM + 2 * DIM + (hd + 1) * dh];
                        ai.iter_mut().zip(vj).for_each(|(o, v)| *o += w / z * v);
                    }
                }
            }
            layer.o.apply(&a, &mut o);
            x.iter_mut().zip(&o).for_each(|(v, o)| *v += o);
            layer.ln2.apply(&x, &mut h);
            layer.ff1.apply(&h, &mut f);
            f.iter_mut().for_each(|v| *v = gelu(*v));
            layer.ff2.apply(&f, &mut o);
            x.iter_mut().zip(&o).for_each(|(v, o)| *v += o);
        }
        self.ln.apply(&x, &mut h);
        let mut y = vec![0f32; l * LABELS.len()];
        self.out.apply(&h, &mut y);
        y.chunks_exact(LABELS.len()).map(<[f32]>::to_vec).collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tanh_is_close() {
        let worst = (-100_000..=100_000)
            .map(|i| i as f32 / 10_000.0)
            .map(|x| (super::tanh(x) - x.tanh()).abs())
            .fold(0f32, f32::max);
        assert!(worst < 1e-4, "{worst}");
    }
}
