//! Single-head repository. All operations are called under the workspace lock.
//! The local copy is authoritative until an explicit, conflict-free pull.
use crate::{
    blobs::{self, BlobStore},
    config::Config,
    domain::MODEL,
    sync, verify_domain, SB, SB_FILE,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

const BASELINE: &str = ".yapsb-baseline.json";
const PENDING: &str = ".yapsb-push-pending.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Baseline {
    library_id: String,
    target: String,
    local_sha256: String,
    snapshot_sha256: String,
}

fn present(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.nlink() == 1,
                "expected a regular file without other links"
            );
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub fn has_database(root: &Path) -> Result<bool> {
    present(&root.join(SB_FILE))
}

fn standalone(root: &Path) -> Result<()> {
    for suffix in ["-journal", "-wal", "-shm"] {
        ensure!(
            !present(&root.join(format!("{SB_FILE}{suffix}")))?,
            "SQLite sidecars present; close writers and verify the workspace first"
        );
    }
    Ok(())
}

fn sync_dir(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}

fn write_state(root: &Path, name: &str, base: &Baseline, replace: bool) -> Result<()> {
    let mut next = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(&mut next, base)?;
    next.write_all(b"\n")?;
    next.as_file().sync_all()?;
    if replace {
        next.persist(root.join(name))
    } else {
        next.persist_noclobber(root.join(name))
    }
    .map_err(|e| e.error)?;
    sync_dir(root)
}

fn baseline(root: &Path, cfg: &Config) -> Result<Option<Baseline>> {
    let path = root.join(BASELINE);
    if !present(&path)? {
        return Ok(None);
    }
    let meta = path.metadata()?;
    ensure!(
        meta.len() <= 4096 && meta.mode() & 0o077 == 0,
        "invalid baseline file"
    );
    let base: Baseline = serde_json::from_reader(File::open(path)?)?;
    ensure!(
        base.library_id == cfg.library_id && base.target == cfg.target_id(root)?,
        "baseline belongs to a different library or repository"
    );
    for digest in [&base.local_sha256, &base.snapshot_sha256] {
        ensure!(
            digest.len() == 64 && digest.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')),
            "invalid baseline hash"
        );
    }
    Ok(Some(base))
}

fn fingerprint(root: &Path) -> Result<Option<String>> {
    standalone(root)?;
    has_database(root)?
        .then(|| sync::digest(&root.join(SB_FILE)))
        .transpose()
}

fn download(store: &BlobStore, path: &Path) -> Result<Option<String>> {
    if store.download_snapshot(path)? {
        Ok(Some(sync::digest(path)?))
    } else {
        Ok(None)
    }
}

fn backup(root: &Path, src: &Path, kind: &str, sha: &str) -> Result<PathBuf> {
    let dir = root.join("backups");
    blobs::directory(&dir)?;
    if !dir.try_exists()? {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        sync_dir(root)?;
    }
    ensure!(
        dir.metadata()?.mode() & 0o077 == 0,
        "expected private backup directory"
    );
    let path = dir.join(format!("{sha}.{kind}"));
    if !present(&path)? {
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        io::copy(&mut File::open(src)?, &mut file)?;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o400))?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&path).map_err(|e| e.error)?;
        sync_dir(&dir)?;
    }
    ensure!(sync::digest(&path)? == sha, "backup verification failed");
    Ok(path)
}

pub fn check(root: &Path, cfg: &Config) -> Result<Value> {
    let local = fingerprint(root)?;
    let base = baseline(root, cfg)?;
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("snapshot");
    let remote = download(&cfg.store(root)?, &path)?;
    if remote.is_some() {
        sync::decode(&path, &cfg.library_id, &tmp.path().join(SB_FILE))?;
    }
    let state = match (&local, &remote, &base) {
        (None, None, _) => "empty",
        (None, Some(_), _) => "local_missing",
        (_, None, None) => "unpublished",
        (_, None, Some(_)) => "remote_missing",
        (_, Some(_), None) => "untracked",
        (Some(l), Some(r), Some(b)) => match (l != &b.local_sha256, r != &b.snapshot_sha256) {
            (false, false) => "clean",
            (true, false) => "local_changed",
            (false, true) => "remote_changed",
            (true, true) => "diverged",
        },
    };
    Ok(
        json!({"state":state,"library_id":cfg.library_id,"local_sha256":local,"snapshot_sha256":remote,
        "pending":present(&root.join(PENDING))?}),
    )
}

fn require_idle(root: &Path) -> Result<()> {
    ensure!(
        !present(&root.join(PENDING))?,
        "previous push outcome pending; inspect status --check and the receipt first"
    );
    Ok(())
}

/// Check the repository head independently of the working copy. A local edit
/// may have removed a reference that still exists in the published snapshot.
pub(crate) fn cleanup_head(
    root: &Path,
    cfg: &Config,
    store: &BlobStore,
) -> Result<Option<(String, std::collections::BTreeSet<String>)>> {
    require_idle(root)?;
    standalone(root)?;
    for marker in ["legacy-keys.jsonl", "library-id"] {
        ensure!(
            !present(&root.join(marker))?,
            "legacy workspace; stop cleanup"
        );
    }
    let base = baseline(root, cfg)?;
    let tmp = tempfile::tempdir()?;
    let archive = tmp.path().join("snapshot");
    let remote = download(store, &archive)?;
    ensure!(
        remote.as_ref() == base.as_ref().map(|b| &b.snapshot_sha256),
        "repository head and baseline differ; refusing cleanup"
    );
    let Some(hash) = remote else { return Ok(None) };
    let path = tmp.path().join(SB_FILE);
    sync::unpack(&archive, &cfg.library_id, &path)?;
    let sb = SB::open_readonly(path, &MODEL)?;
    sb.verify()?;
    Ok(Some((hash, verify_domain(&sb)?)))
}

pub fn push(
    root: &Path,
    cfg: &Config,
    single_writer: bool,
    upgrade_with: Option<&Path>,
) -> Result<Value> {
    require_idle(root)?;
    for name in ["library-id", "legacy-keys.jsonl"] {
        ensure!(
            !present(&root.join(name))?,
            "legacy workspace; upgrade before publishing"
        );
    }
    ensure!(
        cfg.provider() == "local" || single_writer,
        "rclone publication requires --single-writer and exclusive access to the repository"
    );
    let local = fingerprint(root)?.context("no working database; pull first")?;
    let base = baseline(root, cfg)?;
    if upgrade_with.is_some() {
        ensure!(
            single_writer && base.as_ref().is_some_and(|b| b.local_sha256 != local),
            "upgrade requires a changed workspace, a tracked predecessor and exclusive access"
        );
    }
    let store = cfg.store(root)?;
    let _lock = store.snapshot_lock(root)?;
    let tmp = tempfile::tempdir_in(root)?;
    let prev = tmp.path().join("previous");
    let remote = download(&store, &prev)?;
    ensure!(
        remote.as_ref() == base.as_ref().map(|b| &b.snapshot_sha256),
        "repository changed or baseline missing; inspect status --check"
    );
    let src = root.join(SB_FILE);
    let db = SB::open_readonly(&src, &MODEL)?;
    db.verify()?;
    store.verify_storage(&verify_domain(&db)?)?;
    if let Some(sha) = &remote {
        // Even a matching baseline must not authorize overwriting an
        // unreadable snapshot or a snapshot carrying another library ID.
        if let Some(cli) = upgrade_with {
            sync::verify_predecessor(cli, &prev, &cfg.library_id, sha)?;
        } else {
            sync::decode(&prev, &cfg.library_id, &tmp.path().join("previous.sb"))?;
        }
    }
    if let Some(b) = &base {
        if local == b.local_sha256 {
            return Ok(
                json!({"state":"clean","published":false,"snapshot_sha256":b.snapshot_sha256,"library_id":cfg.library_id}),
            );
        }
    }
    let sb = tmp.path().join(SB_FILE);
    db.snapshot(&sb)?;
    sync::verify(&sb)?;
    let archive = tmp.path().join("outgoing");
    let mut output = File::create_new(&archive)?;
    sync::encode(&sb, &cfg.library_id, sb.metadata()?.len(), &mut output)?;
    output.sync_all()?;
    let sha = sync::digest(&archive)?;
    let prior = remote
        .as_ref()
        .map(|hash| backup(root, &prev, "sb.zst", hash))
        .transpose()?;
    ensure!(
        fingerprint(root)?.as_ref() == Some(&local),
        "working database changed during preparation"
    );
    ensure!(
        download(&store, &tmp.path().join("recheck"))? == remote,
        "snapshot changed before publication"
    );
    let next = Baseline {
        library_id: cfg.library_id.clone(),
        target: cfg.target_id(root)?,
        local_sha256: local,
        snapshot_sha256: sha,
    };
    write_state(root, PENDING, &next, false)?;
    store.publish_snapshot(&archive, remote.is_some())?;
    let readback = tmp.path().join("readback");
    ensure!(
        download(&store, &readback)?.as_ref() == Some(&next.snapshot_sha256),
        "published snapshot hash mismatch"
    );
    sync::decode(&readback, &cfg.library_id, &tmp.path().join("roundtrip.sb"))?;
    write_state(root, BASELINE, &next, base.is_some())?;
    fs::remove_file(root.join(PENDING))?;
    sync_dir(root)?;
    Ok(
        json!({"state":"clean","published":true,"library_id":cfg.library_id,"snapshot_sha256":next.snapshot_sha256,"bytes":archive.metadata()?.len(),"backup_file":prior}),
    )
}

pub fn pull(root: &Path, cfg: &Config) -> Result<Value> {
    require_idle(root)?;
    let local = fingerprint(root)?;
    let base = baseline(root, cfg)?;
    if let Some(hash) = &local {
        ensure!(
            base.as_ref().map(|b| &b.local_sha256) == Some(hash),
            "local database modified or untracked; refusing to replace it"
        );
    }
    let tmp = tempfile::tempdir_in(root)?;
    let archive = tmp.path().join("incoming");
    let store = cfg.store(root)?;
    let sha = download(&store, &archive)?.context("no snapshot in configured repository")?;
    if local.is_some() && base.as_ref().is_some_and(|b| b.snapshot_sha256 == sha) {
        return Ok(
            json!({"state":"clean","installed":false,"library_id":cfg.library_id,"snapshot_sha256":sha}),
        );
    }
    let candidate = tmp.path().join(SB_FILE);
    sync::decode(&archive, &cfg.library_id, &candidate)?;
    let next = Baseline {
        library_id: cfg.library_id.clone(),
        target: cfg.target_id(root)?,
        local_sha256: sync::digest(&candidate)?,
        snapshot_sha256: sha,
    };
    let dest = root.join(SB_FILE);
    let mut prior = None;
    if let Some(hash) = &local {
        // A running read service pins its inode. Never leave it on a stale file.
        let lease = File::open(&dest)?;
        fs2::FileExt::try_lock_exclusive(&lease)
            .context("stop the running reader before replacing the database")?;
        prior = Some(backup(root, &dest, "sb", hash)?);
        ensure!(
            fingerprint(root)? == local,
            "working database changed during pull"
        );
        fs::rename(&candidate, &dest)?;
    } else {
        standalone(root)?;
        fs::hard_link(&candidate, &dest)?;
        fs::remove_file(&candidate)?;
    }
    sync_dir(root)?;
    write_state(root, BASELINE, &next, base.is_some())?;
    Ok(
        json!({"state":"clean","installed":true,"library_id":cfg.library_id,"snapshot_sha256":next.snapshot_sha256,"backup_file":prior}),
    )
}
