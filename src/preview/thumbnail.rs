//! Private, disposable direct-mapped cache. No scans, index or original mirror.
use super::{codec, BlobId, Config, MAX_BYTES};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{DirBuilder, File},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

pub(super) const MAX_OUTPUT: usize = 256 * 1024;
const MAGIC: &[u8] = b"YAPSB-THUMB-1\0";
const HEADER: usize = MAGIC.len() + 64;

pub(super) fn get(root: &Path, config: &Config, key: &BlobId) -> Result<Option<Vec<u8>>> {
    let extension = &key.as_str()[65..];
    ensure!(codec::supported(extension));
    let cache = PathBuf::from(std::env::var_os("YAPSB_THUMBNAIL_CACHE").context("cache disabled")?);
    let meta = cache.symlink_metadata()?;
    ensure!(cache.is_absolute() && cache.canonicalize()? == cache);
    ensure!(meta.is_dir() && meta.mode() & 0o7777 == 0o700);
    let work = root.canonicalize()?;
    ensure!(!cache.starts_with(&work) && !work.starts_with(&cache));
    let scope = config.thumbnail_scope(root, &cache)?;
    let digest = Sha256::digest(format!("jpeg-480-v1\0{scope}\0{}", key.as_str()));
    cached(&cache, &digest.into(), || {
        let Some(bytes) = config.store(root)?.get_limited(key, MAX_BYTES)? else {
            return Ok(None);
        };
        Ok(Some(codec::render(extension, &bytes)?))
    })
}

fn checksum(id: &[u8; 32], jpeg: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(id)
        .chain_update(jpeg)
        .finalize()
        .into()
}

fn valid(jpeg: &[u8]) -> bool {
    jpeg.len() <= MAX_OUTPUT && jpeg.starts_with(b"\xff\xd8\xff") && jpeg.ends_with(b"\xff\xd9")
}

fn lookup(slot: &Path, id: &[u8; 32]) -> Result<Option<Vec<u8>>> {
    let meta = match slot.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    ensure!(meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o077 == 0);
    let mut file = File::open(slot)?;
    let mut header = [0; HEADER];
    file.read_exact(&mut header)?;
    // Only replace files belonging to this cache, even in a misconfigured directory.
    ensure!(header.starts_with(MAGIC));
    if header[MAGIC.len()..HEADER - 32] != *id || meta.len() > (HEADER + MAX_OUTPUT) as u64 {
        return Ok(None);
    }
    let mut jpeg = Vec::new();
    file.take(MAX_OUTPUT as u64 + 1).read_to_end(&mut jpeg)?;
    Ok((valid(&jpeg) && header[HEADER - 32..] == checksum(id, &jpeg)).then_some(jpeg))
}

// Each of 256 private buckets owns 16 bounded slots. The full key in the
// header disambiguates collisions. Lock the directory across miss + generation
// so concurrent socket workers share a single download and atomic publication.
fn cached(
    cache: &Path,
    id: &[u8; 32],
    generate: impl FnOnce() -> Result<Option<Vec<u8>>>,
) -> Result<Option<Vec<u8>>> {
    let bucket = cache.join(format!("thumb-v1-{:02x}", id[0]));
    match DirBuilder::new().mode(0o700).create(&bucket) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        result => result?,
    }
    let meta = bucket.symlink_metadata()?;
    ensure!(
        meta.is_dir() && meta.mode() & 0o7777 == 0o700 && meta.uid() == cache.metadata()?.uid()
    );
    let lock = File::open(&bucket)?;
    fs2::FileExt::lock_exclusive(&lock)?;
    let slot = bucket.join(format!("{:x}.thumb", id[1] >> 4));
    if let Some(hit) = lookup(&slot, id)? {
        return Ok(Some(hit));
    }
    let Some(jpeg) = generate()? else {
        return Ok(None);
    };
    ensure!(valid(&jpeg));
    let mut tmp = tempfile::NamedTempFile::new_in(&bucket)?;
    tmp.write_all(MAGIC)?;
    tmp.write_all(id)?;
    tmp.write_all(&checksum(id, &jpeg))?;
    tmp.write_all(&jpeg)?;
    tmp.persist(&slot)?;
    Ok(Some(jpeg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        thread,
    };

    #[test]
    fn coalesces_workers_and_never_confuses_slot_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let calls = AtomicUsize::new(0);
        let id = [1; 32];
        let jpeg = b"\xff\xd8\xffa\xff\xd9";
        thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let value = cached(dir.path(), &id, || {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(Some(jpeg.to_vec()))
                    })
                    .unwrap()
                    .unwrap();
                    assert_eq!(&value, jpeg);
                });
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let mut other = id;
        other[31] += 1;
        assert!(cached(dir.path(), &other, || Ok(None)).unwrap().is_none());
        assert_eq!(cached(dir.path(), &id, || panic!()).unwrap().unwrap(), jpeg);
        let alternate = b"\xff\xd8\xffb\xff\xd9";
        assert_eq!(
            cached(dir.path(), &other, || Ok(Some(alternate.to_vec())))
                .unwrap()
                .unwrap(),
            alternate
        );
        assert!(cached(dir.path(), &id, || Ok(None)).unwrap().is_none());
    }
}
