//! Packs the output of `train` for the binary: the table of the parts in int8 with one scale per row
//! (`parts.q`, `parts.scale`), the other weights in f32. 34 MB to 9 MB.
//! `cargo run --release -p addrparse --example pack -- model.safetensors crates/addrparse/model/be.safetensors`
use candle_core::{Device, Tensor};
use std::collections::HashMap;

fn main() -> candle_core::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let mut t: HashMap<String, Tensor> = candle_core::safetensors::load(&a[1], &Device::Cpu)?;
    let parts = t.remove("parts.weight").expect("parts.weight");
    let (q, scales) = addrparse::quantize(&parts.flatten_all()?.to_vec1()?);
    let n = scales.len();
    t.insert(
        "parts.q".into(),
        Tensor::from_vec(
            q.into_iter().map(|b| b as u8).collect::<Vec<u8>>(),
            parts.elem_count(),
            &Device::Cpu,
        )?,
    );
    t.insert(
        "parts.scale".into(),
        Tensor::from_vec(scales, n, &Device::Cpu)?,
    );
    candle_core::safetensors::save(&t, &a[2])
}
