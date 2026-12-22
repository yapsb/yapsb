use anyhow::Result;
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::tempdir;
use yapsb::blobs::BlobStore;

const SHA: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
fn token(ext: &str) -> String {
    format!("{SHA}.{ext}")
}

fn config(dir: &Path) -> Result<PathBuf> {
    let config = dir.join("mock.conf");
    fs::write(&config, b"[stage]\ntype = local\n")?;
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600))?;
    Ok(config)
}

#[test]
fn immutable_even_under_concurrent_put() -> Result<()> {
    let root = tempdir()?;
    let store = BlobStore::local(root.path())?;
    let id = token("txt");
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| assert_eq!(store.put_reader(&b"abc"[..], "txt").unwrap(), id));
        }
    });
    let path = root.path().join("ba").join(&id);
    assert_eq!(fs::read(&path)?, b"abc");
    assert_eq!(store.get(&id)?, b"abc");
    assert_eq!(store.get(&store.put_reader(io::empty(), "bin")?)?, b"");
    fs::write(&path, b"bad")?;
    store.verify_storage(&[id.clone()].into())?;
    assert!(store.verify(&id).is_err());
    assert!(store.open_verified(&id).is_err());
    assert!(store.put_reader(&b"abc"[..], "txt").is_err());
    assert_eq!(fs::read(path)?, b"bad");
    Ok(())
}

#[test]
fn only_exact_keys_and_no_implicit_creation() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path().join("new");
    let store = BlobStore::local(&root)?;
    for ext in ["", "../ba", "TXT", ".txt", "a.b", "β", &"a".repeat(191)] {
        assert!(store.put_reader(&b"abc"[..], ext).is_err());
    }
    assert!(store.get(&token("txt")).is_err());
    assert!(store.verify_storage(&[token("txt")].into()).is_err());
    assert!(!root.exists());
    let txt = store.put_reader(&b"abc"[..], "txt")?;
    assert_eq!(txt, token("txt"));
    for id in [SHA, &token("md"), &txt.to_uppercase(), &format!("ba/{txt}")] {
        assert!(store.get(id).is_err());
        assert!(store.verify_storage(&[id.to_owned()].into()).is_err());
    }
    let md = store.put_reader(&b"abc"[..], "md")?;
    assert_eq!(md, token("md"));
    store.verify_storage(&[txt.clone(), md.clone()].into())?;
    fs::write(root.join("ba").join(&md), b"wrong")?;
    assert!(store.get(&md).is_err());
    store.verify(&txt)?;
    Ok(())
}

#[test]
fn failed_input_publishes_nothing() -> Result<()> {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("input interrupted"))
        }
    }
    let dir = tempdir()?;
    let store = BlobStore::local(dir.path())?;
    assert!(store
        .put_reader(b"abcd".as_slice().chain(Broken), "bin")
        .is_err());
    assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}

#[test]
fn large_stream_verified_before_release() -> Result<()> {
    let root = tempdir()?;
    let store = BlobStore::local(root.path())?;
    let len = 2_000_001;
    let id = store.put_reader(io::repeat(7).take(len), "bin")?;
    store.verify(&id)?;
    let mut file = store.open_verified(&id)?;
    fs::write(root.path().join(&id[..2]).join(&id), b"corrupt")?;
    assert_eq!(io::copy(&mut file, &mut io::sink())?, len);
    assert!(store.open_verified(&id).is_err());
    Ok(())
}

#[test]
fn reject_links_at_root_shard_or_leaf() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    symlink(root, root.join("link"))?;
    assert!(BlobStore::local(root.join("link/sub")).is_err());
    let store = BlobStore::local(root)?;
    symlink(root.join("missing"), root.join("ba"))?;
    assert!(store.put_reader(&b"abc"[..], "txt").is_err());
    assert!(!root.join("missing").exists());
    let other = root.join("other");
    fs::create_dir_all(other.join("ba"))?;
    fs::write(root.join("abc"), b"abc")?;
    symlink(root.join("abc"), other.join("ba").join(token("txt")))?;
    let store = BlobStore::local(other)?;
    assert!(store.get(&token("txt")).is_err());
    assert!(store.put_reader(&b"abc"[..], "txt").is_err());
    Ok(())
}

#[test]
fn remote_is_explicit_named_and_private() -> Result<()> {
    let dir = tempdir()?;
    let config = config(dir.path())?;
    for remote in [
        "-bad:",
        ":local:",
        "x://test",
        "local/path",
        "x:a/../b",
        "x:b:c",
        "x:a\\b",
        "x:\n",
        "x,a=b:path",
        "x:a?sig=secret",
    ] {
        assert!(BlobStore::remote(remote, &config).is_err());
    }
    let link = dir.path().join("link");
    symlink(&config, &link)?;
    assert!(BlobStore::remote("stage:demo", &link).is_err());
    assert!(BlobStore::remote("stage:demo", &dir.path().join("missing")).is_err());
    let store = BlobStore::remote("stage:demo", &config)?;
    fs::set_permissions(&config, fs::Permissions::from_mode(0o644))?;
    assert!(BlobStore::remote("stage:demo", &config).is_err());
    assert!(store.verify(&token("txt")).is_err());
    Ok(())
}

#[test]
#[ignore = "requires rclone executable; uses only an isolated temporary local provider"]
fn offline_rclone_local_provider() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path().join("mock originals");
    let config = config(dir.path())?;
    let store = BlobStore::remote(&format!("stage:{}", root.display()), &config)?;
    let id = token("txt");
    assert!(store.get(&id).is_err());
    assert!(!root.exists());
    for _ in 0..2 {
        assert_eq!(store.put_reader(&b"abc"[..], "txt")?, id);
    }
    assert_eq!(store.get(&id)?, b"abc");
    let mut bytes = Vec::new();
    store.open_verified(&id)?.read_to_end(&mut bytes)?;
    assert_eq!(bytes, b"abc");
    let md = token("md");
    let both = [id.clone(), md.clone()].into();
    assert!(store.verify_storage(&both).is_err());
    assert_eq!(store.put_reader(&b"abc"[..], "md")?, md);
    let path = root.join("ba").join(&id);
    fs::write(&path, b"bad")?;
    store.verify_storage(&both)?;
    assert!(store.get(&id).is_err());
    assert!(store.put_reader(&b"abc"[..], "txt").is_err());
    assert_eq!(fs::read(path)?, b"bad");
    store.verify(&md)?;
    let leaf = root.join("ba").join(token("dir"));
    fs::create_dir(&leaf)?;
    fs::write(leaf.join("part"), b"abc")?;
    assert!(store.get(&token("dir")).is_err());
    assert!(store.put_reader(&b"abc"[..], "dir").is_err());
    Ok(())
}

// Use a child test process so the fake rclone never affects other tests.
#[test]
fn remote_failure_stops_and_redacts() -> Result<()> {
    if let Some(dir) = std::env::var_os("YAPSB_BLOB_MOCK_DIR") {
        let dir = PathBuf::from(dir);
        let store = BlobStore::remote("stage:mock", &dir.join("mock.conf"))?;
        let error = store.put_reader(&b"abc"[..], "txt").unwrap_err();
        assert!(!format!("{error:#}").contains("private-marker"));
        // The mock includes a duplicate key and another key only inside a quoted name.
        store.verify_storage(&[token("txt"), token("md")].into())?;
        for ext in ["dup", "missing"] {
            assert!(store.verify_storage(&[token(ext)].into()).is_err());
        }
        return Ok(());
    }
    let dir = tempdir()?;
    let root = dir.path();
    config(root)?;
    let script = root.join("rclone");
    for (stat, upload, expected) in [
        (5, 0, "stat\n"),
        (3, 1, "stat\ncopy\n"),
        (4, 0, "stat\ncopy\nstat\ncat\n"),
    ] {
        fs::write(
            &script,
            format!(
                r#"#!/bin/sh
[ -z "$RCLONE_CONFIG_STAGE_TYPE" ] || exit 1
case "$*" in
  *lsjson*)
    if [ ! -f calls ]; then echo stat >>calls; echo private-marker >&2; exit {stat}; fi
    echo stat >>calls
    echo '{{"Name":"{SHA}.txt","Size":3,"IsDir":false}}' ;;
  *copyto*--ignore-existing*--immutable*) echo copy >>calls; echo private-marker >&2; exit {upload} ;;
  *cat*) echo cat >>calls; printf bad ;;
  *lsf*--recursive*--files-only*--csv*)
    echo list >>calls
    printf 'ba/{SHA}.txt\nba/{SHA}.md\nba/{SHA}.dup\nba/{SHA}.dup\n"other\nba/{SHA}.missing\nfile"\n' ;;
  *) echo unexpected >>calls; exit 1 ;;
esac
"#
            ),
        )?;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
        let work = tempdir()?;
        let status = Command::new(std::env::current_exe()?)
            .current_dir(work.path())
            .env_clear()
            .env("YAPSB_BLOB_MOCK_DIR", root)
            .env("PATH", root)
            .env("TMPDIR", work.path())
            .env("RCLONE_CONFIG_STAGE_TYPE", "mock")
            .args(["--exact", "remote_failure_stops_and_redacts"])
            .status()?;
        assert!(status.success());
        assert_eq!(
            fs::read_to_string(work.path().join("calls"))?,
            format!("{expected}list\nlist\nlist\n")
        );
        assert_eq!(fs::read_dir(work.path())?.count(), 1);
    }
    Ok(())
}
