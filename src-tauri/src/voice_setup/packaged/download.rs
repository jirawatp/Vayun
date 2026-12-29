//! Fetch the two published GitHub assets on the existing blocking setup
//! worker. Hold a cache lock across the last check, verification and publication.
mod archive;
mod cache;

use super::{Layout, Progress, ASR, ASR_BYTES, VAD, VAD_BYTES, VARIABLES};
use reqwest::{redirect, retry, Client, StatusCode, Url};
use ring::digest::{Context, SHA256};
use std::{
    fmt::Write as _,
    fs::File,
    io::{Seek, Write},
    time::Duration,
};

const RELEASE: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/";
const BUSY: &str = "The speech models are already downloading.";
const DISK: &str = "Could not write the speech models. Check disk space and permissions.";
pub(super) const UNSAFE: &str = "The speech model cache contains a link or an unexpected file. Check the cache before continuing.";
const NETWORK: &str = "Could not download the speech models from GitHub. Check the connection and try again.";
const MISMATCH: &str = "What GitHub sent is not the expected file, so it was not kept. Try again.";
const CHUNK: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

struct Asset<'a> {
    name: &'static str,
    bytes: u64,
    digest: &'a str,
}

const ASSETS: [Asset<'static>; 2] = [
    Asset {
        name: ASR,
        bytes: ASR_BYTES,
        digest: "bdf2c0f2474d34bf479871b0f298c74a6f6bf15f24a492dc5401aa3041811915",
    },
    Asset {
        name: VAD,
        bytes: VAD_BYTES,
        digest: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
    },
];

fn allowed(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && (url.as_str().starts_with(RELEASE)
            || matches!(
                url.host_str(),
                Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
            ))
}

fn client() -> Result<Client, String> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    rustls::crypto::CryptoProvider::get_default().ok_or(NETWORK)?;
    crate::proxy::honour(Client::builder())
        .https_only(true)
        .referer(false)
        .redirect(redirect::Policy::custom(|attempt| {
            if attempt.previous().len() <= 4 && allowed(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .retry(retry::never())
        .connect_timeout(TIMEOUT)
        .read_timeout(TIMEOUT)
        .timeout(Duration::from_secs(10 * 60))
        .build()
        .map_err(|_| NETWORK.into())
}

async fn fetch(client: &Client, asset: &Asset<'_>, write: &mut Sink<'_>) -> Result<(), String> {
    let suffix = if asset.name == ASR { ".tar.bz2" } else { "" };
    let mut response = client
        .get(format!("{RELEASE}{}{suffix}", asset.name))
        .send()
        .await
        .map_err(|error| {
            let proxy = error
                .url()
                .and_then(crate::proxy::trouble)
                .filter(|_| error.is_connect());
            proxy.unwrap_or(NETWORK)
        })?;
    if response.status() != StatusCode::OK {
        return Err(NETWORK.into());
    }
    if response.content_length().is_some_and(|n| n != asset.bytes) {
        return Err(MISMATCH.into());
    }
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        write(&chunk)?;
    }
    Ok(())
}

type Sink<'a> = dyn FnMut(&[u8]) -> Result<(), String> + 'a;

fn hex(digest: ring::digest::Digest) -> String {
    let mut text = String::with_capacity(64);
    for b in digest.as_ref() {
        write!(text, "{b:02x}").expect("write to string");
    }
    text
}

fn verified(
    asset: &Asset<'_>,
    mut file: File,
    fetch: impl FnOnce(&mut Sink<'_>) -> Result<(), String>,
    mut report: impl FnMut(u64),
) -> Result<File, String> {
    let mut digest = Context::new(&SHA256);
    let mut done = 0;
    fetch(&mut |data| {
        if data.len() as u64 > asset.bytes - done {
            return Err(MISMATCH.into());
        }
        for chunk in data.chunks(CHUNK) {
            file.write_all(chunk).map_err(|_| DISK)?;
            digest.update(chunk);
            done += chunk.len() as u64;
            report(done);
        }
        Ok(())
    })?;
    if done != asset.bytes || hex(digest.finish()) != asset.digest {
        return Err(MISMATCH.into());
    }
    file.rewind().map_err(|_| DISK)?;
    Ok(file)
}

fn install(
    layout: &Layout,
    assets: &[Asset<'_>; 2],
    mut fetch: impl FnMut(&Asset<'_>, &mut Sink<'_>) -> Result<(), String>,
    progress: impl Fn(Progress),
) -> Result<(), String> {
    if let Some(problem) = layout.status().problem {
        return Err(problem);
    }
    let _lock = cache::lock(layout)?;
    let missing = layout.missing();
    let mut total = 0;
    for (i, asset) in assets.iter().enumerate() {
        if missing[i] {
            if layout.overrides[i].is_some() {
                return Err(format!(
                    "{} is set, but there is no speech model at its path.",
                    VARIABLES[i]
                ));
            }
            cache::preflight(layout, asset.name)?;
            total += asset.bytes;
        }
    }
    let (mut before, mut last) = (0, None);
    for (i, asset) in assets.iter().enumerate() {
        if !missing[i] {
            continue;
        }
        // TempDir drops only this attempt's files. Never glob-delete another
        // process's files, user data, existing overrides or an old model.
        let work = tempfile::Builder::new()
            .prefix("fetching-rs-")
            .tempdir_in(layout.folder())
            .map_err(|_| DISK)?;
        let _hold = cache::pin_dir(work.path())?;
        let path = work
            .path()
            .join(if asset.name == ASR { "download" } else { asset.name });
        let file = verified(
            asset,
            cache::new_file(&path)?,
            |write| fetch(asset, write),
            |n| {
                let done = before + n;
                let percent = done * 100 / total;
                if last != Some(percent) {
                    last = Some(percent);
                    progress(Progress { done, total });
                }
            },
        )?;
        if asset.name == ASR {
            archive::unpack(file, work.path())?;
        } else {
            drop(file);
        }
        cache::publish(layout, work.path(), asset.name)?;
        before += asset.bytes;
    }
    Ok(())
}

pub(super) fn run(layout: &Layout, progress: impl Fn(Progress)) -> Result<(), String> {
    let status = layout.status();
    if let Some(problem) = status.problem {
        return Err(problem);
    }
    if status.missing_bytes == 0 {
        return Ok(());
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| NETWORK)?;
    let client = {
        let _entered = rt.enter();
        client()?
    };
    install(
        layout,
        &ASSETS,
        |asset, write| rt.block_on(fetch(&client, asset, write)),
        progress,
    )
}

#[cfg(test)]
mod tests;
