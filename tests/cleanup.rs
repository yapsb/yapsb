//! Destructive CLI contracts exercised only in private, disposable repositories.
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tempfile::tempdir;

struct Workspace(PathBuf);

impl Workspace {
    fn new(home: &Path, remote: bool) -> Self {
        fs::set_permissions(home, fs::Permissions::from_mode(0o700)).unwrap();
        let w = Self(home.join("work"));
        let id = w.ok(&["init"])["library_id"].clone();
        let repo = home.join("repo");
        let storage = if remote {
            fs::create_dir(&repo).unwrap();
            fs::set_permissions(&repo, fs::Permissions::from_mode(0o700)).unwrap();
            let conf = home.join("local.conf");
            fs::write(&conf, "[stage]\ntype = local\n").unwrap();
            fs::set_permissions(&conf, fs::Permissions::from_mode(0o600)).unwrap();
            json!({"provider":"rclone", "remote":format!("stage:{}", repo.display()), "rclone_config":conf})
        } else {
            json!({"provider":"local", "path":repo})
        };
        let config = json!({"library_id":id, "storage":storage});
        fs::write(w.0.join("config.toml"), toml::to_string(&config).unwrap()).unwrap();
        w
    }

    fn peer(&self) -> Self {
        let peer = Self(self.0.with_file_name("peer"));
        fs::create_dir(&peer.0).unwrap();
        fs::set_permissions(&peer.0, fs::Permissions::from_mode(0o700)).unwrap();
        fs::copy(self.0.join("config.toml"), peer.0.join("config.toml")).unwrap();
        peer.ok(&["pull"]);
        peer
    }

    fn run(&self, args: &[&str], input: &[u8]) -> Output {
        let home = self.0.parent().unwrap();
        assert!(home.is_absolute());
        let mut child = Command::new(env!("CARGO_BIN_EXE_yapsb"))
            .env_clear()
            .env("HOME", home)
            .env("TMPDIR", home)
            .env("PATH", std::env::var_os("PATH").unwrap())
            .current_dir(home)
            .arg("-C")
            .arg(&self.0)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    }

    fn input(&self, args: &[&str], input: &[u8]) -> Value {
        let out = self.run(args, input);
        assert!(out.status.success(), "{args:?}: {out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn ok(&self, args: &[&str]) -> Value {
        self.input(args, b"")
    }

    fn reject(&self, args: &[&str]) {
        let out = self.run(args, b"");
        assert!(
            matches!(out.status.code(), Some(1 | 2)),
            "{args:?}: {out:?}"
        );
    }

    fn put(&self, bytes: &[u8], ext: &str) -> String {
        self.input(&["put", "-", "--ext", ext], bytes)
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn blob(&self, key: &str) -> PathBuf {
        self.0.with_file_name("repo").join(&key[..2]).join(key)
    }

    fn backup(&self, name: &str) -> String {
        self.0.with_file_name(name).to_str().unwrap().to_owned()
    }

    fn restore(&self, dir: &str, key: &str, bytes: &[u8]) {
        assert!(!self.blob(key).try_exists().unwrap());
        let copy = Path::new(dir).join(key);
        assert!(copy.symlink_metadata().unwrap().is_file());
        assert_eq!(fs::read(&copy).unwrap(), bytes);
        assert_eq!(self.ok(&["put", copy.to_str().unwrap()]), key);
        let out = self.run(&["cat", key], b"");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, bytes);
    }
}

fn rm<'a>(key: &'a str, backup: &'a str) -> [&'a str; 5] {
    ["rm", key, "--single-writer", "--backup-dir", backup]
}

fn apply<'a>(plan: &'a str, backup: &'a str) -> [&'a str; 7] {
    [
        "gc",
        "--apply",
        "--plan",
        plan,
        "--single-writer",
        "--backup-dir",
        backup,
    ]
}

fn plan(report: &Value) -> &str {
    let hash = report["plan"].as_str().unwrap();
    assert_eq!(hash.len(), 64);
    assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
    hash
}

fn only_candidate(report: &Value, key: &str, size: u64) {
    assert_eq!(
        report["candidates"].as_array().unwrap().len(),
        1,
        "{report}"
    );
    assert_eq!(report["candidates"][0]["blob"], key);
    assert_eq!(report["candidates"][0]["size"], size);
    assert_eq!(report["reclaimable_bytes"], size);
}

#[test]
fn references_count_each_typed_occurrence_not_lookalikes() {
    let home = tempdir().unwrap();
    let w = Workspace::new(home.path(), false);
    let [source, file, entry, link, other] =
        ["src", "txt", "png", "md", "bin"].map(|ext| w.put(b"abc", ext));
    let body = format!(
        "[page](blob:{link}) ![again](blob:{link}) blob:{other} `[x](blob:{other})`\n\n```\n![x](blob:{other})\n```"
    );
    let package = json!({"version":3,"entities":[
        {"key":"i","type":"Identity","sources":[
            {"name":"stage","id":"one","original":source},
            {"name":"stage","id":"two","original":source}
        ],"data":{"name":"Stage"}},
        {"key":"f","type":"File","sources":[{"name":"stage","id":"file","path":other}],
         "data":{"blob":file}},
        {"key":"c","type":"FileCollection","sources":[{"name":"stage","id":"pages"}],
         "data":{"entries":{"positioned":[
             {"position":"-7","value":{"title":"front","blob":entry}},
             {"position":"42","value":{"title":"back","blob":entry}}
         ]}}},
        {"key":"w","type":"Writing","sources":[{"name":"stage","id":"article"}],
         "data":{"content":{"record":{"tags":[other]}},"body":body}}
    ]});
    let receipt = w.input(&["import", "-"], &serde_json::to_vec(&package).unwrap());
    for (index, key, kind, field, count) in [
        (0usize, &source, "Identity", "Base.sources[].original", 2),
        (1, &file, "File", "File.blob", 1),
        (
            2,
            &entry,
            "FileCollection",
            "FileCollection.entries[].blob",
            2,
        ),
        (3, &link, "Writing", "Writing.body", 2),
    ] {
        let result = w.ok(&["refs", key]);
        assert_eq!(result["blob"], *key);
        let refs = result["references"].as_array().unwrap();
        assert_eq!(refs.len(), count, "{result}");
        for r in refs {
            assert_eq!(r["id"], receipt["bindings"][index]["id"]);
            assert_eq!(r["type"], kind);
            assert_eq!(r["field"], field);
        }
        if kind == "FileCollection" {
            for pos in ["-7", "42"] {
                assert!(refs.iter().any(|r| r["position"] == pos), "{result}");
            }
        }
        w.reject(&rm(key, &w.backup(kind)));
        assert_eq!(fs::read(w.blob(key)).unwrap(), b"abc");
    }
    assert_eq!(w.ok(&["refs", &other])["references"], json!([]));
    let report = w.ok(&["gc"]);
    assert_eq!(report["stored"], 5);
    assert_eq!(report["referenced"], 4);
    only_candidate(&report, &other, 3);
    assert_eq!(
        w.ok(&apply(plan(&report), &w.backup("unused")))["deleted"],
        1
    );
    assert!(!w.blob(&other).exists());
    assert_eq!(w.ok(&["verify", "--originals"])["blob_ids"], 4);
}

fn cleanup_and_restore(remote: bool) {
    let home = tempdir().unwrap();
    let w = Workspace::new(home.path(), remote);
    let live = w.put(b"abc", "txt");
    let unused = w.put(b"abc", "md");
    let binary = w.put(b"\0\xff", "bin");
    let file = json!({"type":"File","data":{"blob":live}});
    w.input(&["local", "-"], &serde_json::to_vec(&file).unwrap());
    if remote {
        w.ok(&["push", "--single-writer"]);
    }
    let single = w.backup("single");
    w.reject(&["rm", &unused, "--backup-dir", &single]);
    assert_eq!(w.ok(&rm(&unused, &single))["deleted"], 1);
    assert_eq!(fs::read(w.blob(&live)).unwrap(), b"abc");
    assert_eq!(fs::read(w.blob(&binary)).unwrap(), b"\0\xff");
    w.restore(&single, &unused, b"abc");

    let report = w.ok(&["gc"]);
    assert_eq!(report["candidates"].as_array().unwrap().len(), 2);
    assert_eq!(report["reclaimable_bytes"], 5);
    assert_eq!(plan(&report), plan(&w.ok(&["gc"])));
    assert_eq!(fs::read(w.blob(&unused)).unwrap(), b"abc");
    assert_eq!(fs::read(w.blob(&binary)).unwrap(), b"\0\xff");
    let batch = w.backup("batch");
    assert_eq!(w.ok(&apply(plan(&report), &batch))["deleted"], 2);
    assert_eq!(w.ok(&["gc"])["candidates"], json!([]));
    assert_eq!(fs::read(w.blob(&live)).unwrap(), b"abc");
    w.restore(&batch, &unused, b"abc");
    w.restore(&batch, &binary, b"\0\xff");
    if remote {
        assert_eq!(w.ok(&["status", "--check"])["state"], "clean");
    }
}

#[test]
fn unpublished_local_cleanup_is_exact_and_recoverable() {
    cleanup_and_restore(false);
}

#[test]
fn missing_protected_original_does_not_issue_a_plan_or_allow_rm() {
    let home = tempdir().unwrap();
    let w = Workspace::new(home.path(), false);
    let gone = w.put(b"gone", "bin");
    let spare = w.put(b"spare", "bin");
    let file = json!({"type":"File","data":{"blob":gone}});
    w.input(&["local", "-"], &serde_json::to_vec(&file).unwrap());
    let previous = w.ok(&["gc"]);
    let original = w.blob(&gone);
    assert_eq!(original.canonicalize().unwrap(), original);
    fs::rename(original, home.path().join("outside")).unwrap();
    let report = w.ok(&["gc"]);
    assert_eq!(report["missing"], json!([gone]));
    assert_eq!(report.get("plan"), Some(&Value::Null));
    w.reject(&rm(&spare, &w.backup("single")));
    w.reject(&apply(plan(&previous), &w.backup("batch")));
    assert_eq!(fs::read(w.blob(&spare)).unwrap(), b"spare");
}

#[test]
fn additional_workspace_vetoes_removal_and_scope_cannot_be_dropped() {
    let home = tempdir().unwrap();
    let w = Workspace::new(home.path(), false);
    let shared = w.put(b"only referenced in a peer", "txt");
    let spare = w.put(b"no references", "txt");
    w.ok(&["push"]);
    let peer = w.peer();
    let protected = peer.0.to_str().unwrap();
    let report = w.ok(&["gc", "--protect", protected]);
    assert_eq!(report["candidates"].as_array().unwrap().len(), 2);
    // Even two scopes with the same keys must not share a plan.
    w.reject(&apply(plan(&report), &w.backup("scope-changed")));
    peer.input(
        &["local", "-"],
        &serde_json::to_vec(&json!({"type":"File", "data":{"blob":shared}})).unwrap(),
    );
    let backup = w.backup("not-used");
    let mut single = rm(&shared, &backup).to_vec();
    single.extend(["--protect", protected]);
    w.reject(&single);
    let mut stale = apply(plan(&report), &backup).to_vec();
    stale.extend(["--protect", protected]);
    w.reject(&stale);
    let fresh = w.ok(&["gc", "--protect", protected]);
    only_candidate(&fresh, &spare, 13);
    assert_eq!(fresh["protected"], 1);
    assert_eq!(fresh["referenced"], 0);
    assert!(w.blob(&shared).exists() && w.blob(&spare).exists());
    assert!(!Path::new(&backup).exists());
}

#[test]
fn review_creates_no_repository_and_no_implicit_workspace_can_delete() {
    let home = tempdir().unwrap();
    let w = Workspace::new(home.path(), false);
    assert_eq!(w.ok(&["gc"])["stored"], 0);
    assert!(!home.path().join("repo").exists());
    let zero = w.put(b"", "bin");
    let dir = w.backup("unused");
    let out = Command::new(env!("CARGO_BIN_EXE_yapsb"))
        .env_clear()
        .env("HOME", home.path())
        .args(rm(&zero, &dir))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("explicit -C"));
    w.reject(&rm(&zero, w.0.join("unsafe").to_str().unwrap()));
    w.reject(&rm(&zero, &w.backup("repo/unsafe")));
    let repo = fs::File::open(home.path().join("repo")).unwrap();
    fs2::FileExt::try_lock_shared(&repo).unwrap();
    w.reject(&rm(&zero, &dir));
    drop(repo);
    assert_eq!(w.ok(&rm(&zero, &dir))["deleted"], 1);
    w.restore(&dir, &zero, b"");
}

#[test]
#[ignore = "requires rclone; simulate ambiguous failure on a private named local backend"]
fn failed_remote_removal_stops_once_with_all_backups_and_a_journal() {
    let home = tempdir().unwrap();
    let w = Workspace::new(home.path(), true);
    let first = w.put(b"demo", "a");
    let second = w.put(b"demo", "b");
    let last = w.put(b"demo", "c");
    let report = w.ok(&["gc"]);
    let backup = w.backup("recovery");
    let path = std::env::var_os("PATH").unwrap();
    let actual = std::env::split_paths(&path)
        .map(|p| p.join("rclone"))
        .find(|p| p.is_file())
        .unwrap()
        .canonicalize()
        .unwrap();
    let wrapper = home.path().join("rclone");
    symlink(actual, home.path().join("real-rclone")).unwrap();
    fs::write(
        &wrapper,
        r#"#!/bin/sh
set -eu
base=${0%/*}
case " $* " in
  *' deletefile '*)
    printf 'attempt\n' >> "$base/calls"
    case "$*" in *.b) echo 'sensitive-diagnostic' >&2; exit 1;; esac;;
esac
exec "$base/real-rclone" "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_yapsb"))
        .env_clear()
        .env("PATH", home.path())
        .env("TMPDIR", home.path())
        .arg("-C")
        .arg(&w.0)
        .args(apply(plan(&report), &backup))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("sensitive-diagnostic"));
    assert_eq!(
        fs::read_to_string(home.path().join("calls"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    let dir = Path::new(&backup);
    for key in [&first, &second, &last] {
        assert_eq!(fs::read(dir.join(key)).unwrap(), b"demo");
    }
    let log = fs::read_to_string(dir.join("progress.jsonl")).unwrap();
    let events: Vec<Value> = log
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        events,
        [
            json!({"attempt":first}),
            json!({"deleted":first}),
            json!({"attempt":second})
        ]
    );
    assert!(w.blob(&second).exists() && w.blob(&last).exists());
    w.restore(&backup, &first, b"demo");
}

#[test]
#[ignore = "requires rclone; temporary named local backend only"]
fn named_rclone_cleanup_is_exact_and_recoverable() {
    cleanup_and_restore(true);
}

#[test]
fn deletion_requires_exclusivity_and_a_fresh_absolute_backup() {
    let home = tempdir().unwrap();
    let w = Workspace::new(home.path(), false);
    let key = w.put(b"abc", "txt");
    let report = w.ok(&["gc"]);
    let hash = plan(&report);
    w.reject(&["rm", &key, "--single-writer"]);
    w.reject(&["gc", "--apply", "--plan", hash, "--single-writer"]);
    w.reject(&[
        "gc",
        "--apply",
        "--plan",
        hash,
        "--backup-dir",
        &w.backup("no-lock"),
    ]);
    w.reject(&[
        "gc",
        "--apply",
        "--single-writer",
        "--backup-dir",
        &w.backup("no-plan"),
    ]);
    let existing = w.backup("existing");
    fs::create_dir(&existing).unwrap();
    symlink(&existing, w.backup("alias")).unwrap();
    for dest in ["relative", &existing, &w.backup("alias/new")] {
        w.reject(&rm(&key, dest));
        w.reject(&apply(hash, dest));
    }
    assert_eq!(fs::read_dir(&existing).unwrap().count(), 0);
    let backup = w.backup("forced");
    for mut args in [rm(&key, &backup).to_vec(), apply(hash, &backup).to_vec()] {
        args.push("--force");
        w.reject(&args);
    }
    for invalid in [&key[..64], &key.to_uppercase(), &format!("ba/{key}")] {
        w.reject(&["refs", invalid]);
        w.reject(&rm(invalid, &w.backup("invalid")));
    }
    let lock = fs::File::open(&w.0).unwrap();
    fs2::FileExt::try_lock_shared(&lock).unwrap();
    w.reject(&rm(&key, &w.backup("locked")));
    w.reject(&apply(hash, &w.backup("locked-gc")));
    assert_eq!(fs::read(w.blob(&key)).unwrap(), b"abc");
}

#[test]
fn changed_inventory_or_new_reference_invalidates_the_whole_plan() {
    let home = tempdir().unwrap();
    let w = Workspace::new(home.path(), false);
    let first = w.put(b"abc", "txt");
    let initial = w.ok(&["gc"]);
    let second = w.put(b"abc", "md");
    let expanded = w.ok(&["gc"]);
    assert_ne!(plan(&initial), plan(&expanded));
    w.reject(&apply(plan(&initial), &w.backup("stale")));
    let file = json!({"type":"File","data":{"blob":first}});
    w.input(&["local", "-"], &serde_json::to_vec(&file).unwrap());
    w.reject(&apply(plan(&expanded), &w.backup("new-ref")));
    only_candidate(&w.ok(&["gc"]), &second, 3);
    for key in [&first, &second] {
        assert_eq!(fs::read(w.blob(key)).unwrap(), b"abc");
    }
}

#[test]
fn symlink_or_same_size_corruption_prevents_even_partial_collection() {
    for linked in [false, true] {
        let home = tempdir().unwrap();
        let w = Workspace::new(home.path(), false);
        let first = w.put(b"abc", "a");
        let last = w.put(b"abc", "z");
        let report = w.ok(&["gc"]);
        let path = w.blob(&last);
        let target = home.path().join("target");
        if linked {
            fs::rename(&path, &target).unwrap();
            symlink(&target, &path).unwrap();
        } else {
            fs::write(&path, b"bad").unwrap();
        }
        w.reject(&rm(&last, &w.backup("single")));
        w.reject(&apply(plan(&report), &w.backup("batch")));
        assert_eq!(fs::read(w.blob(&first)).unwrap(), b"abc");
        assert_eq!(path.is_symlink(), linked);
        assert_eq!(
            fs::read(path).unwrap(),
            if linked { b"abc" } else { b"bad" }
        );
    }
}

#[test]
fn snapshot_then_both_kinds_of_history_keep_the_only_reference() {
    let home = tempdir().unwrap();
    let w = Workspace::new(home.path(), false);
    let old = w.put(b"first", "txt");
    let current = w.put(b"second", "txt");
    let free = w.put(b"third", "txt");
    let file = |key: &str| serde_json::to_vec(&json!({"type":"File","data":{"blob":key}})).unwrap();
    let id = w.input(&["local", "-"], &file(&old));
    w.ok(&["push"]);
    let peer = w.peer();

    w.input(&["replace", &id.to_string(), "-"], &file(&current));
    only_candidate(&w.ok(&["gc"]), &free, 5);
    w.reject(&rm(&old, &w.backup("snapshot")));
    assert_eq!(fs::read(w.blob(&old)).unwrap(), b"first");

    // Neither the live database nor the new head now needs the old bytes.
    let pushed = w.ok(&["push"]);
    let pulled = peer.ok(&["pull"]);
    for (copy, receipt, suffix) in [(&w, pushed, "sb.zst"), (&peer, pulled, "sb")] {
        let saved = Path::new(receipt["backup_file"].as_str().unwrap());
        assert_eq!(saved.parent().unwrap(), copy.0.join("backups"));
        assert!(saved.symlink_metadata().unwrap().is_file());
        assert!(saved.to_str().unwrap().ends_with(suffix));
        let report = copy.ok(&["gc"]);
        only_candidate(&report, &free, 5);
        copy.reject(&rm(&old, &copy.backup(&format!("history-{suffix}"))));
        let dest = copy.backup(&format!("safe-{suffix}"));
        assert_eq!(copy.ok(&apply(plan(&report), &dest))["deleted"], 1);
        assert_eq!(fs::read(copy.blob(&old)).unwrap(), b"first");
        assert_eq!(fs::read(copy.blob(&current)).unwrap(), b"second");
        copy.restore(&dest, &free, b"third");

        let report = copy.ok(&["gc"]);
        fs::set_permissions(saved, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(saved, b"truncated history").unwrap();
        copy.reject(&rm(&free, &copy.backup(&format!("unknown-{suffix}"))));
        copy.reject(&apply(plan(&report), &copy.backup(&format!("gc-{suffix}"))));
        assert_eq!(fs::read(copy.blob(&free)).unwrap(), b"third");
    }
}

#[test]
fn unresolved_publication_state_blocks_both_deletion_commands() {
    for state in ["pending", "changed", "missing", "corrupt"] {
        let home = tempdir().unwrap();
        let w = Workspace::new(home.path(), false);
        let key = w.put(b"abc", "txt");
        w.ok(&["push"]);
        let report = w.ok(&["gc"]);
        let head = home.path().join("repo/library.sb.zst");
        match state {
            "pending" => {
                fs::copy(
                    w.0.join(".yapsb-baseline.json"),
                    w.0.join(".yapsb-push-pending.json"),
                )
                .unwrap();
            }
            "changed" => {
                // A valid newer head, with no conflicting references, still needs review.
                let peer = w.peer();
                peer.input(
                    &["local", "-"],
                    br#"{"type":"Identity","data":{"name":"Stage"}}"#,
                );
                peer.ok(&["push"]);
            }
            "missing" => fs::rename(head, home.path().join("aside")).unwrap(),
            _ => fs::write(head, b"bad snapshot").unwrap(),
        }
        w.reject(&rm(&key, &w.backup("single")));
        w.reject(&apply(plan(&report), &w.backup("batch")));
        assert_eq!(fs::read(w.blob(&key)).unwrap(), b"abc");
    }
}
