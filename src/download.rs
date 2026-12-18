//! First-use model download.
use anyhow::{Context, Result};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

/// Ensure `dest` exists, downloading `url` to it if not. `progress(done_bytes, total_bytes)` is called
/// while downloading. A partial download never sits at `dest`.
pub fn ensure_file(dest: &Path, url: &str, progress: &dyn Fn(u64, u64)) -> Result<PathBuf> {
    if !dest.exists() {
        let tmp = dest.with_extension("part");
        fetch(url, &tmp, progress)?;
        fs::rename(&tmp, dest)?;
    }
    Ok(dest.to_path_buf())
}

fn fetch(url: &str, dest: &Path, progress: &dyn Fn(u64, u64)) -> Result<()> {
    let mut resp = ureq::get(url).call().with_context(|| format!("GET {url}"))?;
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok()?.parse().ok())
        .unwrap_or(0);
    let mut reader = resp.body_mut().as_reader();
    let mut file = fs::File::create(dest)?;
    let mut buf = vec![0u8; 1 << 16];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        done += n as u64;
        progress(done, total);
    }
    Ok(())
}
