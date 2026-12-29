//! The one word that Sherpa wants to know before it loads an encoder: its `model_type`. When it is not told, it loads
//! the whole encoder, reads this word in it and loads the encoder again.
//!
//! An ONNX file is one protobuf message. This walks over its outer fields and skips the graph, which is nearly all of
//! the file. The file is outside data: with anything unexpected in it nothing is told, and Sherpa looks for itself.
use std::ffi::CStr;
use std::fs::File;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Seek};
use std::path::Path;

/// Field 14 of `ModelProto`, `metadata_props`: one `StringStringEntryProto`.
const METADATA: u64 = 14 << 3 | TEXT;
const KEY: u64 = 1 << 3 | TEXT;
const VALUE: u64 = 2 << 3 | TEXT;
/// The kinds of a field, in the last three bits of its tag.
const NUMBER: u64 = 0;
const TEXT: u64 = 2;
/// The packaged encoder has 18 fields, and no entry of its metadata has 100 bytes.
const MOST_FIELDS: usize = 1024;
const MOST_BYTES: u64 = 4096;

/// The type, if it is the one of the packaged recognizer.
pub(super) fn model_type(path: &Path) -> Option<&'static CStr> {
    let mut file = BufReader::with_capacity(512, File::open(path).ok()?);
    let found = metadata(&mut file, b"model_type").ok()?;
    (found == b"zipformer2").then_some(c"zipformer2")
}

/// The last value under this key, as ONNX Runtime takes it, or nothing.
fn metadata(file: &mut (impl BufRead + Seek), key: &[u8]) -> io::Result<Vec<u8>> {
    let mut found = Vec::new();
    for _ in 0..MOST_FIELDS {
        if file.fill_buf()?.is_empty() {
            return Ok(found);
        }
        let tag = number(file)?;
        let size = number(file)?;
        match tag {
            METADATA if size <= MOST_BYTES => {
                let mut entry = vec![0; size as usize];
                file.read_exact(&mut entry)?;
                let (name, value) = pair(&entry)?;
                if name == key {
                    found = value.to_vec();
                }
            }
            METADATA => break,
            _ if tag & 7 == NUMBER => {}
            _ if tag & 7 == TEXT => {
                file.seek_relative(i64::try_from(size).map_err(|_| ErrorKind::InvalidData)?)?;
            }
            _ => break,
        }
    }
    Err(ErrorKind::InvalidData.into())
}

fn pair(mut entry: &[u8]) -> io::Result<(&[u8], &[u8])> {
    let (mut key, mut value): (&[u8], &[u8]) = (&[], &[]);
    while !entry.is_empty() {
        let tag = number(&mut entry)?;
        let size = usize::try_from(number(&mut entry)?).unwrap_or(usize::MAX);
        let (text, rest) = entry
            .split_at_checked(size)
            .ok_or(ErrorKind::UnexpectedEof)?;
        match tag {
            KEY => key = text,
            VALUE => value = text,
            _ => return Err(ErrorKind::InvalidData.into()),
        }
        entry = rest;
    }
    Ok((key, value))
}

/// Seven bits in each byte, the lowest first. The last byte is below 0x80.
fn number(from: &mut impl Read) -> io::Result<u64> {
    let mut number = 0;
    for shift in (0..64).step_by(7) {
        let mut byte = [0];
        from.read_exact(&mut byte)?;
        number |= u64::from(byte[0] & 0x7f) << shift;
        if byte[0] < 0x80 {
            return Ok(number);
        }
    }
    Err(ErrorKind::InvalidData.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn text(field: u8, bytes: &[u8]) -> Vec<u8> {
        let mut out = vec![field << 3 | 2];
        let mut size = bytes.len();
        while size > 0x7f {
            out.push(size as u8 | 0x80);
            size >>= 7;
        }
        out.push(size as u8);
        out.extend(bytes);
        out
    }

    fn entry(key: &str, value: &str) -> Vec<u8> {
        text(
            14,
            &[text(1, key.as_bytes()), text(2, value.as_bytes())].concat(),
        )
    }

    fn read(file: &[u8]) -> io::Result<Vec<u8>> {
        metadata(
            &mut BufReader::with_capacity(16, Cursor::new(file)),
            b"model_type",
        )
    }

    #[test]
    fn the_type_is_found_behind_the_graph_and_the_last_one_counts() {
        // The graph itself holds what looks like an entry.
        let graph = [vec![7; 70_000], entry("model_type", "lstm")].concat();
        let head = [vec![8, 7], text(2, b"pytorch"), text(7, &graph)].concat();
        let file = [
            head.clone(),
            entry("T", "29"),
            entry("model_type", "zipformer2"),
        ]
        .concat();
        assert_eq!(read(&file).unwrap(), b"zipformer2");
        let twice = [
            file.clone(),
            entry("model_type", "conformer"),
            entry("a", "b"),
        ]
        .concat();
        assert_eq!(read(&twice).unwrap(), b"conformer");
        assert_eq!(read(&head).unwrap(), b"");
        // Cut off anywhere it is a fault, nothing, or what stood there in whole.
        for end in 0..file.len() {
            assert!(!matches!(read(&file[..end]), Ok(found) if !found.is_empty()));
        }
    }

    #[test]
    fn an_unexpected_file_tells_nothing() {
        let good = entry("model_type", "zipformer2");
        for bad in [
            vec![0xff; 11],                                      // no number
            [vec![7 << 3 | 2], vec![0xff; 9], vec![1]].concat(), // a length beyond any file
            vec![3 << 3 | 1, 0, 0, 0, 0, 0, 0, 0, 0], // a kind of field that no model has here
            text(14, &text(3, b"x")),
            text(14, &[1 << 3 | 2, 9, b'x']),
            text(14, &[b'x'; 5000]),
            [2 << 3 | 2, 0].repeat(2000),
        ] {
            let file = [good.clone(), bad].concat();
            assert!(read(&file).is_err());
        }
        assert!(model_type(Path::new("no such file")).is_none());
    }
}
