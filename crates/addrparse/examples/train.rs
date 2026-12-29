//! Trains the model of `addrparse` on CPU.
//! `cargo run --release -p addrparse --example train -- train.jsonl model.safetensors [epochs]`
//! `train.jsonl`: the output of `eval train`, one text with the label of each word per line.
//!
//! The table of the parts (8 M weights) is out of candle: each step takes the rows of the batch, and a lazy
//! Adam updates these rows only. With the full table in candle, a step takes 12 times longer.
use candle_core::{DType, Device, Tensor, Var};
use candle_nn::{AdamW, Optimizer, ParamsAdamW, VarBuilder, VarMap};
use std::collections::HashMap;
use std::io::BufRead;

const BATCH: usize = 128;
const LR: f64 = 3e-3;
const DIM: usize = 64;

fn main() -> candle_core::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let epochs: usize = a.get(3).map_or(2, |e| e.parse().unwrap());
    let dev = Device::Cpu;
    let t0 = std::time::Instant::now();
    let mut data: Vec<(Vec<Vec<u32>>, Vec<u32>)> = std::io::BufReader::new(std::fs::File::open(&a[1])?)
        .lines()
        .filter_map(|l| {
            let v: serde_json::Value = serde_json::from_str(&l.ok()?).ok()?;
            let text = v["text"].as_str()?;
            let words = addrparse::words(text);
            let labels: Vec<u32> = v["labels"].as_array()?.iter().map(|x| x.as_u64().unwrap() as u32).collect();
            (labels.len() == words.len() && !words.is_empty()).then(|| (addrparse::features(text, &words), labels))
        })
        .collect();
    eprintln!("{} texts in {:?}", data.len(), t0.elapsed());
    let vm = VarMap::new();
    let model = addrparse::Model::new(VarBuilder::from_varmap(&vm, DType::F32, &dev))?;
    let parts_var = vm.data().lock().unwrap()["parts.weight"].clone();
    let mut table: Vec<f32> = parts_var.flatten_all()?.to_vec1()?;
    let (mut m1, mut m2) = (vec![0f32; table.len()], vec![0f32; table.len()]);
    let dense: Vec<Var> = vm.all_vars().into_iter().filter(|v| v.as_tensor().id() != parts_var.as_tensor().id()).collect();
    let mut opt = AdamW::new(dense, ParamsAdamW { lr: LR, weight_decay: 0.0, ..Default::default() })?;
    let total = (data.len().div_ceil(BATCH) * epochs) as f64;
    let mut seed = 42u64;
    let mut step = 0usize;
    for epoch in 0..epochs {
        // Fisher-Yates with a fixed seed: the same training on each machine.
        for i in (1..data.len()).rev() {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            data.swap(i, (seed >> 33) as usize % (i + 1));
        }
        let (mut sum, mut n) = (0f64, 0usize);
        for chunk in data.chunks(BATCH) {
            // The rows of the batch, and the ids of the batch in these rows.
            let mut rows: HashMap<u32, u32> = HashMap::new();
            let mut ids: Vec<u32> = Vec::new();
            let texts: Vec<Vec<Vec<u32>>> = chunk
                .iter()
                .map(|(f, _)| {
                    f.iter()
                        .map(|w| {
                            w.iter()
                                .map(|&id| {
                                    *rows.entry(id).or_insert_with(|| {
                                        ids.push(id);
                                        ids.len() as u32 - 1
                                    })
                                })
                                .collect()
                        })
                        .collect()
                })
                .collect();
            let small: Vec<f32> = ids.iter().flat_map(|&id| table[id as usize * DIM..(id as usize + 1) * DIM].iter().copied()).collect();
            let small = Var::from_tensor(&Tensor::from_vec(small, (ids.len(), DIM), &dev)?)?;
            let batch = addrparse::Batch::new(&texts, &dev)?;
            let l = chunk.iter().map(|(_, y)| y.len()).max().unwrap();
            let mut y = vec![0u32; chunk.len() * l];
            for (i, (_, ys)) in chunk.iter().enumerate() {
                y[i * l..i * l + ys.len()].copy_from_slice(ys);
            }
            let loss = model.loss_with(small.as_tensor(), &batch, &Tensor::from_vec(y, (chunk.len(), l), &dev)?)?;
            // Linear decay of the learning rate to 10 %.
            let lr = LR * (1.0 - 0.9 * step as f64 / total);
            opt.set_learning_rate(lr);
            let grads = loss.backward()?;
            opt.step(&grads)?;
            step += 1;
            if let Some(g) = grads.get(small.as_tensor()) {
                let g: Vec<f32> = g.flatten_all()?.to_vec1()?;
                let (b1, b2) = (0.9f32, 0.999f32);
                let (c1, c2) = (1.0 - b1.powi(step as i32), 1.0 - b2.powi(step as i32));
                for (r, &id) in ids.iter().enumerate() {
                    for d in 0..DIM {
                        let (k, gi) = (id as usize * DIM + d, g[r * DIM + d]);
                        m1[k] = b1 * m1[k] + (1.0 - b1) * gi;
                        m2[k] = b2 * m2[k] + (1.0 - b2) * gi * gi;
                        table[k] -= lr as f32 * (m1[k] / c1) / ((m2[k] / c2).sqrt() + 1e-8);
                    }
                }
            }
            sum += loss.to_scalar::<f32>()? as f64;
            n += 1;
            if step.is_multiple_of(500) {
                eprintln!("epoch {epoch} step {step}/{} loss {:.4} ({:?})", total as usize, sum / n as f64, t0.elapsed());
                (sum, n) = (0.0, 0);
            }
        }
        parts_var.set(&Tensor::from_vec(table.clone(), parts_var.shape(), &dev)?)?;
        vm.save(&a[2])?;
    }
    eprintln!("done in {:?}", t0.elapsed());
    Ok(())
}
