//! Only temporary data. In particular an old key map is not proof of delivery.
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

fn run(root: &Path, args: &[&str], input: &str) -> Output {
    let mut p = Command::new(env!("CARGO_BIN_EXE_yapsb"))
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    p.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    p.wait_with_output().unwrap()
}

#[test]
fn restored_digest_does_not_authorize_a_new_reference() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("new");
    fs::create_dir(&root).unwrap();
    let map = tmp.path().join("keys");
    let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let digest = format!("{digest}.txt");
    fs::write(&map, format!("{digest}\n")).unwrap();
    let restore = [
        "restore-jsonl",
        "-",
        "--library-id",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "--inventory",
        map.to_str().unwrap(),
    ];
    let duplicate = r#"{"id":1,"type":"Identity","sources":[{"name":"stage","id":"first","id":"second"}],"data":{"name":"crew"}}"#;
    assert!(!run(&root, &restore, duplicate).status.success());
    assert!(!root.join("library.sb").exists());
    let row = json!({"id":1,"type":"File","sources":[],"data":{"blob":digest}});
    assert!(run(&root, &restore, &row.to_string()).status.success());
    let input = json!({"type":"File","data":{"blob":digest}}).to_string();
    let before = fs::read(root.join("library.sb")).unwrap();
    assert!(!run(&root, &["local", "-"], &input).status.success());
    assert!(!run(
        &root,
        &["local", "-"],
        r#"{"type":"Writing","data":{"body":"a","body":"b"}}"#
    )
    .status
    .success());
    assert_eq!(before, fs::read(root.join("library.sb")).unwrap());
    assert!(run(&root, &["put", "-", "--ext", "txt"], "abc")
        .status
        .success());
    assert!(run(&root, &["local", "-"], &input).status.success());
    assert!(run(&root, &["verify", "--originals"], "").status.success());
}

#[test]
fn strict_import_and_increment_no_side_database() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("new");
    let cli = |args: &[&str], input: &str| -> Value {
        let reply = run(&root, args, input);
        assert!(
            reply.status.success(),
            "{}",
            String::from_utf8_lossy(&reply.stderr)
        );
        serde_json::from_slice(&reply.stdout).unwrap()
    };
    cli(&["init"], "");
    cli(&["put", "-", "--ext", "txt"], "abc");
    let package = include_str!("../examples/library.json");
    assert_eq!(cli(&["import", "-", "--dry-run"], package)["created"], 12);
    assert_eq!(cli(&["status"], "")["entities"], 0);
    assert_eq!(cli(&["import", "-"], package)["created"], 12);
    assert_eq!(cli(&["import", "-"], package)["existing"], 12);
    let inc = include_str!("../examples/increment.yaml");
    let delta = cli(&["import", "-", "--format", "yaml"], inc);
    assert_eq!(delta["created"], 2);
    assert_eq!(delta["existing"], 2);
    assert_eq!(
        cli(&["import", "-", "--format", "yaml"], inc)["existing"],
        4
    );
    assert_eq!(cli(&["status"], "")["entities"], 14);
    assert_eq!(cli(&["source", "demo/stage/files", "props"], ""), 3);
    let reply = cli(&["get", "3"], "");
    let record = &reply["data"]["content"]["record"];
    assert_eq!(record["base"]["sources"][0]["id"], "props");
    assert_eq!(record["tags"], json!(["排练"]));
    let mut files: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|f| f.unwrap().file_name())
        .collect();
    files.sort();
    assert_eq!(files, ["config.toml", "library.sb", "repo"]);
}

#[test]
fn two_file_workspace_has_no_implicit_storage_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("workspace");
    assert!(run(&root, &["init"], "").status.success());
    let config = root.join("config.toml");
    let original = fs::read_to_string(&config).unwrap();
    assert!(original.contains("library_id"));
    assert_eq!(root.read_dir().unwrap().count(), 2);
    fs::write(&config, original.replace("local", "typo")).unwrap();
    assert!(!run(&root, &["put", "-"], "abc").status.success());
    fs::write(&config, &original).unwrap();
    assert!(!run(&root, &["put", "-", "--ext", "../bad"], "abc")
        .status
        .success());
    assert_eq!(root.read_dir().unwrap().count(), 2);
    let data = tmp.path().join("test.TXT");
    fs::write(&data, "abc").unwrap();
    let result = run(&root, &["put", data.to_str().unwrap()], "");
    assert!(result.status.success());
    let id: String = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        id,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad.txt"
    );
    assert_eq!(run(&root, &["cat", &id], "").stdout, b"abc");
    assert!(!run(&root, &["cat", &id[..64]], "").status.success());
}

#[test]
#[ignore = "requires rclone local provider"]
fn named_provider_cli_roundtrip_does_not_create_a_local_cache() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("workspace");
    assert!(run(&root, &["init"], "").status.success());
    let config = root.join("config.toml");
    let credentials = tmp.path().join("offline.conf");
    fs::write(&credentials, "[demo]\ntype = local\n").unwrap();
    fs::set_permissions(&credentials, fs::Permissions::from_mode(0o600)).unwrap();
    let provider = tmp.path().join("private");
    let original = fs::read_to_string(&config).unwrap();
    let header = original.split_once("[storage]").unwrap().0;
    fs::write(&config,format!("{header}[storage]\nprovider='rclone'\nremote='demo:{}'\nrclone_config='../offline.conf'\n",provider.display())).unwrap();
    let result = run(&root, &["put", "-", "--ext", "txt"], "abc");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let id: String = serde_json::from_slice(&result.stdout).unwrap();
    assert!(provider.join("ba").join(&id).is_file());
    assert!(run(
        &root,
        &["import", "-"],
        include_str!("../examples/library.json")
    )
    .status
    .success());
    assert!(run(&root, &["verify", "--storage"], "").status.success());
    assert!(run(&root, &["verify", "--originals"], "").status.success());
    assert_eq!(run(&root, &["cat", &id], "").stdout, b"abc");
    assert_eq!(root.read_dir().unwrap().count(), 2);
}
