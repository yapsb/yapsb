//! Append-only, receipt-addressed metadata snapshots. The caller locks the source.
use crate::{
    blobs,
    config::{Config, CONFIG_FILE},
    SB_FILE,
};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use stuffbase::Database as SB;

const NS: &str = "yapsb-snapshots-v2";
const MAGIC: &[u8; 8] = b"YAPSB02\n";
const OLD_NS: &str = "yapsb-snapshots-v1";
const UPGRADE: &str =
    "for v1 snapshots, restore with the old version and then upgrade to preserve original mappings";

pub enum Store {
    Local(PathBuf),
    Rclone { remote: String, config: PathBuf },
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Receipt {
    pub library_id: String,
    pub snapshot_sha256: String,
}

fn check_hex(value: &str, length: usize) -> Result<()> {
    ensure!(
        value.len() == length
            && value
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "invalid library ID or snapshot SHA-256"
    );
    Ok(())
}

fn regular(path: &Path) -> Result<u64> {
    let metadata = path.symlink_metadata()?;
    ensure!(metadata.is_file(), "expected regular file, not a symlink");
    Ok(metadata.len())
}

fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)?;
    Ok(())
}

// Never create directories in a library, its originals tree, or a snapshot repository.
fn independent_parent(path: &Path) -> Result<PathBuf> {
    ensure!(path.file_name().is_some(), "expected a new directory name");
    let path = std::path::absolute(path)?;
    let parent = path.parent().context("missing parent")?;
    blobs::directory(parent)?;
    let parent = parent.canonicalize()?;
    for dir in parent.ancestors() {
        for marker in [
            CONFIG_FILE,
            "library-id",
            SB_FILE,
            "library.sqlite",
            NS,
            OLD_NS,
            ".yapkb.lock",
            "yapkb.sqlite.zst",
        ] {
            ensure!(
                !dir.join(marker).try_exists()?,
                "choose a directory outside all libraries and repositories"
            );
        }
    }
    Ok(parent)
}

fn repository(root: &Path, id: &str) -> Result<PathBuf> {
    let mut path = independent_parent(root)?;
    let components = [
        root.file_name().context("expected store name")?,
        NS.as_ref(),
        id.as_ref(),
    ];
    for (index, component) in components.into_iter().enumerate() {
        let next = path.join(component);
        if !next.try_exists()? {
            private_dir(&next)?;
            File::open(&path)?.sync_all()?;
        }
        blobs::directory(&next)?;
        if index == 0 {
            for entry in next.read_dir()? {
                ensure!(
                    entry?.file_name() == NS,
                    "use a dedicated v2 snapshot repository; {UPGRADE}"
                );
            }
        }
        path = next;
    }
    Ok(path)
}

pub(crate) fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hex::encode(hash.finalize()))
}

pub(crate) fn verify(path: &Path) -> Result<()> {
    let sb = SB::open_readonly(path, &crate::domain::MODEL)?;
    sb.verify()?;
    crate::verify_domain(&sb)?;
    Ok(())
}

fn copy_exact(input: impl Read, mut output: impl Write, size: u64) -> Result<()> {
    ensure!(
        io::copy(&mut input.take(size), &mut output)? == size,
        "truncated snapshot component"
    );
    Ok(())
}

/// Caller holds the workspace lock for the whole operation. No mutable HEAD.
pub fn push(workspace: &Path, store: &Store) -> Result<Receipt> {
    let Store::Local(root) = store else {
        anyhow::bail!("rclone is read-only: no portable atomic create-if-absent");
    };
    blobs::directory(workspace)?;
    for marker in ["legacy-keys.jsonl", "library-id"] {
        ensure!(
            matches!(workspace.join(marker).symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound),
            "legacy workspace marker detected; upgrade before publishing"
        );
    }
    let id = Config::load(workspace)?.library_id;
    check_hex(&id, 32)?;
    let src = workspace.join(SB_FILE);
    regular(&src)?;
    let tmp = tempfile::tempdir()?;
    let sb = tmp.path().join(SB_FILE);
    SB::open_readonly(src, &crate::domain::MODEL)?.snapshot(&sb)?;
    verify(&sb)?;
    let sb_size = regular(&sb)?;

    let dir = repository(root, &id)?;
    let mut file = tempfile::NamedTempFile::new_in(&dir)?;
    encode(&sb, &id, sb_size, &mut file)?;
    let sha = digest(file.path())?;
    let mut permissions = file.as_file().metadata()?.permissions();
    permissions.set_readonly(true);
    file.as_file().set_permissions(permissions)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(dir.join(format!("{sha}.zst")))
        .map_err(|e| e.error)
        .context("cannot publish snapshot; never overwrite or retry automatically")?;
    File::open(dir)?.sync_all()?;
    Ok(Receipt {
        library_id: id,
        snapshot_sha256: sha,
    })
}

pub(crate) fn encode(sb: &Path, id: &str, sb_size: u64, output: impl Write) -> Result<()> {
    check_hex(id, 32)?;
    let mut encoder = zstd::Encoder::new(output, 3)?;
    encoder.include_checksum(true)?;
    encoder.write_all(MAGIC)?;
    encoder.write_all(id.as_bytes())?;
    encoder.write_all(&sb_size.to_be_bytes())?;
    copy_exact(File::open(sb)?, &mut encoder, sb_size)?;
    encoder.finish()?;
    Ok(())
}

fn receive(store: &Store, id: &str, sha: &str, target: &Path) -> Result<()> {
    let key = format!("{NS}/{id}/{sha}.zst");
    let mut file = File::create_new(target)?;
    let actual = match store {
        Store::Local(root) => {
            let path = root.join(&key);
            blobs::directory(path.parent().context("missing snapshot directory")?)?;
            regular(&path).with_context(|| format!("cannot open v2 snapshot; {UPGRADE}"))?;
            io::copy(&mut File::open(path)?, &mut file)?;
            digest(target)?
        }
        Store::Rclone { remote, config } => {
            let root = blobs::remote_root(remote)?;
            regular(config)?;
            blobs::read_remote(Some(config), &root, &key, None, file)
                .with_context(|| format!("cannot receive v2 snapshot; {UPGRADE}"))?
        }
    };
    ensure!(actual == sha, "snapshot SHA-256 mismatch");
    Ok(())
}

fn extract(reader: &mut impl Read, path: &Path, size: u64) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    copy_exact(reader, &mut file, size)?;
    file.sync_all()?;
    Ok(())
}

/// A one-time model transition cannot open the prior database with MODEL.
/// Give the explicitly trusted old CLI only a local, pinned v2 archive. Its
/// pull checks the hash, embedded library ID, schema and domain before install.
pub(crate) fn verify_predecessor(cli: &Path, archive: &Path, id: &str, sha: &str) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    use std::process::Command;
    check_hex(id, 32)?;
    check_hex(sha, 64)?;
    let meta = cli.symlink_metadata()?;
    ensure!(
        cli.is_absolute() && meta.is_file() && meta.mode() & 0o022 == 0,
        "expected absolute trusted, non-writable-by-others 0.5 executable"
    );
    let temp = tempfile::tempdir()?;
    let mut command = Command::new(cli);
    command
        .env_clear()
        .current_dir(temp.path())
        .env("TMPDIR", temp.path());
    let version = command.arg("--version").output()?;
    ensure!(
        version.status.success() && version.stdout.starts_with(b"yapsb 0.5."),
        "expected trusted YapSB 0.5 CLI"
    );
    let store = temp.path().join("store");
    let dir = repository(&store, id)?;
    fs::copy(archive, dir.join(format!("{sha}.zst")))?;
    let restored = temp.path().join("recovered");
    let output = Command::new(cli)
        .env_clear()
        .current_dir(temp.path())
        .env("TMPDIR", temp.path())
        .arg("-C")
        .arg(&restored)
        .args(["pull", "--store"])
        .arg(&store)
        .args(["--library-id", id, "--snapshot", sha])
        .output()?;
    ensure!(
        output.status.success(),
        "old CLI rejected the pinned predecessor"
    );
    let receipt: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    ensure!(
        receipt == serde_json::json!({"library_id":id,"snapshot_sha256":sha})
            && Config::load(&restored)?.library_id == id
            && regular(&restored.join(SB_FILE))? > 0,
        "predecessor recovery did not match the receipt"
    );
    Ok(())
}

/// Restore only a pinned snapshot into a new, independent workspace.
pub fn pull(
    destination: &Path,
    store: &Store,
    library_id: &str,
    snapshot: &str,
) -> Result<Receipt> {
    check_hex(library_id, 32)?;
    check_hex(snapshot, 64)?;
    let parent = independent_parent(destination)?;
    ensure!(
        matches!(destination.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound),
        "restore destination must not exist"
    );
    let tmp = tempfile::tempdir_in(&parent)?;
    let stage = tmp.path();
    let archive = stage.join("snapshot.zst");
    receive(store, library_id, snapshot, &archive)?;
    decode(&archive, library_id, &stage.join(SB_FILE))?;
    let config = Config::local(library_id)?;

    // mkdir, not rename: even an empty racing destination must never be replaced.
    private_dir(destination)?;
    fs::hard_link(stage.join(SB_FILE), destination.join(SB_FILE))?;
    config.write_new(destination)?;
    File::open(destination)?.sync_all()?;
    File::open(parent)?.sync_all()?;
    Ok(Receipt {
        library_id: library_id.into(),
        snapshot_sha256: snapshot.into(),
    })
}

pub(crate) fn decode(archive: &Path, library_id: &str, destination: &Path) -> Result<()> {
    unpack(archive, library_id, destination)?;
    verify(destination)
}

/// Check only the v2 envelope. History must also verify the extracted database
/// and domain with the matching model before accepting any references.
pub(crate) fn unpack(archive: &Path, library_id: &str, destination: &Path) -> Result<()> {
    let mut decoder = zstd::Decoder::new(File::open(archive)?)?;
    let mut magic = [0; 8];
    let mut id = [0; 32];
    let mut sb_size = [0; 8];
    decoder.read_exact(&mut magic)?;
    ensure!(&magic != b"YAPSB01\n", "unsupported v1 snapshot; {UPGRADE}");
    ensure!(&magic == MAGIC, "unexpected snapshot format");
    decoder.read_exact(&mut id)?;
    decoder.read_exact(&mut sb_size)?;
    ensure!(
        id == library_id.as_bytes(),
        "unexpected snapshot library ID"
    );
    let bytes = u64::from_be_bytes(sb_size);
    ensure!(
        bytes > 0
            && bytes
                <= fs2::available_space(destination.parent().context("missing target directory")?)?
                    .saturating_sub(64 * 1024 * 1024),
        "invalid snapshot size or insufficient free space"
    );
    extract(&mut decoder, destination, bytes)?;
    ensure!(decoder.read(&mut [0])? == 0, "trailing snapshot data");
    Ok(())
}
