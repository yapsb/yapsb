//! Explicit original maintenance. There is no public unchecked deletion API.
use super::{directory, stream, Backend, BlobStore};
use crate::{
    config::Config,
    domain::{BlobId, MODEL},
    history, repository, sync, verify_domain, SB, SB_FILE,
};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub enum Operation<'a> {
    Review,
    Remove { key: &'a str, backup: &'a Path },
    Apply { plan: &'a str, backup: &'a Path },
}

#[derive(Serialize)]
struct Candidate {
    blob: String,
    size: u64,
}

#[derive(Serialize)]
struct Report {
    library_id: String,
    stored: usize,
    referenced: usize,
    protected: usize,
    missing: Vec<String>,
    candidates: Vec<Candidate>,
    reclaimable_bytes: u64,
    // A report with missing protected objects is diagnostic only.
    plan: Option<String>,
}

fn lock_workspace(root: &Path, exclusive: bool) -> Result<File> {
    directory(root)?;
    let lock = File::open(root)?;
    if exclusive {
        fs2::FileExt::try_lock_exclusive(&lock)?;
    } else {
        fs2::FileExt::try_lock_shared(&lock)?;
    }
    ensure!(repository::has_database(root)?, "no working database");
    Ok(lock)
}

fn working_keys(root: &Path) -> Result<BTreeSet<String>> {
    let sb = SB::open_readonly(root.join(SB_FILE), &MODEL)?;
    sb.verify()?;
    verify_domain(&sb)
}

fn scan(
    root: &Path,
    store: &BlobStore,
    extra: &[PathBuf],
    legacy: &[PathBuf],
    only: Option<&str>,
) -> Result<Report> {
    let cfg = Config::load(root)?;
    let mut protected = working_keys(root)?;
    let referenced = protected.len();
    if let Some(key) = only {
        ensure!(
            !protected.contains(key),
            "original is referenced; inspect refs first"
        );
    }
    let head = repository::cleanup_head(root, &cfg, store)?;
    let snapshot = head.map(|(sha, keys)| {
        protected.extend(keys);
        sha
    });
    protected.extend(history::protected(root, &cfg.library_id, legacy)?);
    for path in extra {
        let peer = Config::load(path)?;
        protected.extend(working_keys(path)?);
        protected.extend(history::protected(path, &peer.library_id, legacy)?);
    }
    if let Some(key) = only {
        ensure!(
            !protected.contains(key),
            "original is referenced by a snapshot or protected workspace"
        );
    }

    let inventory = store.inventory()?;
    let missing: Vec<_> = protected
        .iter()
        .filter(|k| !inventory.contains_key(*k))
        .cloned()
        .collect();
    let mut candidates = Vec::new();
    let mut reclaimable_bytes = 0_u64;
    for (blob, &size) in &inventory {
        if !protected.contains(blob) && only.is_none_or(|key| key == blob) {
            reclaimable_bytes = reclaimable_bytes
                .checked_add(size)
                .context("size overflow")?;
            candidates.push(Candidate {
                blob: blob.clone(),
                size,
            });
        }
    }
    // Bind to the whole inventory and verified scope, not just a count or the
    // user's selection. A new upload or reference cancels an old batch plan.
    let mut hash = Sha256::new();
    let provider = match &store.0 {
        Backend::Remote { config, .. } => Some(sync::digest(config)?),
        Backend::Local(_) => None,
    };
    serde_json::to_writer(
        &mut hash,
        &(
            "yapsb-gc-v1",
            &cfg.library_id,
            cfg.target_id(root)?,
            provider,
            sync::digest(&root.join(SB_FILE))?,
            snapshot,
            extra,
            only,
            &protected,
            &inventory,
        ),
    )?;
    let plan = missing.is_empty().then(|| hex::encode(hash.finalize()));
    Ok(Report {
        library_id: cfg.library_id,
        stored: inventory.len(),
        referenced,
        protected: protected.len(),
        missing,
        candidates,
        reclaimable_bytes,
        plan,
    })
}

fn start_backup(dir: &Path, root: &Path, store: &BlobStore, extra: &[PathBuf]) -> Result<()> {
    ensure!(dir.is_absolute(), "backup directory must be absolute");
    let parent = dir.parent().context("missing backup parent")?;
    directory(parent)?;
    let parent = parent.canonicalize()?;
    ensure!(
        dir == parent.join(dir.file_name().context("invalid backup name")?),
        "expected canonical backup path"
    );
    for workspace in std::iter::once(root).chain(extra.iter().map(PathBuf::as_path)) {
        ensure!(
            !dir.starts_with(workspace.canonicalize()?),
            "backup must be outside workspaces"
        );
    }
    if let Backend::Local(repo) = &store.0 {
        ensure!(
            !dir.starts_with(repo.canonicalize()?),
            "backup must be outside repository"
        );
    }
    fs::DirBuilder::new().mode(0o700).create(dir)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn new_file(path: &Path) -> Result<File> {
    Ok(File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?)
}

fn check_copy(dir: &Path, key: &BlobId, size: u64) -> Result<()> {
    directory(dir)?;
    let copy = dir.join(key.as_str());
    let meta = copy.symlink_metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.len() == size
            && sync::digest(&copy)? == key.digest(),
        "independent backup did not verify"
    );
    Ok(())
}

/// Deletion requires a dedicated, externally quiesced store. Callers must
/// account for other consumers and pending transfers before applying a plan.
pub fn run(root: &Path, op: Operation<'_>, extra: &[PathBuf], legacy: &[PathBuf]) -> Result<Value> {
    let only = if let Operation::Remove { key, .. } = op {
        BlobId::parse(key)?;
        Some(key)
    } else {
        None
    };
    let write = !matches!(op, Operation::Review);
    let _lock = lock_workspace(root, write)?;
    let _peers = extra
        .iter()
        .map(|dir| lock_workspace(dir, false))
        .collect::<Result<Vec<_>>>()?;
    let store = Config::load(root)?.store(root)?;
    // Taking the publication lock can initialize a root. Do not do that in
    // read-only mode, or on a request to remove a nonexistent object.
    let _store_lock = if write {
        if let Backend::Local(repo) = &store.0 {
            ensure!(repo.try_exists()?, "missing repository");
        }
        store.snapshot_lock(root)?
    } else {
        None
    };
    let report = scan(root, &store, extra, legacy, only)?;
    if write {
        ensure!(
            report.missing.is_empty(),
            "missing protected originals; stop cleanup"
        );
    }
    let dir = match op {
        Operation::Review => return Ok(serde_json::to_value(report)?),
        Operation::Remove { backup, .. } => {
            ensure!(report.candidates.len() == 1, "original not found");
            backup
        }
        Operation::Apply { plan, backup } => {
            ensure!(
                Some(plan) == report.plan.as_deref(),
                "gc plan changed; review again"
            );
            backup
        }
    };
    if report.candidates.is_empty() {
        return Ok(json!({"deleted":0,"bytes":0}));
    }
    start_backup(dir, root, &store, extra)?;
    let mut manifest = new_file(&dir.join("manifest.json"))?;
    serde_json::to_writer(&mut manifest, &report)?;
    manifest.sync_all()?;
    // Stage and read back the entire batch before removing the first original.
    for item in &report.candidates {
        let id = BlobId::parse(&item.blob)?;
        let bytes = store.open_verified(id.as_str())?;
        let mut saved = new_file(&dir.join(id.as_str()))?;
        ensure!(
            stream(bytes, &mut saved, Some(item.size))? == id.digest(),
            "copy digest mismatch"
        );
        saved.sync_all()?;
        check_copy(dir, &id, item.size)?;
    }
    let mut progress = new_file(&dir.join("progress.jsonl"))?;
    File::open(dir)?.sync_all()?;
    let fresh = scan(root, &store, extra, legacy, only)?;
    ensure!(
        report.plan == fresh.plan,
        "cleanup inputs changed while backing up"
    );
    for item in &fresh.candidates {
        let id = BlobId::parse(&item.blob)?;
        check_copy(dir, &id, item.size)?;
        writeln!(progress, "{}", json!({"attempt":id}))?;
        progress.sync_all()?;
        store.remove_checked(&id, item.size).context(
            "deletion incomplete or uncertain; inspect progress and backup before further action",
        )?;
        writeln!(progress, "{}", json!({"deleted":id}))?;
        progress.sync_all()?;
    }
    Ok(
        json!({"deleted":report.candidates.len(),"bytes":report.reclaimable_bytes,"plan":report.plan}),
    )
}
