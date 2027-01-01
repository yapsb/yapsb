//! Disposable CLI workspaces only; even the optional rclone backend is local.
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Stdio},
};
use tempfile::TempDir;

const KEY: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad.txt";
const OK: &str = "200 OK";
const MISSING: &str = "404 Not Found";
const TOO_LARGE: &str = "413 Payload Too Large";
const PARTIAL: &str = "206 Partial Content";

fn png() -> Vec<u8> {
    hex::decode("89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082").unwrap()
}

struct Lab(TempDir);

impl Lab {
    fn new() -> Self {
        let lab = Self(tempfile::tempdir().unwrap());
        lab.json(&["init"], b"");
        assert_eq!(lab.json(&["put", "-", "--ext", "txt"], b"abc"), KEY);
        lab
    }

    fn root(&self) -> PathBuf {
        self.0.path().join("workspace")
    }

    fn run(&self, args: &[&str], input: &[u8]) -> Vec<u8> {
        let home = self.0.path();
        let path = if home.join("rclone").exists() {
            home.as_os_str().to_owned()
        } else {
            std::env::var_os("PATH").unwrap()
        };
        let mut child = Command::new(env!("CARGO_BIN_EXE_yapsb"))
            .env_clear()
            .env("YAPSB_THUMBNAIL_CACHE", home.join("thumbs"))
            .env("HOME", home)
            .env("TMPDIR", home)
            .env("PATH", path)
            .current_dir(home)
            .arg("-C")
            .arg(self.root())
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{args:?}");
        out.stdout
    }

    fn json(&self, args: &[&str], input: &[u8]) -> Value {
        serde_json::from_slice(&self.run(args, input)).unwrap()
    }

    fn local(&self, kind: &str, data: Value) -> i64 {
        let row = json!({"type":kind,"data":data});
        self.json(&["local", "-"], row.to_string().as_bytes())
            .as_i64()
            .unwrap()
    }

    fn expect(&self, id: i64, key: &str, limit: u64, status: &str, bytes: &[u8]) {
        let body = json!({"id":id.to_string(),"key":key,"maxBytes":limit}).to_string();
        let head = format!("CONTENT_LENGTH\0{}\0SCGI\x001\0REQUEST_METHOD\0POST\0CONTENT_TYPE\0application/json\0PREVIEW_ACTION\0preview\0", body.len());
        let frame = format!("{}:{head},{body}", head.len());
        let response = self.run(&["preview-scgi"], frame.as_bytes());
        let mut expected = format!(
            "Status: {status}\r\n\
            Content-Type: application/octet-stream\r\n\
            Content-Length: {}\r\n\
            Cache-Control: private, no-store\r\n\
            X-Content-Type-Options: nosniff\r\n\
            Content-Disposition: attachment\r\n\r\n",
            bytes.len()
        )
        .into_bytes();
        expected.extend_from_slice(bytes);
        assert_eq!(response, expected);
    }

    fn thumbnail(&self, id: i64, key: &str, status: &str) -> Vec<u8> {
        let body = json!({"id":id.to_string(),"key":key,"variant":"thumbnail","maxBytes":262144})
            .to_string();
        let head = format!("CONTENT_LENGTH\0{}\0SCGI\x001\0REQUEST_METHOD\0POST\0CONTENT_TYPE\0application/json\0PREVIEW_ACTION\0preview\0",body.len());
        let frame = format!("{}:{head},{body}", head.len());
        let response = self.run(&["preview-scgi"], frame.as_bytes());
        let at = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let headers = std::str::from_utf8(&response[..at]).unwrap();
        assert!(
            headers.starts_with(&format!("Status: {status}\r\n")),
            "{headers}"
        );
        let body = &response[at + 4..];
        if status == OK {
            assert!(headers.contains("Content-Type: image/jpeg\r\n"));
            assert!(
                body.len() <= 262144
                    && body.starts_with(b"\xff\xd8\xff")
                    && body.ends_with(b"\xff\xd9")
            );
        } else {
            assert!(body.is_empty());
        }
        body.to_vec()
    }

    fn native(&self, method: &str, path: &str, range: &str, status: &str) -> (String, Vec<u8>) {
        let head = format!("CONTENT_LENGTH\x000\0SCGI\x001\0REQUEST_METHOD\0{method}\0REQUEST_URI\0/media/{path}\0MEDIA_ACTION\0native\0HTTP_RANGE\0{range}\0");
        let frame = format!("{}:{head},", head.len());
        let response = self.run(&["preview-scgi"], frame.as_bytes());
        let at = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let headers = std::str::from_utf8(&response[..at]).unwrap();
        let body = &response[at + 4..];
        assert!(
            headers.starts_with(&format!("Status: {status}\r\n")),
            "{headers}"
        );
        assert!(headers.contains("Cache-Control: private, no-store"));
        assert!(headers.contains("X-Content-Type-Options: nosniff"));
        assert!(headers.contains("Cross-Origin-Resource-Policy: same-origin"));
        if method == "HEAD" || status.starts_with('4') {
            assert!(body.is_empty());
        }
        if method != "HEAD" || status.starts_with('4') {
            assert!(headers
                .lines()
                .any(|h| h == format!("Content-Length: {}", body.len())));
        }
        (headers.to_owned(), body.to_vec())
    }

    fn use_rclone(&self) {
        let config = self.0.path().join("local.conf");
        fs::write(&config, "[stage]\ntype = local\n").unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        let file = self.root().join("config.toml");
        let config = fs::read_to_string(&file).unwrap();
        let (identity, _) = config.split_once("[storage]").unwrap();
        let repo = self.root().join("repo");
        fs::write(file, format!("{identity}[storage]\nprovider = 'rclone'\nremote = 'stage:{}'\nrclone_config = '../local.conf'\n", repo.display())).unwrap();
    }
}

#[test]
fn only_exact_direct_references_are_previewable() {
    let lab = Lab::new();
    let file = lab.local("File", json!({"blob":KEY}));
    let collection = lab.local(
        "FileCollection",
        json!({"entries":[{"title":"sample","blob":KEY}]}),
    );
    let writing = lab.local("Writing", json!({"body":format!("[sample](blob:{KEY})")}));
    let package = json!({"version":3,"entities":[{
        "key":"source","type":"Identity","data":{"name":"sample"},
        "sources":[{"name":"demo","id":"a","original":KEY}]
    }]});
    let receipt = lab.json(&["import", "-"], package.to_string().as_bytes());
    let source = receipt["bindings"][0]["id"].as_i64().unwrap();
    for id in [file, collection, writing, source] {
        lab.expect(id, KEY, 3, OK, b"abc");
    }
    let literal = lab.local("Writing", json!({"body":format!("`[sample](blob:{KEY})`")}));
    let post = lab.local("Post", json!({"attachments":[file.to_string()]}));
    for id in [literal, post, i64::MAX] {
        lab.expect(id, KEY, 1, MISSING, b"");
    }
    for id in [collection, writing, source, post, i64::MAX] {
        lab.native("GET", &format!("{id}/file/download"), "", MISSING);
    }
    let alternate = lab.json(&["put", "-", "--ext", "md"], b"abc");
    lab.expect(file, alternate.as_str().unwrap(), 3, MISSING, b"");
    lab.expect(file, "invalid-key", 3, "400 Bad Request", b"");
    lab.expect(file, KEY, 2, TOO_LARGE, b"");
    fs::write(lab.root().join("repo/ba").join(KEY), b"bad").unwrap();
    lab.expect(file, KEY, 3, MISSING, b"");
}

#[test]
fn native_media_selects_only_the_requested_slot() {
    let lab = Lab::new();
    let image = png();
    let key = lab.json(&["put", "-", "--ext", "png"], &image);
    let file = lab.local("File", json!({"blob":key}));
    lab.native("GET", &format!("{file}/file/view?x"), "", "400 Bad Request");
    let (headers, body) = lab.native("GET", &format!("{file}/file/view"), "bytes=2-5", PARTIAL);
    assert!(headers.contains("Content-Type: image/png"));
    assert_eq!(body, &image[2..6]);
    let plain = lab.local(
        "FileCollection",
        json!({"entries":[
            {"title":"private name","blob":KEY}, {"title":"image","blob":key}
        ]}),
    );
    let sparse = lab.local(
        "FileCollection",
        json!({"entries":{"positioned":[
            {"position":"-7","value":{"title":"page","blob":key}},
            {"position":"9223372036854775807","value":{"title":"last","blob":KEY}}
        ]}}),
    );
    for slot in [
        format!("{file}/file"),
        format!("{plain}/entry/1"),
        format!("{sparse}/entry/-7"),
    ] {
        let (headers, body) = lab.native("GET", &format!("{slot}/view"), "", OK);
        assert!(headers.contains("Content-Type: image/png"));
        assert!(headers.contains("Content-Disposition: inline"));
        assert_eq!(body, image);
    }
    for slot in [
        format!("{file}/entry/0"),
        format!("{plain}/entry/-1"),
        format!("{plain}/entry/2"),
        format!("{sparse}/entry/0"),
    ] {
        lab.native("GET", &format!("{slot}/download"), "", MISSING);
    }
    for slot in [
        format!("{plain}/entry/0"),
        format!("{sparse}/entry/9223372036854775807"),
    ] {
        lab.native("GET", &format!("{slot}/view"), "", MISSING);
        let (headers, body) = lab.native("GET", &format!("{slot}/download"), "", OK);
        assert!(headers.contains("Content-Type: application/octet-stream"));
        assert!(headers.contains("Content-Disposition: attachment; filename=\"download.txt\""));
        assert!(!headers.contains(KEY) && !headers.contains("private name"));
        assert_eq!(body, b"abc");
    }
    let markup = b"<svg>not an image</svg>";
    for ext in ["svg", "png"] {
        let key = lab.json(&["put", "-", "--ext", ext], markup);
        let id = lab.local("File", json!({"blob":key}));
        lab.native("GET", &format!("{id}/file/view"), "bytes=0-1", MISSING);
        let (headers, body) = lab.native("GET", &format!("{id}/file/download"), "", OK);
        assert!(headers.contains("Content-Type: application/octet-stream"));
        if ext == "svg" {
            assert!(headers.contains("filename=\"download.bin\""));
        }
        assert_eq!(body, markup);
    }
}

#[test]
fn native_ranges_and_head_require_verified_whole_originals() {
    let lab = Lab::new();
    let id = lab.local("File", json!({"blob":KEY}));
    let path = format!("{id}/file/download");
    let (head, _) = lab.native("HEAD", &path, "bytes=1-1", OK);
    assert!(head.contains("Content-Length: 3\r\n"));
    assert!(head.contains("Accept-Ranges: bytes"));
    assert!(!head.contains("Content-Range"));
    for spec in ["bytes=1-", "bytes=-2", "bytes=1-2", "bytes=1-99"] {
        let (headers, body) = lab.native("GET", &path, spec, PARTIAL);
        assert_eq!(body, b"bc");
        assert!(headers.contains("Content-Range: bytes 1-2/3"));
        assert!(headers.contains("Accept-Ranges: bytes"));
    }
    let (headers, _) = lab.native("GET", &path, "bytes=3-", "416 Range Not Satisfiable");
    assert!(headers.contains("Content-Range: bytes */3"));
    assert_eq!(lab.native("GET", &path, "bytes=0-0,2-2", OK).1, b"abc");
    let blob = lab.root().join("repo/ba").join(KEY);
    fs::write(&blob, b"abx").unwrap();
    lab.native("GET", &path, "bytes=0-1", MISSING);
    lab.native("HEAD", &path, "", MISSING);
    fs::File::options()
        .write(true)
        .open(&blob)
        .unwrap()
        .set_len(32 * 1024 * 1024 + 1)
        .unwrap();
    lab.native("GET", &path, "bytes=0-1", TOO_LARGE);
    lab.native("HEAD", &path, "", TOO_LARGE);
}

#[test]
fn binary_bytes_are_not_reencoded_or_line_terminated() {
    let lab = Lab::new();
    let data = [0, 255, 1, 13, 10].repeat(14_000);
    let key = lab.json(&["put", "-"], &data);
    let id = lab.local("File", json!({"blob":key}));
    lab.expect(id, key.as_str().unwrap(), data.len() as u64, OK, &data);
}

#[test]
fn reference_before_stat_size_before_cat_and_no_bootstrap() {
    let lab = Lab::new();
    let id = lab.local("File", json!({"blob":KEY}));
    lab.use_rclone();
    let script = lab.0.path().join("rclone");
    let calls = lab.0.path().join("calls");
    fs::write(
        &script,
        format!(
            r#"#!/bin/sh
case "$*" in
  *lsjson*--stat*"/ba/{KEY}") echo stat >>calls; echo '{{"Name":"{KEY}","IsDir":false,"Size":3}}' ;;
  *cat*"/ba/{KEY}") echo cat >>calls; printf abcd ;;
  *) echo unexpected >>calls; exit 1 ;;
esac
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    lab.expect(id + 1, KEY, 3, MISSING, b"");
    lab.expect(id, &KEY.replace(".txt", ".md"), 3, MISSING, b"");
    assert!(!calls.exists());
    lab.expect(id, KEY, 2, TOO_LARGE, b"");
    assert_eq!(fs::read_to_string(&calls).unwrap(), "stat\n");
    // A growing object must fail even when the declared prefix hashes correctly.
    lab.expect(id, KEY, 3, MISSING, b"");
    assert_eq!(fs::read_to_string(&calls).unwrap(), "stat\nstat\ncat\n");
    let empty = Lab(tempfile::tempdir().unwrap());
    fs::create_dir(empty.root()).unwrap();
    fs::copy(
        lab.root().join("config.toml"),
        empty.root().join("config.toml"),
    )
    .unwrap();
    for name in ["local.conf", "rclone"] {
        fs::copy(lab.0.path().join(name), empty.0.path().join(name)).unwrap();
    }
    empty.expect(id, KEY, 3, MISSING, b"");
    assert!(!empty.0.path().join("calls").exists());
    assert_eq!(fs::read_dir(empty.root()).unwrap().count(), 1);
}

#[test]
#[ignore = "requires rclone executable; uses only a temporary local provider"]
fn offline_rclone_preview() {
    let lab = Lab::new();
    let id = lab.local("File", json!({"blob":KEY}));
    lab.use_rclone();
    lab.expect(id, KEY, 2, TOO_LARGE, b"");
    lab.expect(id, KEY, 3, OK, b"abc");
    fs::write(lab.root().join("repo/ba").join(KEY), b"bad").unwrap();
    lab.expect(id, KEY, 3, MISSING, b"");
}

#[test]
fn invalid_cache_directories_and_unknown_formats_do_not_touch_storage() {
    let lab = Lab::new();
    let key = lab.json(&["put", "-", "--ext", "png"], b"x");
    let id = lab.local("File", json!({"blob":key}));
    let txt = lab.local("File", json!({"blob":KEY}));
    let key = key.as_str().unwrap();
    lab.use_rclone();
    let script = lab.0.path().join("rclone");
    fs::write(&script, "#!/bin/sh\necho called >>calls\nexit 1\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let cache = lab.0.path().join("thumbs");
    lab.thumbnail(id, key, MISSING);
    lab.native("GET", &format!("{id}/file/thumbnail"), "", MISSING);
    lab.native("GET", &format!("{txt}/file/view"), "", MISSING);
    assert!(!cache.exists());
    std::os::unix::fs::symlink(lab.root(), &cache).unwrap();
    lab.thumbnail(id, key, MISSING);
    fs::remove_file(&cache).unwrap();
    fs::create_dir(&cache).unwrap();
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o755)).unwrap();
    lab.thumbnail(id, key, MISSING);
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
    lab.thumbnail(txt, KEY, MISSING);
    lab.thumbnail(txt, key, MISSING);
    assert!(!lab.0.path().join("calls").exists());
    assert_eq!(cache.read_dir().unwrap().count(), 0);
}

#[test]
#[ignore = "requires local FFmpeg; no network or credentials"]
fn lazy_thumbnail_reuses_only_verified_derivatives_after_a_fresh_owner_check() {
    let lab = Lab::new();
    let cache = lab.0.path().join("thumbs");
    fs::create_dir(&cache).unwrap();
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
    let original = png();
    let key = lab.json(&["put", "-", "--ext", "png"], &original);
    let key = key.as_str().unwrap();
    let id = lab.local("File", json!({"blob":key}));
    let collection = lab.local(
        "FileCollection",
        json!({"entries":[{"title":"page","blob":key}]}),
    );
    lab.expect(id, key, 100, OK, &original);
    assert_eq!(cache.read_dir().unwrap().count(), 0);
    let thumb = lab.thumbnail(id, key, OK);
    let bucket = cache.read_dir().unwrap().next().unwrap().unwrap().path();
    let slot = bucket.read_dir().unwrap().next().unwrap().unwrap().path();
    let cached = fs::read(&slot).unwrap();
    assert!(cached.ends_with(&thumb));
    assert!(!cached.windows(original.len()).any(|w| w == original));
    // A truncated derivative is regenerated; it is never returned as an original.
    fs::write(&slot, &cached[..cached.len() - 3]).unwrap();
    assert_eq!(lab.thumbnail(id, key, OK), thumb);
    let path = lab.root().join("repo").join(&key[..2]).join(key);
    fs::write(&path, b"unreadable original").unwrap();
    assert_eq!(lab.thumbnail(collection, key, OK), thumb);
    let (headers, body) = lab.native("GET", &format!("{collection}/entry/0/thumbnail"), "", OK);
    assert!(headers.contains("Content-Type: image/jpeg"));
    assert_eq!(body, thumb);
    lab.native("GET", &format!("{id}/file/view"), "", MISSING);
    lab.expect(id, key, 100, MISSING, &[]);
    lab.json(
        &["replace", &id.to_string(), "-"],
        json!({"type":"File","data":{"blob":KEY}})
            .to_string()
            .as_bytes(),
    );
    lab.thumbnail(id, key, MISSING);
    lab.native("GET", &format!("{id}/file/thumbnail"), "", MISSING);
    assert_eq!(lab.thumbnail(collection, key, OK), thumb);
}
