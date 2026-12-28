//! Bounded reader for an already authenticated safetensors handle. No file
//! names, mappings, code or deserializers supplied by the model are used.
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};

#[derive(Deserialize, Clone, Copy)]
enum Dtype {
    BF16,
    F32,
}

impl Dtype {
    fn bytes(self) -> usize {
        match self {
            Self::BF16 => 2,
            Self::F32 => 4,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tensor {
    dtype: Dtype,
    shape: Vec<usize>,
    data_offsets: [u64; 2],
}

pub(super) struct Checkpoint<R> {
    file: R,
    start: u64,
    tensors: BTreeMap<String, Tensor>,
}

impl<R: Read + Seek> Checkpoint<R> {
    pub(super) fn new(mut file: R) -> Option<Self> {
        let end = file.seek(SeekFrom::End(0)).ok()?;
        file.rewind().ok()?;
        let mut size = [0u8; 8];
        file.read_exact(&mut size).ok()?;
        let length = u64::from_le_bytes(size);
        if !(2..=2_097_152).contains(&length) || length + 8 >= end {
            return None;
        }
        let mut header = vec![0; length as usize];
        file.read_exact(&mut header).ok()?;
        let mut json: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(&header).ok()?;
        json.remove("__metadata__");
        if json.is_empty() || json.len() > 4096 {
            return None;
        }
        let mut ranges = Vec::with_capacity(json.len());
        let mut tensors = BTreeMap::new();
        for (name, value) in json {
            let tensor: Tensor = serde_json::from_value(value).ok()?;
            if name.is_empty()
                || name.len() > 256
                || tensor.shape.is_empty()
                || tensor.shape.len() > 5
                || tensor.shape.contains(&0)
            {
                return None;
            }
            let bytes = tensor
                .shape
                .iter()
                .try_fold(tensor.dtype.bytes() as u64, |n, &d| n.checked_mul(d as u64))?;
            let [a, b] = tensor.data_offsets;
            if b.checked_sub(a)? != bytes {
                return None;
            }
            ranges.push((a, b));
            tensors.insert(name, tensor);
        }
        ranges.sort_unstable();
        let mut at = 0;
        for (a, b) in ranges {
            if a != at {
                return None;
            }
            at = b;
        }
        let start = length + 8;
        (end - start == at).then_some(Self { file, start, tensors })
    }

    pub(super) fn shape(&self, name: &str) -> Option<&[usize]> {
        Some(&self.tensors.get(name)?.shape)
    }

    pub(super) fn tensor(&mut self, name: &str, shape: &[usize]) -> Option<Vec<f32>> {
        if self.shape(name)? != shape {
            return None;
        }
        self.values(name, 0, shape.iter().try_fold(1usize, |a, &b| a.checked_mul(b))?)
    }

    /// Read one token, never materialize the entire vocabulary matrix.
    pub(super) fn embedding(&mut self, id: u32, width: usize) -> Option<Vec<f32>> {
        let key = "model.embed_tokens.weight";
        let &[vocab, columns] = self.shape(key)? else {
            return None;
        };
        if id as usize >= vocab || columns != width {
            return None;
        }
        self.values(key, (id as usize).checked_mul(width)?, width)
    }

    fn values(&mut self, name: &str, offset: usize, count: usize) -> Option<Vec<f32>> {
        let tensor = self.tensors.get(name)?;
        let [a, b] = tensor.data_offsets;
        let unit = tensor.dtype.bytes();
        let begin = a.checked_add(offset.checked_mul(unit)? as u64)?;
        if count > 32 * 1024 * 1024 || begin.checked_add((count * unit) as u64)? > b {
            return None;
        }
        self.file.seek(SeekFrom::Start(self.start.checked_add(begin)?)).ok()?;
        let mut result = Vec::with_capacity(count);
        let mut buffer = vec![0u8; (count * unit).min(262144)];
        while result.len() < count {
            let n = buffer.len().min((count - result.len()) * unit);
            let part = &mut buffer[..n];
            self.file.read_exact(part).ok()?;
            for bytes in part.chunks_exact(unit) {
                let value = match tensor.dtype {
                    Dtype::BF16 => f32::from_le_bytes([0, 0, bytes[0], bytes[1]]),
                    Dtype::F32 => f32::from_le_bytes(bytes.try_into().ok()?),
                };
                if !value.is_finite() {
                    return None;
                }
                result.push(value);
            }
        }
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn build(header: &str, data: &[u8]) -> Option<Checkpoint<Cursor<Vec<u8>>>> {
        let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(header.as_bytes());
        bytes.extend_from_slice(data);
        Checkpoint::new(Cursor::new(bytes))
    }
    const HEADER: &str = r#"{"model.embed_tokens.weight":{"dtype":"BF16","shape":[2,2],"data_offsets":[0,8]},"q":{"dtype":"F32","shape":[1],"data_offsets":[8,12]}}"#;

    #[test]
    fn embedding_and_projection_are_bounded_views_of_the_same_handle() {
        let bytes = [0x80, 0x3f, 0, 0xc0, 0, 0x3f, 0, 0, 0, 0, 0x40, 0x40];
        let mut store = build(HEADER, &bytes).unwrap();
        assert_eq!(store.tensor("q", &[1]).unwrap(), [3.0]);
        assert_eq!(store.embedding(1, 2).unwrap(), [0.5, 0.0]);
        assert_eq!(store.embedding(0, 2).unwrap(), [1.0, -2.0]);
        assert!(store.embedding(2, 2).is_none());
        assert!(store.embedding(0, 1).is_none());
        assert!(store.tensor("q", &[1, 1]).is_none());
        assert!(store.tensor("unknown", &[1]).is_none());
    }
    #[test]
    fn incompatible_or_nonfinite_weights_never_produce_a_score() {
        for (from, to) in [
            ("8,12", "7,11"),
            ("8,12", "9,13"),
            ("F32", "U32"),
            ("2,2", "2,3"),
            ("2,2", "18446744073709551615,4"),
        ] {
            assert!(build(&HEADER.replace(from, to), &[0; 12]).is_none());
        }
        assert!(build(HEADER, &[0; 11]).is_none());
        assert!(build(HEADER, &[0; 13]).is_none());
        let mut store = build(HEADER, &[255; 12]).unwrap();
        assert!(store.tensor("q", &[1]).is_none());
        assert!(store.embedding(0, 2).is_none());
    }
}
