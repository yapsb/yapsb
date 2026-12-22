//! CLI contracts using only disposable homes, synthetic data and local storage.
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

struct Workspace(PathBuf);

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Workspace {
    fn command(&self, args: &[&str]) -> Command {
        let home = self.0.parent().unwrap();
        assert!(home.is_absolute());
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_yapsb"));
        cmd.env_clear()
            .env("HOME", home)
            .env("TMPDIR", home)
            .env("PATH", std::env::var_os("PATH").unwrap())
            .current_dir(home);
        if self.0 != home.join(".yapsb") {
            cmd.arg("-C").arg(&self.0);
        }
        cmd.args(args);
        cmd
    }

    fn input(&self, args: &[&str], input: &str) -> Value {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn ok(&self, args: &[&str]) -> Value {
        self.input(args, "")
    }

    fn reject(&self, args: &[&str]) {
        let out = self.command(args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}: {out:?}");
    }

    fn state(&self, expected: &str) {
        let status = self.ok(&["status", "--check"]);
        assert_eq!(status["state"], expected, "{status}");
    }

    fn serve(&self) -> Option<Server> {
        let mut child = self
            .command(&["serve", "--port", "0"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut server = Server(child);
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(BufReader::new(stdout).lines().next().transpose());
        });
        if let Some(addr) = rx.recv_timeout(Duration::from_secs(15)).unwrap().unwrap() {
            assert!(addr.starts_with("http://127.0.0.1:"), "{addr}");
            Some(server)
        } else {
            assert_eq!(server.0.wait().unwrap().code(), Some(1));
            None
        }
    }

    fn add(&self, name: &str) {
        let row = json!({"type":"Identity", "data":{"name":name}});
        self.input(&["local", "-"], &row.to_string());
    }

    fn put_file(&self, repo: &Path) -> PathBuf {
        let token = self.input(&["put", "-", "--ext", "txt"], "abc");
        let key = repo.join("ba").join(token.as_str().unwrap());
        assert_eq!(fs::read(&key).unwrap(), b"abc");
        let row = json!({"type":"File", "data":{"blob":token}});
        self.input(&["local", "-"], &row.to_string());
        key
    }

    fn config(&self) -> PathBuf {
        self.0.join("config.toml")
    }

    fn db(&self) -> PathBuf {
        self.0.join("library.sb")
    }

    fn peer(&self, name: &str) -> Workspace {
        let peer = Workspace(self.0.with_file_name(name));
        fs::create_dir(&peer.0).unwrap();
        fs::set_permissions(&peer.0, fs::Permissions::from_mode(0o700)).unwrap();
        fs::copy(self.config(), peer.config()).unwrap();
        peer
    }
}

#[test]
fn default_home_and_explicit_workspace_are_independent() {
    let home = tempfile::tempdir().unwrap();
    let default = Workspace(home.path().join(".yapsb"));
    let other = Workspace(home.path().join("other"));
    let id = default.ok(&["init"])["library_id"].clone();
    assert!(default.db().is_file());
    assert_eq!(default.0.read_dir().unwrap().count(), 2);
    let cfg: Value = toml::from_str(&fs::read_to_string(default.config()).unwrap()).unwrap();
    assert_eq!(cfg["storage"], json!({"provider":"local", "path":"repo"}));
    assert_eq!(cfg["library_id"], id);
    default.state("unpublished");
    assert_ne!(other.ok(&["init"])["library_id"], id);
    default.add("stage");
    assert_eq!(other.ok(&["status"])["entities"], 0);
    assert_eq!(default.ok(&["status"])["entities"], 1);
    default.ok(&["push"]);
    default.state("clean");
    assert!(default.0.join("repo/library.sb.zst").is_file());
    assert!(!other.0.join("repo/library.sb.zst").exists());
    fs::remove_file(default.0.join("repo/library.sb.zst")).unwrap();
    default.state("remote_missing");
    default.reject(&["push"]);
    default.reject(&["pull"]);
    assert!(!default.0.join("repo/library.sb.zst").exists());
}

#[test]
fn missing_or_invalid_snapshot_never_initializes_a_library() {
    let home = tempfile::tempdir().unwrap();
    let w = Workspace(home.path().join("stage"));
    w.ok(&["init"]);
    fs::remove_file(w.db()).unwrap();
    w.state("empty");
    let cfg = fs::read(w.config()).unwrap();
    for corrupt in [false, true] {
        if corrupt {
            fs::create_dir_all(w.0.join("repo")).unwrap();
            fs::write(w.0.join("repo/library.sb.zst"), b"truncated").unwrap();
        }
        for cmd in ["pull", "bootstrap", "push"] {
            w.reject(&[cmd]);
            assert!(!w.db().exists());
        }
        w.reject(&["local", "-"]);
        assert!(!w.db().exists());
        assert!(w.serve().is_none());
        assert!(!w.db().exists());
        assert_eq!(fs::read(w.config()).unwrap(), cfg);
    }
}

#[test]
fn a_valid_snapshot_from_another_library_cannot_bootstrap_this_one() {
    let home = tempfile::tempdir().unwrap();
    let original = Workspace(home.path().join("original"));
    let other = Workspace(home.path().join("other"));
    original.ok(&["init"]);
    other.ok(&["init"]);
    other.ok(&["push"]);
    fs::remove_file(original.db()).unwrap();
    fs::rename(other.0.join("repo"), original.0.join("repo")).unwrap();
    original.reject(&["status", "--check"]);
    original.reject(&["bootstrap"]);
    assert!(!original.db().exists());
    assert!(!original.0.join(".yapsb-baseline.json").exists());
}

#[test]
fn pending_publication_blocks_transfer_without_consuming_evidence() {
    let home = tempfile::tempdir().unwrap();
    let w = Workspace(home.path().join("stage"));
    w.ok(&["init"]);
    w.ok(&["push"]);
    let pending = w.0.join(".yapsb-push-pending.json");
    fs::copy(w.0.join(".yapsb-baseline.json"), &pending).unwrap();
    let evidence = fs::read(&pending).unwrap();
    let snapshot = w.0.join("repo/library.sb.zst");
    let before = fs::read(&snapshot).unwrap();
    assert_eq!(w.ok(&["status", "--check"])["pending"], true);
    w.reject(&["pull"]);
    w.reject(&["push"]);
    assert_eq!(fs::read(pending).unwrap(), evidence);
    assert_eq!(fs::read(snapshot).unwrap(), before);
}

#[test]
fn serve_and_bootstrap_only_restore_a_missing_database() {
    let home = tempfile::tempdir().unwrap();
    let w = Workspace(home.path().join("stage"));
    w.ok(&["init"]);
    w.add("published");
    w.ok(&["push"]);
    fs::remove_file(w.db()).unwrap();
    drop(w.serve().unwrap());
    assert_eq!(w.ok(&["status"])["entities"], 1);
    fs::remove_file(w.db()).unwrap();
    assert_eq!(w.ok(&["bootstrap"])["installed"], true);
    assert_eq!(w.ok(&["status"])["entities"], 1);
    w.add("unpublished");
    let before = fs::read(w.db()).unwrap();
    let repo = w.0.join("repo");
    fs::rename(&repo, home.path().join("offline")).unwrap();
    fs::write(&repo, b"not a directory").unwrap();
    assert_eq!(w.ok(&["bootstrap"])["installed"], false);
    drop(w.serve().unwrap());
    assert_eq!(w.ok(&["status"])["entities"], 2);
    assert_eq!(fs::read(w.db()).unwrap(), before);
}

#[test]
fn missing_original_prevents_publication_and_preserves_the_previous_snapshot() {
    let home = tempfile::tempdir().unwrap();
    let w = Workspace(home.path().join("stage"));
    w.ok(&["init"]);
    let repo = w.0.join("repo");
    let snapshot = repo.join("library.sb.zst");
    let key = w.put_file(&repo);
    fs::remove_file(&key).unwrap();
    w.reject(&["push"]);
    assert!(!snapshot.exists());
    w.input(&["put", "-", "--ext", "txt"], "abc");
    w.ok(&["push"]);
    let before = fs::read(&snapshot).unwrap();
    let config = fs::read(w.config()).unwrap();
    w.add("pending");
    fs::remove_file(key).unwrap();
    w.reject(&["push"]);
    assert_eq!(fs::read(snapshot).unwrap(), before);
    assert_eq!(fs::read(w.config()).unwrap(), config);
}

fn sync_two_workspaces(remote: bool) {
    let home = tempfile::tempdir().unwrap();
    let a = Workspace(home.path().join("first"));
    let repo = if remote {
        home.path().join("remote")
    } else {
        a.0.join("repo")
    };
    let snapshot = repo.join("library.sb.zst");
    let id = a.ok(&["init"])["library_id"].clone();
    let storage = if remote {
        fs::create_dir(&repo).unwrap();
        fs::set_permissions(&repo, fs::Permissions::from_mode(0o700)).unwrap();
        let conf = home.path().join("local.conf");
        fs::write(&conf, "[stage]\ntype = local\n").unwrap();
        fs::set_permissions(&conf, fs::Permissions::from_mode(0o600)).unwrap();
        json!({"provider":"rclone", "remote":format!("stage:{}", repo.display()), "rclone_config":conf})
    } else {
        json!({"provider":"local", "path":repo})
    };
    let config = json!({"library_id":id, "storage":storage});
    fs::write(a.config(), toml::to_string(&config).unwrap()).unwrap();
    let b = a.peer("second");
    let untracked = a.peer("untracked");
    fs::copy(a.db(), untracked.db()).unwrap();
    let push: &[&str] = if remote {
        &["push", "--single-writer"]
    } else {
        &["push"]
    };
    a.put_file(&repo);
    if remote {
        a.reject(&["push"]);
        assert!(!snapshot.exists());
    }
    assert_eq!(a.ok(push)["published"], true);
    let first = fs::read(&snapshot).unwrap();
    assert_eq!(a.ok(push)["published"], false);
    untracked.state("untracked");
    untracked.reject(&["pull"]);
    untracked.reject(push);
    assert_eq!(untracked.ok(&["status"])["entities"], 0);
    assert_eq!(fs::read(&snapshot).unwrap(), first);
    b.state("local_missing");
    assert_eq!(b.ok(&["pull"])["installed"], true);
    assert_eq!(b.ok(&["pull"])["installed"], false);
    b.state("clean");
    assert_eq!(b.ok(&["status"])["library_id"], id);
    assert_eq!(b.ok(&["verify", "--originals"])["blob_ids"], 1);
    assert!(b.0.join(".yapsb-baseline.json").is_file());
    assert_eq!(b.0.read_dir().unwrap().count(), 3);
    let original_db = fs::read(b.db()).unwrap();
    a.add("second revision");
    a.state("local_changed");
    let publication = a.ok(push);
    let saved_snapshot = publication["backup_file"].as_str().unwrap();
    assert!(Path::new(saved_snapshot).starts_with(a.0.join("backups")));
    assert_eq!(fs::read(saved_snapshot).unwrap(), first);
    assert_ne!(fs::read(&snapshot).unwrap(), first);
    b.state("remote_changed");
    b.reject(push);
    {
        let _server = b.serve().unwrap();
        b.reject(&["pull"]);
    }
    let restore = b.ok(&["pull"]);
    let saved_db = restore["backup_file"].as_str().unwrap();
    assert!(Path::new(saved_db).starts_with(b.0.join("backups")));
    assert_eq!(fs::read(saved_db).unwrap(), original_db);
    b.state("clean");
    assert_eq!(b.ok(&["status"])["entities"], 2);
    b.add("local change");
    let local = fs::read(b.db()).unwrap();
    b.reject(&["pull"]);
    a.add("different change");
    a.ok(push);
    let latest = fs::read(&snapshot).unwrap();
    b.state("diverged");
    b.reject(push);
    b.reject(&["pull"]);
    assert_eq!(fs::read(&snapshot).unwrap(), latest);
    assert_eq!(fs::read(b.db()).unwrap(), local);
    if remote {
        fs::remove_file(home.path().join("local.conf")).unwrap();
        b.ok(&["bootstrap"]);
        drop(b.serve().unwrap());
        assert_eq!(b.ok(&["status"])["entities"], 3);
    }
}

#[test]
fn local_configured_sync_protects_both_sides() {
    sync_two_workspaces(false);
}

#[test]
#[ignore = "requires rclone; temporary named local backend only"]
fn named_rclone_sync_requires_single_writer_and_protects_both_sides() {
    sync_two_workspaces(true);
}

#[test]
fn explicit_snapshot_store_remains_independent() {
    let home = tempfile::tempdir().unwrap();
    let a = Workspace(home.path().join("first"));
    let b = Workspace(home.path().join("restored"));
    let history = home.path().join("history");
    let store = history.to_str().unwrap();
    a.ok(&["init"]);
    a.add("stage");
    let cfg = fs::read(a.config()).unwrap();
    let receipt = a.ok(&["push", "--store", store]);
    assert!(!a.0.join("repo/library.sb.zst").exists());
    assert_eq!(fs::read(a.config()).unwrap(), cfg);
    let pull = [
        "pull",
        "--store",
        store,
        "--library-id",
        receipt["library_id"].as_str().unwrap(),
        "--snapshot",
        receipt["snapshot_sha256"].as_str().unwrap(),
    ];
    b.ok(&pull);
    assert_eq!(b.ok(&["status"])["entities"], 1);
    b.reject(&pull);
}
