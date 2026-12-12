//! The address parser of D53: a small neural model for CPU. Each word of the text gets one label.
//!
//! A word is the sum of the embeddings of its hashed parts (the word, its character n-grams, its shape and
//! some flags). Two layers of self-attention give the context of the whole text.

mod fast;
pub use fast::quantize;

use candle_core::{D, Device, IndexOp, Module, Result, Tensor};
use candle_nn::{Embedding, Init, Linear, VarBuilder, linear};

/// The labels, in the order of the model output. The names are the names of libpostal.
pub const LABELS: [&str; 5] = ["road", "house_number", "postcode", "city", "unit"];
/// Hash buckets of the word parts. Bucket 0 is the padding.
pub const BUCKETS: usize = 1 << 17;
const DIM: usize = 64;
const HEADS: usize = 4;
const LAYERS: usize = 2;
/// The text keeps its first words only.
pub const MAX_WORDS: usize = 32;
/// The parts of a word are at most this number.
const MAX_PARTS: usize = 40;

/// A word of the text: its bytes, and a comma (or a semicolon) before or after it.
#[derive(Clone, Copy, Debug)]
pub struct Word {
    pub start: usize,
    pub end: usize,
    pub comma_before: bool,
    pub comma_after: bool,
}

/// The words: the runs of characters between spaces, commas and semicolons.
pub fn words(text: &str) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let mut start = None;
    let mut comma = false;
    let sep = |c: char| c.is_whitespace() || c == ',' || c == ';';
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        if sep(c) {
            if let Some(s) = start.take() {
                out.push(Word {
                    start: s,
                    end: i,
                    comma_before: comma,
                    comma_after: false,
                });
                comma = false;
            }
            if c == ',' || c == ';' {
                comma = true;
                if let Some(w) = out.last_mut() {
                    w.comma_after = true;
                }
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    out.truncate(MAX_WORDS);
    out
}

fn bucket(kind: &str, s: &str) -> u32 {
    let h = kind
        .bytes()
        .chain([0])
        .chain(s.bytes())
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
        });
    (h % (BUCKETS as u64 - 1)) as u32 + 1
}

/// `Aa9`: the classes of the characters, with each run cut to 2.
fn shape(w: &str) -> String {
    let mut out = String::new();
    let mut last = (' ', 0);
    for c in w.chars() {
        let k = if c.is_numeric() {
            '9'
        } else if c.is_uppercase() {
            'A'
        } else if c.is_alphabetic() {
            'a'
        } else {
            c
        };
        last = if k == last.0 { (k, last.1 + 1) } else { (k, 1) };
        if last.1 <= 2 {
            out.push(k);
        }
    }
    out
}

/// The hashed parts of each word.
pub fn features(text: &str, words: &[Word]) -> Vec<Vec<u32>> {
    let n = words.len();
    words
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let raw = &text[w.start..w.end];
            let low = raw.to_lowercase();
            let mut f = vec![
                bucket("w", &low),
                bucket("s", &shape(raw)),
                bucket("p", &i.min(6).to_string()),
                bucket("e", &(n - 1 - i).min(6).to_string()),
            ];
            if w.comma_before {
                f.push(bucket("c<", ""));
            }
            if w.comma_after {
                f.push(bucket("c>", ""));
            }
            if low.bytes().all(|b| b.is_ascii_digit()) {
                f.push(bucket("d", &low.len().to_string()));
            }
            // The n-grams of characters are slices of one string: no string for each n-gram.
            let b = format!("<{low}>");
            let ends: Vec<usize> = b.char_indices().map(|(i, _)| i).chain([b.len()]).collect();
            for k in 2..=4 {
                for c in 0..ends.len().saturating_sub(k) {
                    if f.len() >= MAX_PARTS {
                        break;
                    }
                    f.push(bucket("g", &b[ends[c]..ends[c + k]]));
                }
            }
            f
        })
        .collect()
}

/// Layer normalization with the basic operations. The fast `candle_nn::LayerNorm` has no gradient: with it,
/// the training stops in silence before the embeddings.
struct LayerNorm {
    w: Tensor,
    b: Tensor,
}

fn layer_norm(dim: usize, vb: VarBuilder) -> Result<LayerNorm> {
    Ok(LayerNorm {
        w: vb.get_with_hints(dim, "weight", Init::Const(1.0))?,
        b: vb.get_with_hints(dim, "bias", Init::Const(0.0))?,
    })
}

impl LayerNorm {
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let x = x.broadcast_sub(&x.mean_keepdim(D::Minus1)?)?;
        let var = x.sqr()?.mean_keepdim(D::Minus1)?;
        x.broadcast_div(&(var + 1e-5)?.sqrt()?)?
            .broadcast_mul(&self.w)?
            .broadcast_add(&self.b)
    }
}

struct Layer {
    ln1: LayerNorm,
    qkv: Linear,
    o: Linear,
    ln2: LayerNorm,
    ff1: Linear,
    ff2: Linear,
}

impl Layer {
    fn new(vb: VarBuilder) -> Result<Self> {
        Ok(Layer {
            ln1: layer_norm(DIM, vb.pp("ln1"))?,
            qkv: linear(DIM, 3 * DIM, vb.pp("qkv"))?,
            o: linear(DIM, DIM, vb.pp("o"))?,
            ln2: layer_norm(DIM, vb.pp("ln2"))?,
            ff1: linear(DIM, 2 * DIM, vb.pp("ff1"))?,
            ff2: linear(2 * DIM, DIM, vb.pp("ff2"))?,
        })
    }

    /// `x`: (B, L, D). `bias`: (B, 1, 1, L), 0 for a word, a large negative number for the padding.
    fn forward(&self, x: &Tensor, bias: &Tensor) -> Result<Tensor> {
        let (b, l, _) = x.dims3()?;
        let dh = DIM / HEADS;
        let qkv = self
            .ln1
            .forward(x)?
            .apply(&self.qkv)?
            .reshape((b, l, 3, HEADS, dh))?
            .permute((2, 0, 3, 1, 4))?;
        let (q, k, v) = (
            qkv.i(0)?.contiguous()?,
            qkv.i(1)?.contiguous()?,
            qkv.i(2)?.contiguous()?,
        );
        let scores =
            (q.matmul(&k.t()?.contiguous()?)? / (dh as f64).sqrt())?.broadcast_add(bias)?;
        let a = candle_nn::ops::softmax(&scores, D::Minus1)?
            .matmul(&v)?
            .transpose(1, 2)?
            .reshape((b, l, DIM))?;
        let x = (x + a.apply(&self.o)?)?;
        let f = self
            .ln2
            .forward(&x)?
            .apply(&self.ff1)?
            .gelu()?
            .apply(&self.ff2)?;
        x + f
    }
}

/// The default init of candle (standard deviation 1) is too large for a sum of about 30 parts: training stalls.
fn small_embedding(n: usize, vb: VarBuilder) -> Result<Embedding> {
    let w = vb.get_with_hints(
        (n, DIM),
        "weight",
        Init::Randn {
            mean: 0.0,
            stdev: 0.02,
        },
    )?;
    Ok(Embedding::new(w, DIM))
}

pub struct Model {
    parts: Embedding,
    position: Embedding,
    layers: Vec<Layer>,
    ln: LayerNorm,
    out: Linear,
}

/// A batch: the parts (B, L, K) with their mask, the word mask (B, L).
pub struct Batch {
    pub ids: Tensor,
    pub part_mask: Tensor,
    pub word_mask: Tensor,
}

impl Batch {
    pub fn new(texts: &[Vec<Vec<u32>>], dev: &Device) -> Result<Self> {
        let b = texts.len();
        let l = texts.iter().map(Vec::len).max().unwrap_or(0).max(1);
        let k = texts
            .iter()
            .flatten()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(1);
        let mut ids = vec![0u32; b * l * k];
        let mut pm = vec![0f32; b * l * k];
        let mut wm = vec![0f32; b * l];
        for (i, t) in texts.iter().enumerate() {
            for (j, w) in t.iter().enumerate() {
                wm[i * l + j] = 1.0;
                for (m, &id) in w.iter().enumerate() {
                    ids[(i * l + j) * k + m] = id;
                    pm[(i * l + j) * k + m] = 1.0;
                }
            }
        }
        Ok(Batch {
            ids: Tensor::from_vec(ids, (b, l, k), dev)?,
            part_mask: Tensor::from_vec(pm, (b, l, k), dev)?,
            word_mask: Tensor::from_vec(wm, (b, l), dev)?,
        })
    }
}

impl Model {
    pub fn new(vb: VarBuilder) -> Result<Self> {
        Ok(Model {
            parts: small_embedding(BUCKETS, vb.pp("parts"))?,
            position: small_embedding(MAX_WORDS, vb.pp("position"))?,
            layers: (0..LAYERS)
                .map(|i| Layer::new(vb.pp(format!("layer{i}"))))
                .collect::<Result<_>>()?,
            ln: layer_norm(DIM, vb.pp("ln"))?,
            out: linear(DIM, LABELS.len(), vb.pp("out"))?,
        })
    }

    /// The scores of the labels: (B, L, labels).
    pub fn forward(&self, batch: &Batch) -> Result<Tensor> {
        self.forward_with(self.parts.embeddings(), batch)
    }

    /// `forward` with another table of the parts: the training gives the rows of the batch only.
    pub fn forward_with(&self, parts: &Tensor, batch: &Batch) -> Result<Tensor> {
        let (b, l, _) = batch.ids.dims3()?;
        let x = Embedding::new(parts.clone(), DIM)
            .forward(&batch.ids)?
            .broadcast_mul(&batch.part_mask.unsqueeze(3)?)?
            .sum(2)?;
        let pos = self
            .position
            .forward(&Tensor::arange(0u32, l as u32, batch.ids.device())?)?;
        let mut x = x.broadcast_add(&pos)?;
        let bias = ((&batch.word_mask - 1.0)? * 1e9)?.reshape((b, 1, 1, l))?;
        for layer in &self.layers {
            x = layer.forward(&x, &bias)?;
        }
        self.ln.forward(&x)?.apply(&self.out)
    }

    /// The mean loss of the words of the batch. `labels`: (B, L) u32, any value for the padding.
    pub fn loss(&self, batch: &Batch, labels: &Tensor) -> Result<Tensor> {
        self.loss_with(self.parts.embeddings(), batch, labels)
    }

    pub fn loss_with(&self, parts: &Tensor, batch: &Batch, labels: &Tensor) -> Result<Tensor> {
        let logits = self.forward_with(parts, batch)?;
        let (b, l, c) = logits.dims3()?;
        let logp = candle_nn::ops::log_softmax(&logits.reshape((b * l, c))?, D::Minus1)?;
        let nll = logp
            .gather(&labels.reshape((b * l, 1))?, 1)?
            .squeeze(1)?
            .neg()?;
        let mask = batch.word_mask.reshape(b * l)?;
        (nll * &mask)?.sum_all()? / mask.sum_all()?.to_scalar::<f32>()? as f64
    }
}

/// The parser: the weights of the model, loaded from a safetensors file.
pub struct Parser {
    weights: fast::Weights,
}

/// The model of the binary: Belgium (journal `2026-12-12-addrparse-belgium.md`), packed by the example `pack`.
static MODEL: &[u8] = include_bytes!("../model/be.safetensors");

impl Parser {
    /// The model of the binary.
    pub fn embedded() -> Result<Self> {
        Ok(Parser {
            weights: fast::Weights::load(MODEL)?,
        })
    }

    /// A model file: the output of `train`, or of `pack`.
    pub fn load(path: &std::path::Path) -> Result<Self> {
        Ok(Parser {
            weights: fast::Weights::load(&std::fs::read(path)?)?,
        })
    }

    /// The (label, value) pairs in the order of the text. Two words in a row with one label are one value.
    pub fn parse(&self, text: &str) -> Result<Vec<(String, String)>> {
        let ws = words(text);
        let labels: Vec<usize> = self
            .weights
            .scores(&features(text, &ws))
            .iter()
            .map(|s| (0..s.len()).fold(0, |m, k| if s[k] > s[m] { k } else { m }))
            .collect();
        let mut out: Vec<(String, String)> = Vec::new();
        for (w, &k) in ws.iter().zip(&labels) {
            let (label, s) = (LABELS[k], &text[w.start..w.end]);
            match out.last_mut() {
                Some((l, v)) if l == label && !w.comma_before => {
                    v.push(' ');
                    v.push_str(s);
                }
                _ => out.push((label.to_string(), s.to_string())),
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use candle_core::{DType, Device, IndexOp};
    use candle_nn::{VarBuilder, VarMap};

    /// The forward pass in plain Rust gives the scores of the candle model, to the error of int8.
    #[test]
    fn fast_scores_as_candle() {
        let vm = VarMap::new();
        let model =
            super::Model::new(VarBuilder::from_varmap(&vm, DType::F32, &Device::Cpu)).unwrap();
        // Random weights for the norms and the biases too: the test must see each of them.
        for v in vm.all_vars() {
            v.set(&v.randn_like(0.0, 0.3).unwrap()).unwrap();
        }
        let path = std::env::temp_dir().join("addrparse-fast-test.safetensors");
        vm.save(&path).unwrap();
        let fast = super::fast::Weights::load(&std::fs::read(&path).unwrap()).unwrap();
        for text in [
            "Rue de la Loi 16, 1000 Bruxelles",
            "9000 Gent, Kouter 1",
            "x",
        ] {
            let f = super::features(text, &super::words(text));
            let want: Vec<Vec<f32>> = model
                .forward(&super::Batch::new(std::slice::from_ref(&f), &Device::Cpu).unwrap())
                .unwrap()
                .i(0)
                .unwrap()
                .to_vec2()
                .unwrap();
            let got = fast.scores(&f);
            for (a, b) in want.iter().flatten().zip(got.iter().flatten()) {
                // The table of the parts is in int8 in the fast pass: a small error.
                assert!(
                    (a - b).abs() < 2e-2 * (1.0 + a.abs()),
                    "{text}: {want:?} {got:?}"
                );
            }
        }
    }

    /// The first form of the n-grams, with one string for each n-gram: the hashes must not change, or the model
    /// no longer fits.
    #[test]
    fn ngrams_keep_their_hashes() {
        for t in [
            "Rue de l'Église 12, 1000 Bruxelles",
            "東京都 1-9-1",
            "a",
            "Śląska 4/2 bte 0076",
        ] {
            let ws = super::words(t);
            let all = super::features(t, &ws);
            for (w, f) in ws.iter().zip(&all) {
                let low = t[w.start..w.end].to_lowercase();
                let fixed = 4
                    + w.comma_before as usize
                    + w.comma_after as usize
                    + low.bytes().all(|b| b.is_ascii_digit()) as usize;
                let chars: Vec<char> = format!("<{low}>").chars().collect();
                let want: Vec<u32> = (2..=4)
                    .flat_map(|k| {
                        chars
                            .windows(k)
                            .map(|c| super::bucket("g", &c.iter().collect::<String>()))
                            .collect::<Vec<_>>()
                    })
                    .take(super::MAX_PARTS - fixed)
                    .collect();
                assert_eq!(&f[fixed..], &want[..], "{t}");
            }
        }
    }

    #[test]
    fn words_and_commas() {
        let t = "Rue de la Loi 16, 1000  Bruxelles";
        let w = super::words(t);
        let s: Vec<&str> = w.iter().map(|w| &t[w.start..w.end]).collect();
        assert_eq!(s, ["Rue", "de", "la", "Loi", "16", "1000", "Bruxelles"]);
        assert!(w[4].comma_after && w[5].comma_before && !w[6].comma_before);
        assert_eq!(super::shape("12bis"), "99aa");
    }
}
