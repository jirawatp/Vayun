use super::*;
use bzip2::{write::BzEncoder, Compression};
use std::{cell::RefCell, fs, io};
use tar::{Builder, EntryType, Header};

fn fixture() -> (tempfile::TempDir, Layout) {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout {
        profile: dir.path().to_owned(),
        overrides: [None, None],
        packages: None,
        #[cfg(feature = "native-runtime")]
        detector_only: false,
    };
    (dir, layout)
}

#[cfg(feature = "native-runtime")]
#[test]
fn a_detector_download_requests_only_the_verified_vad_and_never_touches_asr() {
    let (_root, mut layout) = fixture();
    layout.detector_only = true;
    let asr = layout.folder().join(ASR);
    fs::create_dir_all(&asr).unwrap();
    fs::write(asr.join("tokens.txt"), b"partial").unwrap();
    assert_eq!(layout.status().missing_bytes, VAD_BYTES);
    assert_eq!(layout.status().problem, None);
    let mut requested = Vec::new();
    sample(
        &layout,
        &[],
        |asset, write| {
            requested.push(asset.name.to_string());
            write(b"vad")
        },
        |progress| assert_eq!(progress.total, 3),
    )
    .unwrap();
    assert_eq!(requested, [VAD]);
    assert_eq!(fs::read(asr.join("tokens.txt")).unwrap(), b"partial");
    assert_eq!(fs::read(layout.folder().join(VAD)).unwrap(), b"vad");
    assert_eq!(layout.status().missing_bytes, 0);
    layout.detector_only = false;
    assert!(layout.status().problem.is_some());
}

fn release(extra: Option<EntryType>) -> Vec<u8> {
    let mut tar = Builder::new(BzEncoder::new(Vec::new(), Compression::fast()));
    for file in [
        "tokens.txt",
        "encoder.int8.onnx",
        "decoder.onnx",
        "joiner.onnx",
        "examples/sample.wav",
    ] {
        let mut header = Header::new_gnu();
        header.set_size(4);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, format!("{ASR}/{file}"), &b"data"[..])
            .unwrap();
    }
    if let Some(kind) = extra {
        let mut header = Header::new_gnu();
        header.set_entry_type(kind);
        header.set_link_name("tokens.txt").unwrap();
        header.set_size(0);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, format!("{ASR}/another"), io::empty())
            .unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

fn sample(
    layout: &Layout,
    asr: &[u8],
    serve: impl FnMut(&Asset<'_>, &mut Sink<'_>) -> Result<(), String>,
    progress: impl Fn(Progress),
) -> Result<(), String> {
    let digest = |data| hex(ring::digest::digest(&SHA256, data));
    let assets = [
        Asset {
            name: ASR,
            bytes: asr.len() as u64,
            digest: &digest(asr),
        },
        Asset {
            name: VAD,
            bytes: 3,
            digest: &digest(b"vad"),
        },
    ];
    install(layout, &assets, serve, progress)
}

fn temporary_count(layout: &Layout) -> usize {
    fs::read_dir(layout.folder())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("fetching-rs-"))
        .count()
}

#[test]
fn progress_covers_both_assets_once_per_percent_and_only_missing_assets_are_fetched() {
    let (_root, layout) = fixture();
    let asr = release(None);
    let seen = RefCell::new(Vec::new());
    let mut requested = Vec::new();
    sample(
        &layout,
        &asr,
        |asset, sink| {
            requested.push(asset.name);
            let bytes = if asset.name == ASR { asr.as_slice() } else { b"vad" };
            for chunk in bytes.chunks(1) {
                sink(chunk)?;
            }
            Ok(())
        },
        |progress| seen.borrow_mut().push(progress),
    )
    .unwrap();
    assert_eq!(requested, [ASR, VAD]);
    let seen = seen.into_inner();
    let total = asr.len() as u64 + 3;
    assert_eq!(seen.last(), Some(&Progress { done: total, total }));
    assert!(seen
        .windows(2)
        .all(|p| p[0].done * 100 / total < p[1].done * 100 / total));
    assert_eq!(layout.status().missing_bytes, 0);
    assert_eq!(temporary_count(&layout), 0);
    assert!(!layout.folder().join(ASR).join("examples").exists());
    let vad = layout.folder().join(VAD);
    fs::remove_file(&vad).unwrap();
    sample(
        &layout,
        &asr,
        |asset, sink| {
            assert_eq!(asset.name, VAD);
            sink(b"vad")
        },
        |p| assert_eq!(p, Progress { done: 3, total: 3 }),
    )
    .unwrap();
    assert_eq!(fs::read(vad).unwrap(), b"vad");
    sample(
        &layout,
        &asr,
        |_, _| panic!("unexpected download"),
        |_| panic!("unexpected progress"),
    )
    .unwrap();
}

#[test]
fn one_cache_lock_and_no_override_or_dependency_writes() {
    let (_root, mut layout) = fixture();
    let asr = release(None);
    layout.overrides[1] = Some(layout.profile.join("missing"));
    let run = |layout: &Layout| sample(layout, &asr, |_, _| panic!("no transfer"), |_| {});
    assert!(run(&layout).unwrap_err().contains(VARIABLES[1]));
    assert!(!layout.folder().exists());
    layout.overrides[1] = None;
    layout.packages = Some("missing packages".into());
    assert_eq!(run(&layout).unwrap_err(), "missing packages");
    assert!(!layout.folder().exists());
    layout.packages = None;
    let lock = cache::lock(&layout).unwrap();
    assert_eq!(run(&layout).unwrap_err(), BUSY);
    drop(lock);
    assert!(cache::lock(&layout).is_ok());
}

#[test]
fn cut_long_mismatched_or_interrupted_download_cannot_replace_an_existing_asset() {
    let (_root, layout) = fixture();
    let asr = release(None);
    let dir = layout.folder().join(ASR);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("tokens.txt"), b"existing").unwrap();
    for file in ["encoder.onnx", "decoder.onnx", "joiner.onnx"] {
        fs::write(dir.join(file), b"existing").unwrap();
    }
    for data in [b"va".as_slice(), b"vadx", b"bad"] {
        assert_eq!(
            sample(&layout, &asr, |_, sink| sink(data), |_| {}).unwrap_err(),
            MISMATCH
        );
        assert!(!layout.folder().join(VAD).exists());
        assert_eq!(temporary_count(&layout), 0);
    }
    assert_eq!(
        sample(
            &layout,
            &asr,
            |_, sink| {
                sink(b"v")?;
                Err(NETWORK.into())
            },
            |_| {}
        )
        .unwrap_err(),
        NETWORK
    );
    assert_eq!(temporary_count(&layout), 0);
    assert_eq!(fs::read(dir.join("tokens.txt")).unwrap(), b"existing");
}

#[test]
fn partial_asr_is_preserved_and_a_racing_vad_is_not_overwritten() {
    let (_root, layout) = fixture();
    let asr = release(None);
    let folder = layout.folder();
    let dir = folder.join(ASR);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("mine"), b"partial").unwrap();
    let result = sample(
        &layout,
        &asr,
        |asset, sink| {
            if asset.name == ASR {
                sink(&asr)
            } else {
                fs::write(folder.join(VAD), b"elsewhere").unwrap();
                sink(b"vad")
            }
        },
        |_| {},
    );
    assert!(result.is_err());
    assert_eq!(fs::read(folder.join(VAD)).unwrap(), b"elsewhere");
    assert_eq!(fs::read(dir.join("tokens.txt")).unwrap(), b"data");
    let previous = fs::read_dir(&folder)
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("preserved-"))
        .unwrap();
    assert_eq!(fs::read(previous.path().join("mine")).unwrap(), b"partial");
    assert_eq!(temporary_count(&layout), 0);
}

#[test]
fn symlinks_and_hard_links_are_not_published_even_with_matching_digest() {
    let (_root, layout) = fixture();
    for kind in [EntryType::Symlink, EntryType::Link] {
        let asr = release(Some(kind));
        assert_eq!(
            sample(&layout, &asr, |_, sink| sink(&asr), |_| {}).unwrap_err(),
            MISMATCH
        );
        assert!(!layout.folder().join(ASR).exists());
        assert_eq!(temporary_count(&layout), 0);
    }
}

#[test]
fn download_accepts_only_https_release_origins() {
    for (candidate, allow) in [
        (format!("{RELEASE}{VAD}"), true),
        ("https://release-assets.githubusercontent.com/file".into(), true),
        ("https://objects.githubusercontent.com/file".into(), true),
        (
            "https://release-assets.githubusercontent.com.example.invalid/file".into(),
            false,
        ),
        (
            "https://example.invalid@objects.githubusercontent.com/file".into(),
            false,
        ),
        ("https://objects.githubusercontent.com:9999/file".into(), false),
        ("https://github.com/not-this-release".into(), false),
        ("http://objects.githubusercontent.com/file".into(), false),
    ] {
        assert_eq!(allowed(&Url::parse(&candidate).unwrap()), allow);
    }
}

#[test]
fn a_separate_vad_override_allows_repair_of_the_default_asr_only() {
    let (_root, mut layout) = fixture();
    let partial = layout.folder().join(ASR);
    fs::create_dir_all(&partial).unwrap();
    fs::write(partial.join("mine"), b"old").unwrap();
    let external = layout.profile.join("independent.onnx");
    fs::write(&external, b"keep").unwrap();
    layout.overrides[1] = Some(external.clone());
    let asr = release(None);
    sample(
        &layout,
        &asr,
        |asset, sink| {
            assert_eq!(asset.name, ASR);
            sink(&asr)
        },
        |_| {},
    )
    .unwrap();
    assert_eq!(layout.status().missing_bytes, 0);
    assert_eq!(fs::read(external).unwrap(), b"keep");
    assert!(!layout.folder().join(VAD).exists());
    assert_eq!(fs::read(partial.join("tokens.txt")).unwrap(), b"data");
}

#[test]
fn a_nested_vad_or_invalid_destination_stops_before_the_first_transfer() {
    let (_root, mut layout) = fixture();
    let partial = layout.folder().join(ASR);
    let nested = partial.join("sub");
    fs::create_dir_all(&nested).unwrap();
    let vad = nested.join("private.onnx");
    fs::write(&vad, b"keep").unwrap();
    layout.overrides[1] = Some(partial.join("sub/../sub/private.onnx"));
    let asr = release(None);
    let preflight = |layout: &Layout| sample(layout, &asr, |_, _| panic!("unexpected transfer"), |_| {});
    assert_eq!(preflight(&layout).unwrap_err(), UNSAFE);
    assert_eq!(fs::read(vad).unwrap(), b"keep");
    layout.overrides[1] = None;
    fs::create_dir(layout.folder().join(VAD)).unwrap();
    assert_eq!(preflight(&layout).unwrap_err(), UNSAFE);
    assert_eq!(temporary_count(&layout), 0);
}

#[test]
fn an_override_that_disappears_during_transfer_blocks_publication() {
    let (_root, mut layout) = fixture();
    let partial = layout.folder().join(ASR);
    fs::create_dir_all(&partial).unwrap();
    fs::write(partial.join("mine"), b"old").unwrap();
    let external = layout.profile.join("independent.onnx");
    fs::write(&external, b"sample").unwrap();
    layout.overrides[1] = Some(external.clone());
    let asr = release(None);
    let result = sample(
        &layout,
        &asr,
        |_, sink| {
            fs::remove_file(&external).unwrap();
            sink(&asr)
        },
        |_| {},
    );
    assert_eq!(result.unwrap_err(), UNSAFE);
    assert_eq!(fs::read(partial.join("mine")).unwrap(), b"old");
    assert!(!partial.join("tokens.txt").exists());
    assert_eq!(temporary_count(&layout), 0);
}
