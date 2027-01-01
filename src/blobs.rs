//! Content-addressed originals and a single mutable snapshot in the same repository.
pub mod cleanup;
mod inventory;
use crate::domain::BlobId;
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read, Seek, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::NamedTempFile;

pub const SNAPSHOT_KEY: &str = "library.sb.zst";

pub struct BlobStore(Backend);

enum Backend {
    Local(PathBuf),
    Remote { root: String, config: PathBuf },
}

// Trusted private directories; reject links, including dangling links, on every access.
pub(crate) fn directory(path: &Path) -> Result<()> {
    ensure!(!path.as_os_str().is_empty(), "empty original root");
    let mut prefix = PathBuf::new();
    for component in path.components() {
        prefix.push(component);
        match prefix.symlink_metadata() {
            Ok(metadata) => ensure!(metadata.is_dir(), "expected real original directory"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn create_directory(path: &Path) -> Result<()> {
    directory(path)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    Ok(())
}

fn local_file(root: &Path, id: &BlobId) -> Result<File> {
    let path = root.join(id.path());
    directory(path.parent().context("missing shard")?)?;
    ensure!(
        path.symlink_metadata()?.is_file(),
        "expected regular original"
    );
    Ok(File::open(path)?)
}

fn stream(mut input: impl Read, mut output: impl Write, size: Option<u64>) -> Result<String> {
    let mut hash = Sha256::new();
    let mut buf = [0; 64 * 1024];
    let mut count = 0u64;
    loop {
        let n = match input.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        count += n as u64;
        ensure!(size.is_none_or(|s| count <= s), "oversized original");
        hash.update(&buf[..n]);
        output.write_all(&buf[..n])?;
    }
    ensure!(size.is_none_or(|s| count == s), "truncated original");
    Ok(hex::encode(hash.finalize()))
}

impl BlobStore {
    /// Does not create the root until the first write.
    pub fn local(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        directory(&root)?;
        Ok(Self(Backend::Local(root)))
    }

    /// A named remote requires a trusted configuration and an exclusive writer.
    pub fn remote(remote: &str, config: &Path) -> Result<Self> {
        let root = remote_root(remote)?;
        private_config(config)?;
        Ok(Self(Backend::Remote {
            root,
            config: config.to_owned(),
        }))
    }

    /// Hold the returned directory lock across inspection, publication and readback.
    /// Named remotes require an externally guaranteed single writer instead.
    pub fn snapshot_lock(&self, workspace: &Path) -> Result<Option<File>> {
        let Backend::Local(root) = &self.0 else {
            return Ok(None);
        };
        directory(workspace)?;
        let workspace = workspace.canonicalize()?;
        let root = std::path::absolute(root)?;
        directory(&root)?;
        // Resolve existing parents (including ../sibling) before creating anything.
        // Never create a missing component merely to traverse back out of it.
        let mut parent = root.as_path();
        let mut missing = Vec::new();
        while !parent.try_exists()? {
            missing.push(parent.file_name().context("invalid repository path")?);
            parent = parent.parent().context("missing repository parent")?;
        }
        let mut resolved = parent.canonicalize()?;
        for name in missing.into_iter().rev() {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(resolved.join(name))?;
            File::open(&resolved)?.sync_all()?;
            resolved.push(name);
        }
        ensure!(
            !workspace.starts_with(&resolved),
            "repository contains workspace"
        );
        let lock = File::open(&resolved)?;
        fs2::FileExt::try_lock_exclusive(&lock).context("repository is locked")?;
        local_snapshot_size(&resolved)?;
        Ok(Some(lock))
    }

    fn snapshot_size(&self) -> Result<Option<u64>> {
        match &self.0 {
            Backend::Local(root) => local_snapshot_size(root),
            Backend::Remote { root, config } => remote_snapshot_size(config, root),
        }
    }

    /// Create a private destination only for a present snapshot. On error a partial
    /// file may remain; never retry or overwrite it.
    pub fn download_snapshot(&self, dst: &Path) -> Result<bool> {
        let dst = std::path::absolute(dst)?;
        directory(dst.parent().context("missing download parent")?)?;
        let Some(size) = self.snapshot_size()? else {
            return Ok(false);
        };
        let mut out = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dst)?;
        match &self.0 {
            Backend::Local(root) => {
                let n = io::copy(&mut File::open(root.join(SNAPSHOT_KEY))?, &mut out)?;
                ensure!(n == size, "snapshot size changed");
            }
            Backend::Remote { root, config } => {
                cat(config, &format!("{root}{SNAPSHOT_KEY}"), size, &mut out)?;
            }
        }
        out.sync_all()?;
        Ok(true)
    }

    /// The caller checks the old snapshot against its baseline and verifies readback.
    pub fn publish_snapshot(&self, src: &Path, replace: bool) -> Result<()> {
        let src = std::path::absolute(src)?;
        directory(src.parent().context("missing snapshot parent")?)?;
        ensure!(src.symlink_metadata()?.is_file(), "expected snapshot file");
        ensure!(
            self.snapshot_size()?.is_some() == replace,
            "snapshot presence changed"
        );
        match &self.0 {
            Backend::Local(root) => {
                let mut tmp = NamedTempFile::new_in(root)?;
                io::copy(&mut File::open(src)?, &mut tmp)?;
                tmp.as_file().sync_all()?;
                let dst = root.join(SNAPSHOT_KEY);
                if replace {
                    tmp.persist(dst)
                } else {
                    tmp.persist_noclobber(dst)
                }
                .map_err(|e| e.error)?;
                File::open(root)?.sync_all()?;
            }
            Backend::Remote { root, config } => {
                let output = rclone(config)?
                    .args([
                        "copyto",
                        "--no-traverse",
                        "--error-on-no-transfer",
                        if replace {
                            "--ignore-times"
                        } else {
                            "--ignore-existing"
                        },
                        "--",
                    ])
                    .arg(src)
                    .arg(format!("{root}{SNAPSHOT_KEY}"))
                    .stderr(Stdio::piped())
                    .output()?;
                ensure!(
                    output.status.success() && output.stderr.is_empty(),
                    "snapshot publication failed; check destination"
                );
            }
        }
        Ok(())
    }

    pub fn put_reader(&self, input: impl Read, ext: &str) -> Result<String> {
        // Validate the suffix before consuming input or creating any directories.
        BlobId::parse(&format!("{:064}.{ext}", 0))?;
        let mut tmp = match &self.0 {
            Backend::Local(root) => {
                create_directory(root)?;
                NamedTempFile::new_in(root)?
            }
            Backend::Remote { .. } => NamedTempFile::new()?,
        };
        let digest = stream(input, &mut tmp, None)?;
        let id = BlobId::parse(&format!("{digest}.{ext}"))?;
        tmp.as_file().sync_all()?;
        match &self.0 {
            Backend::Local(root) => {
                let shard = root.join(&digest[..2]);
                create_directory(&shard)?;
                match tmp.persist_noclobber(root.join(id.path())) {
                    Ok(_) => (),
                    Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(e) => return Err(e.error.into()),
                }
                File::open(shard)?.sync_all()?;
                File::open(root)?.sync_all()?;
            }
            Backend::Remote { root, config } => {
                let object = format!("{root}{}", id.path());
                if let Some(size) = remote_size(config, &object)? {
                    let actual = cat(config, &object, size, io::sink())?;
                    ensure!(actual == digest, "corrupt existing original");
                    return Ok(id.as_str().to_owned());
                }
                // Do not initiate a transfer unless the staged bytes still match.
                ensure!(
                    stream(tmp.reopen()?, io::sink(), None)? == digest,
                    "staged original changed"
                );
                let status = rclone(config)?
                    .args([
                        "copyto",
                        "--ignore-existing",
                        "--immutable",
                        "--no-traverse",
                        "--",
                    ])
                    .arg(tmp.path())
                    .arg(object)
                    .status()?;
                ensure!(
                    status.success(),
                    "publishing remote object failed; check destination"
                );
            }
        }
        // Also handles an existing local file or a transfer skipped by rclone.
        self.verify(id.as_str())?;
        Ok(id.as_str().to_owned())
    }

    pub fn get(&self, id: &str) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.read_into(id, &mut bytes)?;
        Ok(bytes)
    }

    /// None means the declared size exceeds the limit. Check it before reading
    /// any bytes, then enforce that exact size and digest during the transfer.
    pub fn get_limited(&self, id: &BlobId, limit: u64) -> Result<Option<Vec<u8>>> {
        let mut bytes = Vec::new();
        let actual = match &self.0 {
            Backend::Local(root) => {
                let file = local_file(root, id)?;
                let size = file.metadata()?.len();
                if size > limit {
                    return Ok(None);
                }
                bytes.try_reserve_exact(size.try_into()?)?;
                stream(file, &mut bytes, Some(size))?
            }
            Backend::Remote { root, config } => {
                let object = format!("{root}{}", id.path());
                let size = remote_size(config, &object)?.context("missing remote object")?;
                if size > limit {
                    return Ok(None);
                }
                bytes.try_reserve_exact(size.try_into()?)?;
                cat(config, &object, size, &mut bytes)?
            }
        };
        ensure!(actual == id.digest(), "original SHA-256 mismatch");
        Ok(Some(bytes))
    }

    /// A private snapshot at offset zero. No unverified bytes reach the caller.
    pub fn open_verified(&self, id: &str) -> Result<File> {
        let mut file = tempfile::tempfile()?;
        self.read_into(id, &mut file)?;
        file.rewind()?;
        Ok(file)
    }

    pub fn verify(&self, id: &str) -> Result<()> {
        self.read_into(id, io::sink())
    }

    fn read_into(&self, id: &str, dst: impl Write) -> Result<()> {
        let id = BlobId::parse(id)?;
        let actual = match &self.0 {
            Backend::Local(root) => stream(local_file(root, &id)?, dst, None)?,
            Backend::Remote { root, config } => {
                read_remote(Some(config), root, &id.path(), None, dst)?
            }
        };
        ensure!(actual == id.digest(), "original SHA-256 mismatch");
        Ok(())
    }

    /// Presence only. Do not download bytes or require unrelated objects to be absent.
    pub fn verify_storage(&self, ids: &BTreeSet<String>) -> Result<()> {
        let mut expected = BTreeSet::new();
        for token in ids {
            let id = BlobId::parse(token)?;
            match &self.0 {
                Backend::Local(root) => {
                    local_file(root, &id)?;
                }
                Backend::Remote { .. } => {
                    expected.insert(id.path());
                }
            }
        }
        if let Backend::Remote { root, config } = &self.0 {
            if expected.is_empty() {
                return Ok(());
            }
            let list = rclone(config)?
                .args(["lsf", "--recursive", "--files-only", "--csv", "--", root])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output()?;
            ensure!(
                list.status.success() && list.stderr.is_empty(),
                "cannot list remote objects"
            );
            // One CSV field per record. Canonical keys never need quoting. Skip entire
            // quoted names, including embedded newlines and doubled quote pairs.
            let mut quoted = false;
            let mut found = BTreeSet::new();
            for line in std::str::from_utf8(&list.stdout)?.lines() {
                if quoted || line.starts_with('"') {
                    for _ in line.matches('"') {
                        quoted = !quoted;
                    }
                } else if expected.contains(line) {
                    ensure!(found.insert(line), "duplicate remote object");
                }
            }
            ensure!(!quoted, "invalid remote listing");
            ensure!(found.len() == expected.len(), "missing remote objects");
        }
        Ok(())
    }
}

fn snapshot_name(name: &str) -> Result<bool> {
    for marker in [
        crate::config::CONFIG_FILE,
        crate::SB_FILE,
        "library-id",
        "library.sqlite",
        ".yapkb.lock",
    ] {
        ensure!(
            !name.eq_ignore_ascii_case(marker),
            "repository is a workspace"
        );
    }
    ensure!(
        !name.eq_ignore_ascii_case(SNAPSHOT_KEY) || name == SNAPSHOT_KEY,
        "snapshot name collision"
    );
    Ok(name == SNAPSHOT_KEY)
}

fn local_snapshot_size(root: &Path) -> Result<Option<u64>> {
    directory(root)?;
    if !root.try_exists()? {
        return Ok(None);
    }
    let mut size = None;
    for entry in root.read_dir()? {
        let entry = entry?;
        if snapshot_name(&entry.file_name().to_string_lossy())? {
            let meta = entry.path().symlink_metadata()?;
            ensure!(
                meta.is_file() && meta.nlink() == 1,
                "expected regular snapshot without hard links"
            );
            size = Some(meta.len());
        }
    }
    Ok(size)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ListingEntry {
    name: String,
    path: String,
    is_dir: bool,
    size: i64,
}

fn inspect_directory(config: &Path, root: &str, flags: &[&str]) -> Result<Vec<u8>> {
    let out = rclone(config)?
        .args(["lsjson", "--no-modtime", "--no-mimetype"])
        .args(flags)
        .args(["--", root])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    ensure!(
        out.status.success() && out.stderr.is_empty(),
        "cannot inspect remote directory"
    );
    Ok(out.stdout)
}

fn list_directory(config: &Path, root: &str) -> Result<Vec<ListingEntry>> {
    let entries: Vec<ListingEntry> = serde_json::from_slice(&inspect_directory(config, root, &[])?)
        .map_err(|_| anyhow::anyhow!("invalid remote directory listing"))?;
    for entry in &entries {
        ensure!(
            entry.path == entry.name && !entry.name.is_empty() && !entry.name.contains('/'),
            "invalid remote entry"
        );
    }
    Ok(entries)
}

fn remote_snapshot_size(config: &Path, root: &str) -> Result<Option<u64>> {
    // lsjson on a file can succeed with a one-element listing. Require a real
    // directory first; --links also exposes a symlink root on named local stores.
    let stat: ListingEntry =
        serde_json::from_slice(&inspect_directory(config, root, &["--stat", "--links"])?)
            .map_err(|_| anyhow::anyhow!("invalid repository stat"))?;
    ensure!(stat.is_dir, "expected repository directory");
    let mut size = None;
    for entry in list_directory(config, root)? {
        if snapshot_name(&entry.name)? {
            ensure!(
                !entry.is_dir && size.is_none(),
                "expected one regular snapshot"
            );
            size = Some(u64::try_from(entry.size).context("unknown snapshot size")?);
        }
    }
    Ok(size)
}

pub(crate) fn remote_root(remote: &str) -> Result<String> {
    let (name, prefix) = remote
        .split_once(':')
        .context("expected a named rclone remote")?;
    ensure!(
        !name.is_empty()
            && !name.starts_with('-')
            && name.trim() == name
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || "-_. ".contains(c))
            && !prefix.starts_with("//")
            && !prefix.contains([':', '\\', '?', '#'])
            && !prefix.chars().any(char::is_control)
            && !prefix.split('/').any(|part| matches!(part, "." | "..")),
        "invalid named rclone remote"
    );
    let sep = if prefix.is_empty() || prefix.ends_with('/') {
        ""
    } else {
        "/"
    };
    Ok(format!("{remote}{sep}"))
}

fn private_config(path: &Path) -> Result<()> {
    let parent = path.parent().context("missing rclone config directory")?;
    if !parent.as_os_str().is_empty() {
        directory(parent)?;
    }
    let metadata = path.symlink_metadata()?;
    ensure!(
        metadata.is_file() && matches!(metadata.permissions().mode() & 0o7777, 0o400 | 0o600),
        "expected private rclone configuration"
    );
    Ok(())
}

fn rclone(config: &Path) -> Result<Command> {
    private_config(config)?;
    let mut cmd = Command::new("rclone");
    // No inherited RCLONE_* overrides or ambient provider credentials.
    cmd.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    cmd.arg("--config")
        .arg(config)
        .args([
            "--ask-password=false",
            "--retries=1",
            "--low-level-retries=1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd)
}

// Bucket backends can report a missing key as a virtual directory with Size=-1.
// Listing the immediate parent (including directories) distinguishes that case
// from a real directory. Never use a failed or ambiguous listing as permission
// to upload, or pass a directory to `cat`, which could concatenate its children.
fn listed_object_size(config: &Path, object: &str) -> Result<Option<u64>> {
    let (parent, leaf) = object.rsplit_once('/').context("missing remote parent")?;
    let mut size = None;
    for entry in list_directory(config, parent)? {
        if entry.name.eq_ignore_ascii_case(leaf) {
            ensure!(
                entry.name == leaf && !entry.is_dir && size.is_none(),
                "unexpected remote object"
            );
            size = Some(u64::try_from(entry.size).context("unknown remote object size")?);
        }
    }
    Ok(size)
}

fn remote_size(config: &Path, object: &str) -> Result<Option<u64>> {
    // cat can concatenate a directory. Require an exact regular object first.
    let stat = rclone(config)?
        .args([
            "lsjson",
            "--stat",
            "--no-modtime",
            "--no-mimetype",
            "--",
            object,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    // rclone distinguishes missing directory (3) and missing file (4).
    if matches!(stat.status.code(), Some(3 | 4)) && stat.stdout.is_empty() {
        return Ok(None);
    }
    ensure!(
        stat.status.success() && stat.stderr.is_empty(),
        "cannot inspect remote object"
    );
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Stat {
        name: String,
        size: i64,
        is_dir: bool,
    }
    let info: Stat =
        serde_json::from_slice(&stat.stdout).map_err(|_| anyhow::anyhow!("invalid remote stat"))?;
    let exact = object.rsplit(['/', ':']).next() == Some(info.name.as_str());
    if info.is_dir && info.size == -1 && (info.name.is_empty() || exact) {
        return listed_object_size(config, object);
    }
    ensure!(!info.is_dir && exact, "unexpected remote object");
    Ok(Some(
        u64::try_from(info.size).context("unknown remote object size")?,
    ))
}

pub(crate) fn read_remote(
    config: Option<&Path>,
    root: &str,
    path: &str,
    expected: Option<u64>,
    dst: impl Write,
) -> Result<String> {
    let config = config.context("missing rclone configuration")?;
    let object = format!("{root}{path}");
    let size = remote_size(config, &object)?.context("missing remote object")?;
    ensure!(expected.is_none_or(|n| n == size), "unexpected remote size");
    cat(config, &object, size, dst)
}

fn cat(config: &Path, object: &str, size: u64, dst: impl Write) -> Result<String> {
    // Drain diagnostics independently of the potentially large stdout stream.
    let diagnostics = tempfile::tempfile()?;
    let mut child = rclone(config)?
        .args(["cat", "--", object])
        .stdout(Stdio::piped())
        .stderr(diagnostics.try_clone()?)
        .spawn()?;
    let result = stream(child.stdout.take().expect("piped stdout"), dst, Some(size));
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    ensure!(
        status.success() && diagnostics.metadata()?.len() == 0,
        "reading remote object failed"
    );
    result
}
