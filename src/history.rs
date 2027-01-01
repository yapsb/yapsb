//! Backup references are a veto, never evidence that an original is unused.
//! Caller holds the workspace lock and excludes other writers throughout.
use crate::{
    blobs,
    config::Config,
    domain::{BlobId, FileEntry, MODEL},
    import::strict_json,
    markdown::{self, Target},
    sync, verify_domain, SB, SB_FILE,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, BufRead, BufReader},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use stuffbase::schema::{Address, List};

fn isolated(root: &Path) -> Result<tempfile::TempDir> {
    let parent = std::env::temp_dir().canonicalize()?;
    ensure!(
        !parent.starts_with(root.canonicalize()?),
        "history requires temporary space outside the workspace"
    );
    Ok(tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?)
}

pub(crate) fn protected(
    root: &Path,
    library_id: &str,
    legacy: &[PathBuf],
) -> Result<BTreeSet<String>> {
    ensure!(
        root.symlink_metadata()?.is_dir(),
        "invalid history workspace"
    );
    let config = Config::local(library_id)?;
    let mut readers = Vec::new();
    for cli in legacy {
        let tmp = isolated(root)?;
        readers.push(Reader::checked(cli, tmp.path())?);
        tmp.close()?;
    }
    let dir = root.join("backups");
    blobs::directory(&dir)?;
    let meta = match dir.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_dir() && meta.mode() & 0o077 == 0,
        "expected private backups directory"
    );
    let mut keys = BTreeSet::new();
    for entry in dir.read_dir()? {
        let path = entry?.path();
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.nlink() == 1 && matches!(meta.mode() & 0o7777, 0o400 | 0o600),
            "expected private, unlinked regular backup"
        );
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .context("invalid backup name")?;
        let tmp = isolated(root)?;
        let db = tmp.path().join(SB_FILE);
        // A standalone copy keeps sidecars out and never gives an old CLI
        // the original file, its directory, or any real storage configuration.
        if let Some(sha) = name.strip_suffix(".sb.zst") {
            ensure!(sync::digest(&path)? == sha, "snapshot backup hash mismatch");
            sync::unpack(&path, library_id, &db)?;
        } else if let Some(sha) = name.strip_suffix(".sb") {
            fs::copy(&path, &db)?;
            ensure!(sync::digest(&db)? == sha, "database backup hash mismatch");
        } else {
            bail!("unknown entry in backups directory");
        }
        fs::set_permissions(&db, fs::Permissions::from_mode(0o400))?;
        match SB::open_readonly(&db, &MODEL) {
            Ok(sb) => {
                sb.verify()
                    .map_err(|_| anyhow!("backup verification failed"))?;
                keys.extend(verify_domain(&sb).map_err(|_| anyhow!("invalid backup domain"))?);
            }
            // The pinned Stuffbase revision returns anyhow, not a typed
            // mismatch. Never fall back on corruption, I/O or domain errors.
            Err(e) if e.to_string() == "database schema mismatch" => {
                config.write_new(tmp.path())?;
                keys.extend(
                    legacy_keys(&mut readers, tmp.path(), library_id).map_err(|_| {
                        anyhow!(
                            "cannot verify historical backup; check matching trusted --history-cli"
                        )
                    })?,
                );
            }
            Err(_) => bail!("cannot open backup database"),
        }
        tmp.close()?;
    }
    Ok(keys)
}

struct Reader<'a> {
    cli: &'a Path,
    minor: u8,
}

fn command(cli: &Path, dir: &Path) -> Command {
    let mut cmd = Command::new(cli);
    cmd.env_clear()
        .current_dir(dir)
        .env("TMPDIR", dir)
        .stdin(Stdio::null());
    cmd
}

impl<'a> Reader<'a> {
    fn checked(cli: &'a Path, dir: &Path) -> Result<Self> {
        ensure!(cli.is_absolute(), "expected absolute --history-cli");
        blobs::directory(cli.parent().context("missing CLI directory")?)?;
        let meta = cli.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.mode() & 0o022 == 0 && meta.mode() & 0o111 != 0,
            "expected trusted, non-writable-by-others --history-cli executable"
        );
        let output = command(cli, dir).arg("--version").output()?;
        ensure!(
            output.status.success() && output.stderr.is_empty(),
            "cannot verify --history-cli version"
        );
        let minor = version(&output.stdout).context("expected a trusted YapSB 0.3–0.5 CLI")?;
        Ok(Self { cli, minor })
    }
}

fn version(stdout: &[u8]) -> Option<u8> {
    let version = std::str::from_utf8(stdout).ok()?.strip_prefix("yapsb 0.")?;
    let (minor, patch) = version.strip_suffix('\n')?.split_once('.')?;
    if patch.parse::<u64>().ok()?.to_string() != patch {
        return None;
    }
    match minor {
        "3" => Some(3),
        "4" => Some(4),
        "5" => Some(5),
        _ => None,
    }
}

fn legacy_keys(readers: &mut [Reader<'_>], dir: &Path, id: &str) -> Result<BTreeSet<String>> {
    for (index, reader) in readers.iter().enumerate() {
        let run = |action: &str| {
            let mut cmd = command(reader.cli, dir);
            cmd.arg("-C").arg(dir).arg(action);
            cmd
        };
        let status = run("status").output()?;
        if status.status.code() == Some(1)
            && status.stdout.is_empty()
            && status.stderr == b"Error: database schema mismatch\n"
        {
            continue;
        }
        ensure!(status.status.success() && status.stderr.is_empty());
        let status: Value = strict_json(&status.stdout)?;
        let count = status["entities"]
            .as_u64()
            .context("missing entity count")?;
        ensure!(status == json!({"library_id":id,"provider":"local","entities":count}));
        let verify = run("verify").output()?;
        ensure!(verify.status.success() && verify.stderr.is_empty());
        let verify: Value = strict_json(&verify.stdout)?;
        let blobs = verify["blob_ids"].as_u64().context("missing blob count")?;
        ensure!(
            verify
                == json!({"database":"ok","blob_ids":blobs,
            "storage_checked":false,"originals_checked":false})
        );

        let diagnostics = tempfile::tempfile_in(dir)?;
        let mut child = run("export-jsonl")
            .stdout(Stdio::piped())
            .stderr(diagnostics.try_clone()?)
            .spawn()?;
        let stdout = child.stdout.take().context("missing export stream")?;
        // Drop the pipe and reap the child even on a malformed row. Neither
        // the export nor any child diagnostic may appear in error messages.
        let result = collect(BufReader::new(stdout), reader.minor, count, blobs);
        ensure!(child.wait()?.success() && diagnostics.metadata()?.len() == 0);
        let keys = result?;
        readers.swap(0, index);
        return Ok(keys);
    }
    bail!("no matching history reader")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    id: i64,
    #[serde(rename = "type")]
    kind: String,
    sources: Vec<Value>,
    data: Value,
}

fn collect(mut input: impl BufRead, minor: u8, count: u64, blobs: u64) -> Result<BTreeSet<String>> {
    let mut keys = BTreeSet::new();
    let mut line = Vec::new();
    let mut last = 0;
    for _ in 0..count {
        line.clear();
        input.read_until(b'\n', &mut line)?;
        ensure!(line.last() == Some(&b'\n'), "truncated export");
        let row: Row = strict_json(&line)?;
        ensure!(row.id > last && row.data.is_object(), "invalid export row");
        last = row.id;
        for source in row.sources {
            let original = source.get("original").context("missing original")?;
            if !original.is_null() {
                keys.insert(BlobId::deserialize(original)?.as_str().to_owned());
            }
        }
        let data = row.data;
        match row.kind.as_str() {
            "File" => {
                keys.insert(BlobId::deserialize(&data["blob"])?.as_str().to_owned());
            }
            "FileCollection" => {
                let entries = List::<FileEntry>::deserialize(&data["entries"])?;
                ensure!(!entries.is_empty(), "empty collection");
                for entry in &entries {
                    keys.insert(entry.blob.as_str().to_owned());
                }
            }
            "Writing" => body(&data["body"], &mut keys)?,
            "Email" | "ChatMessage" | "Comment" if minor < 5 => {
                let value = data["message"]
                    .get("body")
                    .context("missing message body")?;
                if !value.is_null() {
                    body(value, &mut keys)?;
                }
            }
            "Chat" if minor == 3 => (),
            "Email" | "ChatMessage" | "Comment" | "Identity" | "Contact" | "Publication" => (),
            _ => bail!("unsupported historical entity"),
        }
    }
    ensure!(
        input.fill_buf()?.is_empty() && keys.len() as u64 == blobs,
        "export count mismatch"
    );
    Ok(keys)
}

fn body(value: &Value, keys: &mut BTreeSet<String>) -> Result<()> {
    for link in markdown::links(value.as_str().context("invalid body")?)? {
        match link.target {
            Target::Blob(blob) => {
                keys.insert(blob.as_str().to_owned());
            }
            Target::Entity(Address::Stored(_)) => (),
            _ => bail!("unresolved historical link"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::DirBuilderExt;

    const ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn only_stable_token_cli_versions() {
        assert_eq!(version(b"yapsb 0.3.1\n"), Some(3));
        assert_eq!(version(b"yapsb 0.4.0\n"), Some(4));
        assert_eq!(version(b"yapsb 0.5.12\n"), Some(5));
        for bad in [
            "0.2.1",
            "0.6.1",
            "0.5.",
            "0.5.01",
            "0.5.0-rc",
            "0.5.0\nextra",
        ] {
            assert_eq!(version(format!("yapsb {bad}\n").as_bytes()), None);
        }
    }

    #[test]
    fn legacy_stream_requires_all_rows_and_complete_keys() -> Result<()> {
        let hash = "ab".repeat(32);
        let [a, b, c, d, e] = ["txt", "jpg", "json", "gif", "md"].map(|s| format!("{hash}.{s}"));
        let mut bytes = Vec::new();
        for row in [
            json!({"id":1,"type":"File","data":{"blob":a},"sources":[{"name":"n","id":"1","path":null,"original":b}]}),
            json!({"id":3,"type":"FileCollection","sources":[],"data":{"entries":{"positioned":[{"position":"-1","value":{"title":"x","blob":c}}]}}}),
            json!({"id":5,"type":"Writing","sources":[],"data":{"body":format!("[d](blob:{d}) `![literal](blob:{hash}.ignore)`")}}),
            json!({"id":6,"type":"ChatMessage","sources":[],"data":{"message":{"body":format!("![e](blob:{e}) [a](blob:{a})")}}}),
        ] {
            serde_json::to_writer(&mut bytes, &row)?;
            bytes.push(b'\n');
        }
        assert_eq!(
            collect(&bytes[..], 4, 4, 5)?,
            BTreeSet::from([a, b, c, d, e])
        );
        for (rows, keys) in [(3, 5), (5, 5), (4, 4), (4, 6)] {
            assert!(collect(&bytes[..], 4, rows, keys).is_err());
        }
        bytes.pop();
        assert!(collect(&bytes[..], 4, 4, 5).is_err());
        Ok(())
    }

    #[test]
    fn union_of_verified_backups_or_error() -> Result<()> {
        let workspace = tempfile::tempdir()?;
        let root = workspace.path();
        assert!(protected(root, ID, &[])?.is_empty());
        let dir = root.join("backups");
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let mut expected = BTreeSet::new();
        for ext in ["txt", "md"] {
            let source = tempfile::tempdir()?;
            let key = format!("{}.{ext}", "bc".repeat(32));
            let row = json!({"id":1,"type":"File","sources":[],"data":{"blob":key}});
            crate::transfer::restore(
                source.path(),
                ID,
                row.to_string().as_bytes(),
                key.as_bytes(),
            )?;
            let db = source.path().join(SB_FILE);
            let backup = if ext == "txt" {
                let dest = dir.join(format!("{}.sb", sync::digest(&db)?));
                fs::copy(db, &dest)?;
                dest
            } else {
                let file = tempfile::NamedTempFile::new_in(&dir)?;
                sync::encode(&db, ID, db.metadata()?.len(), file.as_file())?;
                let dest = dir.join(format!("{}.sb.zst", sync::digest(file.path())?));
                file.persist_noclobber(&dest)?;
                dest
            };
            fs::set_permissions(backup, fs::Permissions::from_mode(0o400))?;
            expected.insert(key);
            assert_eq!(protected(root, ID, &[])?, expected);
        }
        assert!(protected(root, &"b".repeat(32), &[]).is_err());
        fs::create_dir(dir.join("unknown"))?;
        assert!(protected(root, ID, &[]).is_err());
        Ok(())
    }
}
