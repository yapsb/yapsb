use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::Path,
};
use tempfile::tempdir;
use yapsb::blobs::{BlobStore, SNAPSHOT_KEY};

fn named(root: &Path) -> BlobStore {
    let config = root.parent().unwrap().join("test.conf");
    fs::write(&config, "[offline]\ntype = local\n").unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
    BlobStore::remote(&format!("offline:{}", root.display()), &config).unwrap()
}

fn exercise(remote: bool) {
    let tmp = tempdir().unwrap();
    let workspace = tmp.path();
    let root = workspace.join("repo");
    let store = if remote {
        fs::create_dir(&root).unwrap();
        named(&root)
    } else {
        BlobStore::local(&root).unwrap()
    };
    let lock = store.snapshot_lock(workspace).unwrap();
    assert_eq!(lock.is_none(), remote);
    if !remote {
        assert!(store.snapshot_lock(workspace).is_err());
    }

    let id = store.put_reader(&b"original"[..], "bin").unwrap();
    let legacy = root.join("yapsb-snapshots-v2");
    fs::create_dir(&legacy).unwrap();
    fs::write(legacy.join("old.zst"), b"legacy").unwrap();
    let src = workspace.join("src");
    let dst = workspace.join("dst");
    let snapshot = root.join(SNAPSHOT_KEY);
    assert!(!store.download_snapshot(&dst).unwrap());
    assert!(!dst.exists());
    fs::write(&src, b"first").unwrap();
    assert!(store.publish_snapshot(&src, true).is_err());
    store.publish_snapshot(&src, false).unwrap();
    assert!(store.download_snapshot(&dst).unwrap());
    assert_eq!(fs::read(&dst).unwrap(), b"first");
    assert_eq!(fs::metadata(&dst).unwrap().permissions().mode() & 0o077, 0);

    // Same size and mtime: rclone must not skip the replacement.
    fs::write(&src, b"later").unwrap();
    let old_time = fs::metadata(&snapshot).unwrap().modified().unwrap();
    fs::File::open(&src)
        .unwrap()
        .set_modified(old_time)
        .unwrap();
    assert!(store.publish_snapshot(&src, false).is_err());
    assert_eq!(fs::read(&snapshot).unwrap(), b"first");
    store.publish_snapshot(&src, true).unwrap();
    assert!(store.download_snapshot(&dst).is_err());
    assert_eq!(fs::read(&dst).unwrap(), b"first");
    let fresh = workspace.join("fresh");
    assert!(store.download_snapshot(&fresh).unwrap());
    assert_eq!(fs::read(fresh).unwrap(), b"later");

    let alias = workspace.join("alias");
    symlink(&root, &alias).unwrap();
    assert!(store.download_snapshot(&alias.join("escaped")).is_err());
    assert!(!root.join("escaped").exists());
    assert!(store
        .publish_snapshot(&alias.join(SNAPSHOT_KEY), true)
        .is_err());

    fs::write(root.join(SNAPSHOT_KEY.to_uppercase()), b"collision").unwrap();
    assert!(store.download_snapshot(&workspace.join("bad")).is_err());
    assert!(store.publish_snapshot(&src, true).is_err());
    assert_eq!(fs::read(snapshot).unwrap(), b"later");
    assert_eq!(fs::read(legacy.join("old.zst")).unwrap(), b"legacy");
    assert_eq!(store.get(&id).unwrap(), b"original");
}

#[test]
fn shared_local_root() {
    exercise(false);
}

#[test]
#[ignore = "requires rclone; temporary named local backend only"]
fn shared_named_root() {
    exercise(true);
}

#[test]
fn lock_checks_workspace_boundaries_before_creation() {
    let tmp = tempdir().unwrap();
    let w = tmp.path().join("work");
    let other = tmp.path().join("other");
    fs::create_dir(&w).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(other.join("config.toml"), b"placeholder").unwrap();
    for bad in [
        w.clone(),
        w.join(".."),
        w.join("../other"),
        w.join("absent/../repo"),
    ] {
        assert!(BlobStore::local(bad).unwrap().snapshot_lock(&w).is_err());
    }
    assert!(!w.join("absent").exists());
    let repo = BlobStore::local(w.join("../other/repo")).unwrap();
    assert!(repo.snapshot_lock(&w).unwrap().is_some());
    let swapped = BlobStore::local(w.join("link/repo")).unwrap();
    symlink(&other, w.join("link")).unwrap();
    assert!(swapped.snapshot_lock(&w).is_err());
    assert!(swapped.download_snapshot(&w.join("dst")).is_err());
}

fn reject_collisions(remote: bool) {
    let tmp = tempdir().unwrap();
    let w = tmp.path();
    let src = w.join("source");
    let dst = w.join("dst");
    fs::write(&src, b"new").unwrap();
    for kind in ["directory", "link", "dangling", "case", "workspace"] {
        let root = w.join(kind);
        fs::create_dir(&root).unwrap();
        let key = root.join(SNAPSHOT_KEY);
        match kind {
            "directory" => fs::create_dir(key).unwrap(),
            "link" => symlink(&src, key).unwrap(),
            "dangling" => symlink(w.join("missing"), key).unwrap(),
            "case" => fs::write(root.join("Library.sb.zst"), b"old").unwrap(),
            _ => fs::write(root.join("library.sb"), b"old").unwrap(),
        }
        let store = if remote {
            named(&root)
        } else {
            BlobStore::local(root).unwrap()
        };
        assert!(store.download_snapshot(&dst).is_err(), "{kind}");
        assert!(!dst.exists());
        assert!(store.publish_snapshot(&src, false).is_err(), "{kind}");
        assert!(store.publish_snapshot(&src, true).is_err(), "{kind}");
        assert_eq!(fs::read(&src).unwrap(), b"new");
    }
}

#[test]
fn local_collisions() {
    reject_collisions(false);
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("repo");
    let store = BlobStore::local(&root).unwrap();
    let id = store.put_reader(&b"original"[..], "bin").unwrap();
    fs::hard_link(root.join(&id[..2]).join(&id), root.join(SNAPSHOT_KEY)).unwrap();
    let src = tmp.path().join("src");
    fs::write(&src, b"new").unwrap();
    assert!(store.publish_snapshot(&src, true).is_err());
    assert!(store.download_snapshot(&tmp.path().join("dst")).is_err());
    assert_eq!(store.get(&id).unwrap(), b"original");
}

#[test]
#[ignore = "requires rclone; temporary named local backend only"]
fn named_collisions_and_failed_inspection() {
    reject_collisions(true);
    let tmp = tempdir().unwrap();
    let w = tmp.path();
    let src = w.join("file");
    fs::write(&src, b"data").unwrap();
    fs::create_dir(w.join("dir")).unwrap();
    symlink(w.join("dir"), w.join("link")).unwrap();
    for name in ["file", "missing", "link"] {
        let store = named(&w.join(name));
        assert!(store.download_snapshot(&w.join("dst")).is_err(), "{name}");
        assert!(store.publish_snapshot(&src, false).is_err(), "{name}");
    }
    assert!(!w.join("dir").join(SNAPSHOT_KEY).exists());
}
