//! Repository maintenance only. Before removal the caller must own the exclusive
//! write window and have verified and backed up the entire removal set.
use super::{
    directory, inspect_directory, rclone, read_remote, snapshot_name, stream, Backend, BlobStore,
    ListingEntry,
};
use crate::domain::BlobId;
use anyhow::{ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, Metadata},
    io,
    os::unix::fs::MetadataExt,
    path::Path,
    process::Stdio,
};

#[derive(Default)]
struct Inventory {
    shards: BTreeSet<String>,
    originals: BTreeMap<String, u64>,
    snapshot: bool,
}

// Do not turn a misspelling, case variant or extra suffix into a second key.
fn resembles_original(name: &str) -> bool {
    name.trim_start()
        .as_bytes()
        .get(..64)
        .is_some_and(|prefix| prefix.iter().all(u8::is_ascii_hexdigit))
}

impl Inventory {
    // A size is available only for regular files (no local hard links).
    fn add(&mut self, path: &str, is_dir: bool, size: Option<u64>) -> Result<()> {
        let (top, tail) = path.split_once('/').unwrap_or((path, ""));
        ensure!(
            !["yapsb-snapshots-v1", "yapsb-snapshots-v2"]
                .iter()
                .any(|n| top.eq_ignore_ascii_case(n)),
            "pinned snapshot archive inside original repository; cannot determine protection scope"
        );
        if snapshot_name(top)? {
            ensure!(
                tail.is_empty() && !self.snapshot && size.is_some(),
                "expected one regular snapshot"
            );
            self.snapshot = true;
            return Ok(());
        }
        let shard = top.trim().trim_end_matches('.');
        if shard.len() != 2 || !shard.bytes().all(|b| b.is_ascii_hexdigit()) {
            ensure!(!resembles_original(top), "unsharded original");
            return Ok(());
        }
        ensure!(
            top == shard && !top.bytes().any(|b| b.is_ascii_uppercase()),
            "noncanonical original shard"
        );
        if tail.is_empty() {
            ensure!(
                is_dir && self.shards.insert(top.to_owned()),
                "expected unique original shard directory"
            );
        } else if resembles_original(tail) {
            let id = BlobId::parse(tail)?;
            ensure!(&id.digest()[..2] == top, "incorrect original shard");
            let size = size.context("expected regular original of known size without links")?;
            ensure!(
                self.originals.insert(tail.to_owned(), size).is_none(),
                "duplicate original"
            );
        }
        Ok(())
    }

    fn local_dir(&mut self, root: &Path, prefix: &str, only: Option<&BlobId>) -> Result<()> {
        let dir = root.join(prefix);
        directory(&dir)?;
        for entry in dir.read_dir()? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().context("invalid repository filename")?;
            if only.is_some_and(|id| {
                !name
                    .trim()
                    .trim_end_matches('.')
                    .eq_ignore_ascii_case(id.as_str())
            }) {
                continue;
            }
            let meta = entry.metadata()?;
            ensure!(!meta.is_symlink(), "unexpected repository symlink");
            self.add(
                &format!("{prefix}{name}"),
                meta.is_dir(),
                (meta.is_file() && meta.nlink() == 1).then_some(meta.len()),
            )?;
        }
        Ok(())
    }

    fn remote_dir(
        &mut self,
        config: &Path,
        root: &str,
        prefix: &str,
        recursive: bool,
    ) -> Result<()> {
        // --links exposes otherwise hidden local-backend symlinks. A literal
        // .rclonelink extension is indistinguishable, so fail closed on both.
        let flags: &[&str] = if recursive {
            &["--recursive", "--links"]
        } else {
            &["--links"]
        };
        let dir = format!("{root}{}", prefix.trim_end_matches('/'));
        let entries: Vec<ListingEntry> =
            serde_json::from_slice(&inspect_directory(config, &dir, flags)?)
                .map_err(|_| anyhow::anyhow!("invalid remote inventory"))?;
        for entry in entries {
            ensure!(
                entry.path.rsplit('/').next() == Some(entry.name.as_str())
                    && (recursive || entry.path == entry.name)
                    && !entry.path.contains('\\')
                    && entry.path.split('/').all(|part| {
                        !matches!(part, "" | "." | "..")
                            && !part
                                .rsplit_once('.')
                                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("rclonelink"))
                    }),
                "ambiguous remote inventory entry"
            );
            self.add(
                &format!("{prefix}{}", entry.path),
                entry.is_dir,
                u64::try_from(entry.size).ok().filter(|_| !entry.is_dir),
            )?;
        }
        Ok(())
    }
}

impl BlobStore {
    /// Exact hash.ext tokens, not digests. A listing does not prove content.
    pub(super) fn inventory(&self) -> Result<BTreeMap<String, u64>> {
        self.inspect_originals(None)
    }

    fn inspect_originals(&self, only: Option<&BlobId>) -> Result<BTreeMap<String, u64>> {
        let mut inventory = Inventory::default();
        let shard = only.map(|id| &id.digest()[..2]);
        match &self.0 {
            Backend::Local(root) => {
                directory(root)?;
                if root.try_exists()? {
                    inventory.local_dir(root, "", None)?;
                    for name in std::mem::take(&mut inventory.shards) {
                        if shard.is_none_or(|s| s == name) {
                            inventory.local_dir(root, &format!("{name}/"), only)?;
                        }
                    }
                }
            }
            Backend::Remote { root, config } => {
                // lsjson can also succeed on a file, returning a one-element array.
                ensure!(!root.contains("//"), "ambiguous remote repository path");
                let stat: ListingEntry = serde_json::from_slice(&inspect_directory(
                    config,
                    root,
                    &["--stat", "--links"],
                )?)
                .map_err(|_| anyhow::anyhow!("invalid remote repository stat"))?;
                let leaf = root.trim_end_matches('/').rsplit(['/', ':']).next();
                ensure!(
                    stat.is_dir
                        && stat.path == stat.name
                        && (stat.name.is_empty() || leaf == Some(stat.name.as_str())),
                    "expected exact repository directory"
                );
                if let Some(name) = shard {
                    inventory.remote_dir(config, root, "", false)?;
                    if inventory.shards.contains(name) {
                        inventory.remote_dir(config, root, &format!("{name}/"), false)?;
                        return Ok(inventory.originals);
                    }
                    // A bucket can omit virtual directories, especially after its
                    // final member disappears. Never infer absence from a failed ls.
                    inventory = Inventory::default();
                }
                inventory.remote_dir(config, root, "", true)?;
            }
        }
        Ok(inventory.originals)
    }

    pub(super) fn remove_checked(&self, id: &BlobId, size: u64) -> Result<()> {
        ensure!(
            self.inspect_originals(Some(id))?.get(id.as_str()) == Some(&size),
            "original missing or size changed"
        );
        match &self.0 {
            Backend::Local(root) => unlink_checked(root, id, size),
            Backend::Remote { root, config } => {
                let path = id.path();
                let digest = read_remote(Some(config), root, &path, Some(size), io::sink())?;
                ensure!(digest == id.digest(), "original SHA-256 mismatch");
                let out = rclone(config)?
                    .args(["deletefile", "--"])
                    .arg(format!("{root}{path}"))
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .output()?;
                ensure!(
                    out.status.success() && out.stdout.is_empty() && out.stderr.is_empty(),
                    "remote removal uncertain; check destination"
                );
                ensure!(
                    !self.inspect_originals(Some(id))?.contains_key(id.as_str()),
                    "remote removal not confirmed"
                );
                Ok(())
            }
        }
    }
}

fn same_inode(a: &Metadata, b: &Metadata) -> bool {
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

fn unlink_checked(root: &Path, id: &BlobId, size: u64) -> Result<()> {
    let shard = root.join(&id.digest()[..2]);
    directory(&shard)?;
    let dir = File::open(&shard)?;
    let path = shard.join(id.as_str());
    let original = path.symlink_metadata()?;
    ensure!(
        original.is_file() && original.nlink() == 1 && original.len() == size,
        "expected regular original without links"
    );
    let file = File::open(&path)?;
    ensure!(same_inode(&original, &file.metadata()?), "original changed");
    ensure!(
        stream(&file, io::sink(), Some(size))? == id.digest(),
        "original SHA-256 mismatch"
    );
    // Hold both descriptors until the namespace change is durable. Like put,
    // this assumes a trusted directory, not hostile concurrent renames.
    directory(&shard)?;
    let current = path.symlink_metadata()?;
    ensure!(
        same_inode(&dir.metadata()?, &shard.symlink_metadata()?)
            && same_inode(&original, &current)
            && current.is_file()
            && current.nlink() == 1
            && current.len() == size,
        "original path changed"
    );
    fs::remove_file(&path)?;
    dir.sync_all()?;
    ensure!(
        matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound),
        "local removal not confirmed"
    );
    Ok(())
}
