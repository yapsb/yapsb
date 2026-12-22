use anyhow::Result;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use stuffbase::Database as SB;
use yapsb::{
    config::{Config, CONFIG_FILE},
    domain::{File, MODEL},
    sync::{pull, push, Receipt, Store},
    SB_FILE,
};

const ID: &str = "1234567890abcdef1234567890abcdef";
const OTHER: &str = "00000000000000000000000000000000";
const SENTINEL: &[u8] = b"never-include-original-cue";

fn library(root: &Path) -> Result<PathBuf> {
    let src = root.join("stage");
    fs::create_dir_all(src.join("blobs"))?;
    Config::local(ID)?.write_new(&src)?;
    fs::write(src.join("blobs/cue.txt"), SENTINEL)?;
    SB::create(src.join(SB_FILE), &MODEL)?;
    Ok(src)
}

fn object(repo: &Path, receipt: &Receipt) -> PathBuf {
    repo.join("yapsb-snapshots-v2")
        .join(&receipt.library_id)
        .join(format!("{}.zst", receipt.snapshot_sha256))
}

#[test]
fn immutable_history_roundtrips_identity_and_tokens_but_not_config_or_originals() -> Result<()> {
    let lab = tempfile::tempdir()?;
    let src = library(lab.path())?;
    let repo = lab.path().join("repo");
    let store = Store::Local(repo.clone());
    let config = src.join(CONFIG_FILE);
    let defaults = fs::read_to_string(&config)?;
    let private = "private-config-cue";
    // The publisher's originals provider need not be available for a snapshot.
    fs::write(
        &config,
        format!(
            r#"library_id = "{ID}"
name = "{private}"
[storage]
provider = "rclone"
remote = "demo-stage:private-archive"
rclone_config = "missing-private-provider.conf"
"#
        ),
    )?;
    assert_eq!(Config::load(&src)?.provider(), "rclone");
    let initial = push(&src, &store)?;
    let path = object(&repo, &initial);
    let bytes = fs::read(&path)?;
    assert_eq!(initial.library_id, ID);
    assert_eq!(initial.snapshot_sha256, hex::encode(Sha256::digest(&bytes)));
    assert!(path.metadata()?.permissions().readonly());
    let raw = zstd::decode_all(bytes.as_slice())?;
    assert_eq!(&raw[..8], b"YAPSB02\n");
    assert_eq!(&raw[8..40], ID.as_bytes());
    assert_eq!(
        u64::from_be_bytes(raw[40..48].try_into()?),
        (raw.len() - 48) as u64
    );
    for cue in [private, "private-archive", "missing-private-provider.conf"] {
        assert!(!raw.windows(cue.len()).any(|w| w == cue.as_bytes()));
    }
    assert!(!raw.windows(SENTINEL.len()).any(|w| w == SENTINEL));
    assert!(push(&src, &store).is_err());

    let token = format!("{}.txt", hex::encode(Sha256::digest(SENTINEL)));
    let file: File = serde_json::from_value(serde_json::json!({"blob": token}))?;
    let row = SB::open(src.join(SB_FILE), &MODEL)?.insert(&file)?;
    let second = push(&src, &store)?;
    assert_ne!(initial, second);
    assert_eq!(fs::read(&path)?, bytes);
    for (name, expected) in [("initial", &initial), ("second", &second)] {
        let dst = lab.path().join(name);
        assert_eq!(
            &pull(&dst, &store, ID, &expected.snapshot_sha256)?,
            expected
        );
        assert_eq!(dst.read_dir()?.count(), 2);
        assert_eq!(Config::load(&dst)?.library_id, ID);
        assert_eq!(Config::load(&dst)?.provider(), "local");
        assert_eq!(fs::read_to_string(dst.join(CONFIG_FILE))?, defaults);
        assert!(!dst.join("blobs").exists());
        let sb = SB::open_readonly(dst.join(SB_FILE), &MODEL)?;
        sb.verify()?;
        if expected == &second {
            assert_eq!(sb.get(row)?["data"]["blob"], token);
        } else {
            assert!(sb.get(row).is_err());
        }
        assert!(pull(&dst, &store, ID, &second.snapshot_sha256).is_err());
    }
    Ok(())
}

#[test]
fn racing_publishers_and_restorers_each_have_one_winner() -> Result<()> {
    let lab = tempfile::tempdir()?;
    let src = library(lab.path())?;
    let store = Store::Local(lab.path().join("repo"));
    let dst = lab.path().join("restored");
    let race = |op: &(dyn Fn() -> Result<Receipt> + Sync)| {
        std::thread::scope(|scope| {
            let a = scope.spawn(op);
            let b = scope.spawn(op);
            let mut successes = [a.join().unwrap(), b.join().unwrap()].into_iter().flatten();
            let only = successes.next().expect("expected one success");
            assert!(successes.next().is_none());
            only
        })
    };
    let receipt = race(&|| push(&src, &store));
    assert_eq!(
        race(&|| pull(&dst, &store, ID, &receipt.snapshot_sha256)),
        receipt
    );
    SB::open_readonly(dst.join(SB_FILE), &MODEL)?.verify()?;
    Ok(())
}

#[test]
fn reject_wrong_identity_hash_and_payload_before_exposing_workspace() -> Result<()> {
    let lab = tempfile::tempdir()?;
    let src = library(lab.path())?;
    let repo = lab.path().join("repo");
    let store = Store::Local(repo.clone());
    let receipt = push(&src, &store)?;
    let path = object(&repo, &receipt);
    let object_dir = path.parent().unwrap();
    let name = path.file_name().unwrap();
    let dst = lab.path().join("restored");
    let other = object_dir.with_file_name(OTHER);
    fs::create_dir(&other)?;
    fs::copy(&path, other.join(name))?;
    assert!(pull(&dst, &store, OTHER, &receipt.snapshot_sha256).is_err());
    assert!(pull(&dst, &store, ID, "../unsafe").is_err());
    let bad = "0".repeat(64);
    fs::copy(&path, object_dir.join(format!("{bad}.zst")))?;
    assert!(pull(&dst, &store, ID, &bad)
        .unwrap_err()
        .to_string()
        .contains("SHA-256 mismatch"));
    // Correct checksums alone cannot authorize invalid database bytes or trailing data.
    let raw = zstd::decode_all(fs::File::open(&path)?)?;
    let mut invalid_db = raw.clone();
    invalid_db[48..].fill(0);
    let mut trailing = raw.clone();
    trailing.push(1);
    for broken in [invalid_db, trailing, raw[..raw.len() - 1].to_vec()] {
        let data = zstd::encode_all(broken.as_slice(), 3)?;
        let hash = hex::encode(Sha256::digest(&data));
        fs::write(object_dir.join(format!("{hash}.zst")), data)?;
        assert!(pull(&dst, &store, ID, &hash).is_err());
    }
    assert!(!dst.exists());
    Ok(())
}

#[test]
fn v1_repository_and_relabelled_v1_object_require_explicit_upgrade() -> Result<()> {
    let lab = tempfile::tempdir()?;
    let src = library(lab.path())?;
    let repo = lab.path().join("repo");
    let store = Store::Local(repo.clone());
    let dst = lab.path().join("restored");
    let db = fs::read(src.join(SB_FILE))?;
    let mut v1 = b"YAPSB01\n".to_vec();
    v1.extend(ID.as_bytes());
    v1.extend((db.len() as u64).to_be_bytes());
    v1.extend((SENTINEL.len() as u64).to_be_bytes());
    v1.extend(db);
    v1.extend(SENTINEL);
    let bytes = zstd::encode_all(v1.as_slice(), 3)?;
    let sha = hex::encode(Sha256::digest(&bytes));
    for namespace in ["yapsb-snapshots-v1", "yapsb-snapshots-v2"] {
        let dir = repo.join(namespace).join(ID);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(format!("{sha}.zst")), &bytes)?;
        let err = pull(&dst, &store, ID, &sha).unwrap_err().to_string();
        assert!(
            err.contains("restore with the old version and then upgrade"),
            "{err}"
        );
        assert!(!dst.exists());
        assert!(push(&src, &store).is_err());
    }
    Ok(())
}

#[test]
fn refuse_overlaps_existing_directories_and_invalid_sidecars() -> Result<()> {
    let lab = tempfile::tempdir()?;
    let src = library(lab.path())?;
    let repo = lab.path().join("repo");
    let store = Store::Local(repo.clone());
    let receipt = push(&src, &store)?;
    let empty = lab.path().join("empty");
    fs::create_dir(&empty)?;
    for dst in [&empty, &src, &src.join("blobs/new"), &repo.join("new")] {
        assert!(pull(dst, &store, ID, &receipt.snapshot_sha256).is_err());
    }
    assert_eq!(empty.read_dir()?.count(), 0);
    assert!(push(&src, &Store::Local(src.join("blobs/new"))).is_err());
    assert!(!src.join("blobs/new").exists());
    fs::write(empty.join("yapkb.sqlite.zst"), SENTINEL)?;
    assert!(push(&src, &Store::Local(empty.clone())).is_err());
    assert_eq!(fs::read(empty.join("yapkb.sqlite.zst"))?, SENTINEL);
    let fresh = lab.path().join("fresh");
    let new = Store::Local(fresh.clone());
    fs::write(src.join("legacy-keys.jsonl"), SENTINEL)?;
    assert!(push(&src, &new)
        .unwrap_err()
        .to_string()
        .contains("upgrade"));
    let other = tempfile::tempdir()?;
    let invalid = library(other.path())?;
    fs::write(invalid.join(CONFIG_FILE), "invalid")?;
    assert!(push(&invalid, &new).is_err());
    assert!(!fresh.exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn refuse_symlinked_store_source_and_destination() -> Result<()> {
    use std::os::unix::fs::symlink;
    let lab = tempfile::tempdir()?;
    let src = library(lab.path())?;
    let repo = lab.path().join("repo");
    let store = Store::Local(repo.clone());
    let receipt = push(&src, &store)?;
    let alias = lab.path().join("alias");
    symlink(&repo, &alias)?;
    let via_link = Store::Local(alias);
    assert!(pull(
        &lab.path().join("new"),
        &via_link,
        ID,
        &receipt.snapshot_sha256
    )
    .is_err());
    let dangling = lab.path().join("dangling");
    symlink(lab.path().join("absent"), &dangling)?;
    assert!(pull(&dangling, &store, ID, &receipt.snapshot_sha256).is_err());
    symlink(&dangling, src.join("legacy-keys.jsonl"))?;
    assert!(push(&src, &Store::Local(lab.path().join("fresh"))).is_err());
    Ok(())
}

#[test]
#[ignore = "requires rclone; synthetic local backend only"]
fn named_local_backend_is_read_only() -> Result<()> {
    let lab = tempfile::tempdir()?;
    let src = library(lab.path())?;
    let repo = lab.path().join("repo");
    let receipt = push(&src, &Store::Local(repo.clone()))?;
    let config = tempfile::NamedTempFile::new_in(lab.path())?.into_temp_path();
    fs::write(&config, "[demo-stage]\ntype = local\n")?;
    let named = Store::Rclone {
        remote: format!("demo-stage:{}", repo.display()),
        config: config.to_path_buf(),
    };
    assert!(push(&src, &named).is_err());
    assert_eq!(
        pull(
            &lab.path().join("restored"),
            &named,
            ID,
            &receipt.snapshot_sha256
        )?,
        receipt
    );
    Ok(())
}
