//! Qwen2-VL text stack, single sequence ending at the pointer pad. Image
//! embeddings are substituted directly. Never project to vocabulary logits.
//! Dimensions and token IDs are fixed by the authenticated GUI-Actor snapshot.
use super::{checkpoint::Checkpoint, tokenizer::Prompt};
use std::io::{Read, Seek};
use vayun_vision::dense::{attention, linear, rotate};

pub(super) const WIDTH: usize = 1536;
const FF: usize = 8960;
const HEADS: usize = 12;
const KV: usize = 2;
const DIM: usize = 128;
const IMAGE: u32 = 151655;
const POINTER: u32 = 151661;

fn rms(values: &[f32], scale: &[f32]) -> Option<Vec<f32>> {
    let n = scale.len();
    if n == 0 || values.is_empty() || !values.len().is_multiple_of(n) {
        return None;
    }
    let mut result = Vec::with_capacity(values.len());
    for row in values.chunks_exact(n) {
        let factor = (row.iter().map(|x| x * x).sum::<f32>() / n as f32 + 1e-6)
            .sqrt()
            .recip();
        if !factor.is_finite() || factor == 0. {
            return None;
        }
        result.extend(row.iter().zip(scale).map(|(x, w)| x * factor * w));
    }
    result.iter().all(|x| x.is_finite()).then_some(result)
}

fn add(residual: &mut [f32], update: &[f32]) -> Option<()> {
    if residual.len() != update.len() {
        return None;
    }
    for (a, b) in residual.iter_mut().zip(update) {
        *a += b;
        if !a.is_finite() {
            return None;
        }
    }
    Some(())
}

fn angles([t, h, w]: [usize; 3]) -> [f32; DIM / 2] {
    // The 16/24/24 partition spans each half of a language attention head.
    std::array::from_fn(|i| {
        let pos = match i {
            0..16 => t,
            16..40 => h,
            _ => w,
        };
        pos as f32 / 1_000_000f32.powf(2.0 * i as f32 / DIM as f32)
    })
}

fn image_prompt(prompt: &Prompt, image: &[f32]) -> bool {
    let n = prompt.ids.len();
    (1..=1024).contains(&n)
        && prompt.pointer == n - 1
        && prompt.ids.last() == Some(&POINTER)
        && prompt.positions.len() == n
        && !prompt.image.is_empty()
        && prompt.image.end < n
        && prompt.image.len() * WIDTH == image.len()
        && prompt
            .ids
            .iter()
            .enumerate()
            .all(|(i, &id)| (id == IMAGE) == prompt.image.contains(&i) && (id == POINTER) == (i == prompt.pointer))
}

fn block<R: Read + Seek>(
    store: &mut Checkpoint<R>,
    x: &mut [f32],
    positions: &[[usize; 3]],
    layer: usize,
    stop: &dyn Fn() -> bool,
) -> Option<()> {
    let prefix = format!("model.layers.{layer}");
    let mut load = |key: &str, shape: &[usize]| {
        if stop() {
            return None;
        }
        store.tensor(&format!("{prefix}.{key}"), shape)
    };
    {
        let input = rms(x, &load("input_layernorm.weight", &[WIDTH])?)?;
        let mut project = |kind: &str, out: usize| {
            let weight = load(&format!("self_attn.{kind}_proj.weight"), &[out, WIDTH])?;
            let bias = load(&format!("self_attn.{kind}_proj.bias"), &[out])?;
            linear(&input, &weight, Some(&bias), WIDTH, stop)
        };
        let mut q = project("q", WIDTH)?;
        let mut k = project("k", KV * DIM)?;
        let v = project("v", KV * DIM)?;
        for ((query, key), &pos) in q
            .as_chunks_mut::<WIDTH>()
            .0
            .iter_mut()
            .zip(k.as_chunks_mut::<{ KV * DIM }>().0.iter_mut())
            .zip(positions)
        {
            let frequency = angles(pos);
            rotate(query, DIM, &frequency)?;
            rotate(key, DIM, &frequency)?;
        }
        let weighted = attention(&q, &k, &v, HEADS, KV, DIM, true, stop)?;
        let proj = load("self_attn.o_proj.weight", &[WIDTH, WIDTH])?;
        add(x, &linear(&weighted, &proj, None, WIDTH, stop)?)?;
    }
    let input = rms(x, &load("post_attention_layernorm.weight", &[WIDTH])?)?;
    let mut gate = linear(&input, &load("mlp.gate_proj.weight", &[FF, WIDTH])?, None, WIDTH, stop)?;
    let up = linear(&input, &load("mlp.up_proj.weight", &[FF, WIDTH])?, None, WIDTH, stop)?;
    for (g, u) in gate.iter_mut().zip(up) {
        *g = (*g / (1.0 + (-*g).exp())) * u;
    }
    add(
        x,
        &linear(&gate, &load("mlp.down_proj.weight", &[WIDTH, FF])?, None, FF, stop)?,
    )
}

pub(super) fn pointer<R: Read + Seek>(
    store: &mut Checkpoint<R>,
    prompt: &Prompt,
    image: &[f32],
    stop: &dyn Fn() -> bool,
) -> Option<Vec<f32>> {
    if !image_prompt(prompt, image) {
        return None;
    }
    let mut x = Vec::with_capacity(prompt.ids.len() * WIDTH);
    let mut pictures = image.as_chunks::<WIDTH>().0.iter();
    for &id in &prompt.ids {
        if stop() {
            return None;
        }
        if id == IMAGE {
            x.extend_from_slice(pictures.next()?);
        } else {
            x.extend(store.embedding(id, WIDTH)?);
        }
    }
    for layer in 0..28 {
        block(store, &mut x, &prompt.positions, layer, stop)?;
    }
    rms(
        &x[prompt.pointer * WIDTH..],
        &store.tensor("model.norm.weight", &[WIDTH])?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multimodal_angles_partition_each_half_and_rms_is_per_token() {
        let phases = angles([0, 7, 11]);
        assert_eq!(phases[..16], [0.; 16]);
        assert!((phases[16] - 7.0 / 1e6_f32.powf(0.25)).abs() < 1e-6);
        assert!((phases[40] - 11.0 / 1e6_f32.powf(0.625)).abs() < 1e-6);
        let x = rms(&[0., 0., 1., -1.], &[2., 3.]).unwrap();
        assert_eq!(x[..2], [0., 0.]);
        assert!((x[2] - 2.0).abs() < 2e-6 && (x[3] + 3.0).abs() < 2e-6);
        assert!(rms(&[1., f32::INFINITY], &[1., 1.]).is_none());
    }
    #[test]
    fn no_extra_image_or_pointer_control_tokens() {
        let mut prompt = Prompt {
            ids: vec![3, IMAGE, IMAGE, POINTER],
            image: 1..3,
            pointer: 3,
            positions: vec![[0; 3]; 4],
        };
        let image = vec![0.; WIDTH * 2];
        assert!(image_prompt(&prompt, &image));
        assert!(!image_prompt(&prompt, &image[..WIDTH]));
        for id in [IMAGE, POINTER] {
            prompt.ids[0] = id;
            assert!(!image_prompt(&prompt, &image));
        }
        prompt.ids[0] = 3;
        prompt.pointer = 0;
        assert!(!image_prompt(&prompt, &image));
    }
}
