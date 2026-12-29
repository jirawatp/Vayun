//! The only model inputs are an already approved image and a description.
//! No network, user input, state cache, generated code or text decoding.
use super::{checkpoint::Checkpoint, language, preprocess, tokenizer::Tokenizer, visual, weights};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::io::{Cursor, Read, Seek};
use vayun_vision::{
    locator::{self, Located},
    pointer::{Linear, PointerHead},
};

const HEAD: &str = "multi_patch_pointer_head.";

struct Projection {
    weight: Vec<f32>,
    bias: Vec<f32>,
}
impl Projection {
    fn load<R: Read + Seek>(
        store: &mut Checkpoint<R>,
        name: &str,
        columns: usize,
        expected: Option<usize>,
    ) -> Option<Self> {
        let key = format!("{HEAD}{name}");
        let b = format!("{key}bias");
        let &[rows] = store.shape(&b)? else { return None };
        if rows == 0 || rows > 3 * language::WIDTH || expected.is_some_and(|n| n != rows) {
            return None;
        }
        Some(Self {
            weight: store.tensor(&format!("{key}weight"), &[rows, columns])?,
            bias: store.tensor(&b, &[rows])?,
        })
    }
    fn layer(&self) -> Linear<'_> {
        Linear {
            weight: &self.weight,
            bias: &self.bias,
        }
    }
}

fn scores<R: Read + Seek>(
    store: &mut Checkpoint<R>,
    features: &[f32],
    pointer: &[f32],
    stop: &dyn Fn() -> bool,
) -> Option<Vec<f64>> {
    let n = pointer.len();
    if !(8..=2048).contains(&n) || stop() {
        return None;
    }
    let packed = Projection::load(store, "self_attention.in_proj_", n, Some(3 * n))?;
    let output = Projection::load(store, "self_attention.out_proj.", n, Some(n))?;
    let scale = store.tensor(&format!("{HEAD}layer_norm.weight"), &[n])?;
    let bias = store.tensor(&format!("{HEAD}layer_norm.bias"), &[n])?;
    let mut mlp = |kind: &str| {
        if stop() {
            return None;
        }
        let first = Projection::load(store, &format!("projection_{kind}.0."), n, None)?;
        let second = Projection::load(store, &format!("projection_{kind}.2."), first.bias.len(), Some(n))?;
        Some((first, second))
    };
    let enc = mlp("enc")?;
    let dec = mlp("dec")?;
    PointerHead {
        attention_in: packed.layer(),
        attention_out: output.layer(),
        norm_weight: &scale,
        norm_bias: &bias,
        encoder: [enc.0.layer(), enc.1.layer()],
        decoder: [dec.0.layer(), dec.1.layer()],
    }
    .logits_until(features, pointer, stop)
}

pub(in crate::native_agent) fn decode(bytes: &[u8]) -> Option<(Vec<u8>, [u32; 2])> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 16 * 1024 * 1024,
    });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    let size = [info.width, info.height];
    let pixels = info.width.checked_mul(info.height)? as usize;
    let (color, depth) = reader.output_color_type();
    if !(1..=16 * 1024 * 1024).contains(&pixels)
        || size.iter().any(|&n| n > 32768)
        || info.interlaced
        || info.animation_control.is_some()
        || depth != png::BitDepth::Eight
        || !matches!(color, png::ColorType::Rgb | png::ColorType::Rgba)
    {
        return None;
    }
    let mut rgb = Vec::with_capacity(pixels * 3);
    for _ in 0..size[1] {
        let row = reader.next_row().ok()??;
        if row.data().len() != size[0] as usize * color.samples() {
            return None;
        }
        if color == png::ColorType::Rgb {
            rgb.extend_from_slice(row.data());
            continue;
        }
        for [red, green, blue, opacity] in row.data().as_chunks().0 {
            if *opacity != 255 {
                return None;
            }
            rgb.extend_from_slice(&[*red, *green, *blue]);
        }
    }
    if reader.next_row().ok()?.is_some() {
        return None;
    }
    reader.finish().ok()?;
    Some((rgb, size))
}

// Owned by exactly one query. Retain only the verified file handle and
// tokenizer across frames, never the user's image or the model activations.
#[derive(Default)]
pub(in crate::native_agent) struct Search(Option<(Tokenizer, Checkpoint<std::fs::File>)>);

impl Search {
    pub(super) fn infer(
        &mut self,
        png: &str,
        description: &str,
        threshold: f64,
        stop: &dyn Fn() -> bool,
    ) -> Option<Located> {
        if stop() || png.len() > 6 * 1024 * 1024 || !(locator::MIN_SCORE..=1.).contains(&threshold) {
            return None;
        }
        let (pixels, size) = decode(&STANDARD.decode(png).ok()?)?;
        locator::locate(size, size, None, threshold, |crop| {
            self.look(&pixels, size, description, crop, stop)
        })
    }

    /// One pass over one part of a picture. The point is relative to `crop`.
    pub(super) fn look(
        &mut self,
        pixels: &[u8],
        size: [u32; 2],
        description: &str,
        crop: [u32; 4],
        stop: &dyn Fn() -> bool,
    ) -> Option<Located> {
        #[cfg(test)]
        if let Some(eye) = super::eye::EYE.get() {
            return eye(pixels, size, description, crop).filter(|_| !stop());
        }
        if self.0.is_none() {
            let (json, weights) = weights::model(stop)?;
            let tokenizer = Tokenizer::from_json(&json)?;
            if tokenizer.image_id() != 151655 || stop() {
                return None;
            }
            self.0 = Some((tokenizer, Checkpoint::new(weights)?));
        }
        let (tokenizer, store) = self.0.as_mut()?;
        if stop() {
            return None;
        }
        let input = preprocess::prepare(pixels, size[0], size[1], crop)?;
        let (rows, columns) = (input.rows(), input.columns());
        let prompt = tokenizer.prompt(description, rows, columns)?;
        let features = visual::encode(store, &input.pixels, input.grid_thw, stop)?;
        let pad = language::pointer(store, &prompt, &features, stop)?;
        let logits = scores(store, &features, &pad, stop)?;
        if stop() {
            return None;
        }
        locator::point_from_logits(&logits, rows, columns, crop[2] - crop[0], crop[3] - crop[1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_rgb_only_and_early_cancellation() {
        let make = |alpha: u8| {
            let mut bytes = vec![];
            let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[1, 2, 3, alpha])
                .unwrap();
            bytes
        };
        let opaque = make(255);
        assert_eq!(decode(&opaque), Some((vec![1, 2, 3], [1, 1])));
        assert!(decode(&make(0)).is_none());
        assert!(decode(&opaque[..30]).is_none());
        assert!(Search::default()
            .infer(&STANDARD.encode(opaque), "test", 0.1, &|| true)
            .is_none());
    }

    #[test]
    fn tiny_safetensors_uses_the_pointer_projection_names_and_rejects_missing_weights() {
        use serde_json::json;
        let mut tensors = serde_json::Map::new();
        let mut data = Vec::new();
        let mut add = |key: &str, shape: &[usize], value: f32| {
            let start = data.len();
            for _ in 0..shape.iter().product::<usize>() {
                data.extend_from_slice(&value.to_le_bytes());
            }
            tensors.insert(
                format!("{HEAD}{key}"),
                json!({"dtype":"F32","shape":shape,"data_offsets":[start,data.len()]}),
            );
        };
        for (name, rows) in [
            ("self_attention.in_proj_", 24),
            ("self_attention.out_proj.", 8),
            ("projection_enc.0.", 8),
            ("projection_enc.2.", 8),
            ("projection_dec.0.", 8),
            ("projection_dec.2.", 8),
        ] {
            add(&format!("{name}weight"), &[rows, 8], 0.);
            add(
                &format!("{name}bias"),
                &[rows],
                if name.ends_with(".2.") { 1. } else { 0. },
            );
        }
        add("layer_norm.weight", &[8], 1.);
        add("layer_norm.bias", &[8], 0.);
        let store = |json: &serde_json::Map<String, serde_json::Value>| {
            let header = serde_json::to_vec(json).unwrap();
            let mut blob = (header.len() as u64).to_le_bytes().to_vec();
            blob.extend(header);
            blob.extend_from_slice(&data);
            Checkpoint::new(Cursor::new(blob)).unwrap()
        };
        let evaluate = |s: &mut Checkpoint<_>| scores(s, &[0.; 16], &[0.; 8], &|| false);
        let logits = evaluate(&mut store(&tensors)).unwrap();
        assert!(logits.iter().all(|&n| (n - 8f64.sqrt()).abs() < 1e-5));
        let value = tensors.remove(&format!("{HEAD}layer_norm.bias")).unwrap();
        tensors.insert("unrelated.bias".to_string(), value);
        assert!(evaluate(&mut store(&tensors)).is_none());
    }
}
