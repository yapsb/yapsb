//! YapSB owns the workspace, writes and listener. Stuffbase owns the entire read protocol.
#![forbid(unsafe_code)]
use anyhow::{ensure, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
};
use stuffbase::Database as SB;
use yapsb::{
    blobs::{
        cleanup::{self, Operation},
        BlobStore,
    },
    config::Config,
    domain::{self, MODEL},
    import, repository,
    sync::{self, Store},
    transfer, verify_domain,
};

mod help;
mod preview;
mod thread;

#[derive(Parser)]
#[command(
    version,
    about = "Yet Another Personal Stuffbase",
    disable_help_subcommand = true,
    after_help = help::TOPICS
)]
struct Cli {
    /// Workspace directory. Defaults to ~/.yapsb, never the current directory.
    #[arg(short = 'C', long)]
    directory: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Json,
    Yaml,
}

#[derive(Subcommand)]
enum Command {
    /// Show command usage or the offline manual.
    #[command(after_help = help::TOPICS)]
    Help {
        /// Command name, model, practices or guide.
        topic: Option<String>,
        /// Type, Type.field or guide name.
        item: Option<String>,
    },
    /// Initialize a new private directory or an empty existing one.
    Init,
    /// Show the library ID, entity count and storage provider.
    Status {
        /// Compare the working copy with its baseline and configured repository.
        #[arg(long)]
        check: bool,
    },
    /// Restore only if the working database is absent. Never create an empty library.
    Bootstrap,
    /// Validate database integrity and business rules. --originals reads the actual bytes.
    Verify {
        #[arg(long)]
        originals: bool,
        /// Check every referenced physical key exists without downloading original bytes.
        #[arg(long, conflicts_with = "originals")]
        storage: bool,
    },
    /// Serve the standard Stuffbase API. The host gateway must authenticate users.
    Serve {
        #[arg(long, conflicts_with = "port", required_unless_present = "port")]
        socket: Option<PathBuf>,
        /// Unauthenticated loopback, for synthetic development data only.
        #[arg(long)]
        port: Option<u16>,
        /// Opt into shared saved queries in a private, dedicated state directory.
        #[arg(long)]
        saved_queries: Option<PathBuf>,
    },
    /// Answer SCGI previews (one on stdin/stdout by default). Requires -C and an authenticating gateway.
    PreviewScgi {
        /// Serve a private Unix listener on stdin with N workers (Linux, 1–8).
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(1..=8))]
        workers: Option<u8>,
    },
    /// Validate and apply a v3 package. Use - for stdin.
    Import {
        file: PathBuf,
        #[arg(long, value_enum, default_value = "json")]
        format: Format,
        #[arg(long)]
        dry_run: bool,
    },
    /// Create an unsourced local object from {type,data}.
    Local { file: PathBuf },
    /// Replace an unsourced local object without changing its ID or type.
    Replace { id: i64, file: PathBuf },
    /// Read one entity by its library ID.
    Get { id: i64 },
    /// Show the root and complete reply tree containing this Post ID (parent first).
    Thread { id: i64 },
    /// Run a Stuffbase JSON query. Use - for stdin.
    Query { file: PathBuf },
    /// Look up an entity ID by source name and ID, or return null.
    Source { name: String, id: String },
    /// Store one original through the configured provider. Use --ext for stdin.
    Put {
        file: PathBuf,
        #[arg(long)]
        ext: Option<String>,
    },
    /// Write verified bytes to stdout, never via the web listener.
    Cat { blob_id: String },
    /// List exact references to a full hash.ext in the working database only.
    Refs { blob_id: String },
    /// Remove one unreferenced original after independent verified backup. Requires -C.
    Rm {
        blob_id: String,
        /// Confirm exclusive access, no staged imports and all consumers accounted for.
        #[arg(long, required = true)]
        single_writer: bool,
        /// New private recovery directory outside the workspace and repository.
        #[arg(long)]
        backup_dir: PathBuf,
        #[command(flatten)]
        scope: Protection,
    },
    /// Review unreferenced originals. Without --apply this never deletes anything.
    Gc {
        /// Apply only a previously reviewed, unchanged plan. Requires -C.
        #[arg(long, requires_all = ["plan", "single_writer", "backup_dir"])]
        apply: bool,
        /// Digest from a prior read-only gc, not a list of arbitrary paths.
        #[arg(long, requires = "apply")]
        plan: Option<String>,
        /// Confirm exclusive access, no staged imports and all consumers accounted for.
        #[arg(long, requires = "apply")]
        single_writer: bool,
        /// New private recovery directory outside the workspace and repository.
        #[arg(long, requires = "apply")]
        backup_dir: Option<PathBuf>,
        #[command(flatten)]
        scope: Protection,
    },
    /// Export a comparison stream; no original bytes.
    ExportJsonl,
    /// Rebuild from a trusted offline export in an empty directory.
    RestoreJsonl {
        file: PathBuf,
        #[arg(long)]
        library_id: String,
        #[arg(long)]
        inventory: PathBuf,
    },
    /// Publish the configured repository snapshot, or a separate pinned backup.
    Push {
        #[arg(long)]
        store: Option<PathBuf>,
        /// Confirm exclusive access across all rclone writers for this operation.
        #[arg(long, conflicts_with = "store")]
        single_writer: bool,
        /// First 0.6 publication only: verify the pinned predecessor using a trusted 0.5 CLI.
        #[arg(
            long,
            requires = "single_writer",
            conflicts_with = "store",
            value_name = "ABSOLUTE_OLD_CLI"
        )]
        upgrade_with: Option<PathBuf>,
    },
    /// Pull the configured snapshot, or restore a pinned backup to a NEW workspace.
    Pull {
        #[arg(long, conflicts_with = "remote", requires_all=["library_id","snapshot"])]
        store: Option<PathBuf>,
        #[arg(long, requires_all=["rclone_config","library_id","snapshot"])]
        remote: Option<String>,
        #[arg(long, requires = "remote")]
        rclone_config: Option<PathBuf>,
        #[arg(long, requires = "snapshot")]
        library_id: Option<String>,
        #[arg(long, requires = "library_id")]
        snapshot: Option<String>,
    },
}

#[derive(clap::Args)]
struct Protection {
    /// Additional restored workspace whose local references must be protected (repeatable).
    #[arg(long, value_name = "DIR")]
    protect: Vec<PathBuf>,
    /// Trusted absolute old CLI for incompatible local backups (repeatable).
    #[arg(long, value_name = "OLD_CLI")]
    history_cli: Vec<PathBuf>,
}

fn input(path: &Path) -> Result<Box<dyn Read>> {
    if path == Path::new("-") {
        Ok(Box::new(io::stdin()))
    } else {
        Ok(Box::new(File::open(path)?))
    }
}
fn bytes(path: &Path) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    input(path)?
        .take(64 * 1024 * 1024 + 1)
        .read_to_end(&mut buf)?;
    ensure!(buf.len() <= 64 * 1024 * 1024, "input exceeds 64 MiB");
    Ok(buf)
}
fn output(value: impl serde::Serialize) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &value)?;
    writeln!(out)?;
    Ok(())
}
fn local(sb: &mut SB<'_>, file: &Path, replace: Option<i64>, blobs: &BlobStore) -> Result<i64> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        r#type: String,
        data: Value,
    }
    let Input { r#type: kind, data } = import::strict_json(&bytes(file)?)?;
    let data = domain::normalize(&kind, data)?;
    ensure!(
        domain::sources(&kind, &data)?.is_empty(),
        "local edits cannot assign sources"
    );
    sb.transaction(|w| {
        let mut items = std::collections::BTreeMap::new();
        for id in w.ids()? {
            items.insert(id, w.get(id)?);
        }
        let mut before = std::collections::BTreeSet::new();
        let id = if let Some(id) = replace {
            let old = items.get(&id).context("unknown ID")?;
            ensure!(
                old["type"] == kind && domain::sources(&kind, &old["data"])?.is_empty(),
                "local edits require the same unsourced type"
            );
            before = yapsb::validation::object_digests(&kind, &old["data"])?;
            w.replace_data(id, &kind, &data)?;
            id
        } else {
            w.insert_data(&kind, &data)?
        };
        items.insert(id, w.get(id)?);
        yapsb::validation::validate_all(&items)?;
        for digest in yapsb::validation::object_digests(&kind, &data)?.difference(&before) {
            blobs.verify(digest)?;
        }
        Ok(id)
    })
}

fn serve(
    sb: SB<'_>,
    socket: Option<PathBuf>,
    port: Option<u16>,
    saved: Option<stuffbase::SavedQueries>,
) -> Result<()> {
    let mut api = sb.read_api();
    if let Some(store) = &saved {
        api = api.with_saved(store);
    }
    let server = if let Some(socket) = socket {
        ensure!(
            matches!(socket.symlink_metadata(),Err(e) if e.kind()==io::ErrorKind::NotFound),
            "socket path already exists"
        );
        tiny_http::Server::http_unix(&socket).map_err(anyhow::Error::from_boxed)?
    } else {
        tiny_http::Server::http((std::net::Ipv4Addr::LOCALHOST, port.context("missing port")?))
            .map_err(anyhow::Error::from_boxed)?
    };
    let addr = server.server_addr().to_string();
    println!("{}{addr}", if port.is_some() { "http://" } else { "unix:" });
    io::stdout().flush()?;
    for req in server.incoming_requests() {
        if port.is_some()
            && (!req
                .headers()
                .iter()
                .any(|h| h.field.equiv("Host") && h.value.as_str() == addr)
                || req.headers().iter().any(|h| {
                    h.field.equiv("Origin") && h.value.as_str() != format!("http://{addr}")
                }))
        {
            let _ = req.respond(tiny_http::Response::empty(403));
            continue;
        }
        let _ = api.respond(req);
    }
    Ok(())
}

fn main() -> Result<()> {
    let Cli {
        directory: root,
        command,
    } = Cli::parse();
    if let Command::Help { topic, item } = command {
        return help::show(topic.as_deref(), item.as_deref());
    }
    if let Command::PreviewScgi { workers } = command {
        let root = root
            .as_deref()
            .context("preview-scgi requires explicit -C DIR")?;
        return preview::run(root, workers);
    }
    if matches!(
        command,
        Command::Rm { .. } | Command::Gc { apply: true, .. }
    ) {
        ensure!(
            root.is_some(),
            "destructive maintenance requires explicit -C DIR"
        );
    }
    let root = if let Some(path) = root {
        std::path::absolute(path)?
    } else {
        let home = PathBuf::from(std::env::var_os("HOME").context("missing HOME; use -C")?);
        ensure!(home.is_absolute(), "expected an absolute HOME");
        home.join(".yapsb")
    };
    match command {
        Command::Rm {
            blob_id,
            single_writer,
            backup_dir,
            scope,
        } => {
            ensure!(single_writer, "exclusive writer confirmation required");
            return output(cleanup::run(
                &root,
                Operation::Remove {
                    key: &blob_id,
                    backup: &backup_dir,
                },
                &scope.protect,
                &scope.history_cli,
            )?);
        }
        Command::Gc {
            apply,
            plan,
            single_writer,
            backup_dir,
            scope,
        } => {
            let op = match (apply, plan.as_deref(), single_writer, backup_dir.as_deref()) {
                (false, None, false, None) => Operation::Review,
                (true, Some(plan), true, Some(backup)) => Operation::Apply { plan, backup },
                _ => anyhow::bail!(
                    "gc deletion requires --apply --plan HASH --single-writer --backup-dir DIR"
                ),
            };
            return output(cleanup::run(&root, op, &scope.protect, &scope.history_cli)?);
        }
        Command::Pull {
            store,
            remote,
            rclone_config,
            library_id: Some(library_id),
            snapshot: Some(snapshot),
        } => {
            let backend = match store {
                Some(path) => Store::Local(path),
                None => Store::Rclone {
                    remote: remote.context("missing remote")?,
                    config: rclone_config.context("missing config")?,
                },
            };
            return output(sync::pull(&root, &backend, &library_id, &snapshot)?);
        }
        Command::Init => {
            use std::os::unix::fs::DirBuilderExt;
            if !root.try_exists()? {
                fs::DirBuilder::new().mode(0o700).create(&root)?;
            }
            let mut id = [0u8; 16];
            File::open("/dev/urandom")?.read_exact(&mut id)?;
            let id = hex::encode(id);
            transfer::init(&root, &id)?;
            return output(json!({"library_id":id}));
        }
        Command::RestoreJsonl {
            file,
            library_id,
            inventory,
        } => {
            let n = transfer::restore(
                &root,
                &library_id,
                BufReader::new(input(&file)?),
                BufReader::new(File::open(inventory)?),
            )?;
            return output(json!({"library_id":library_id,"restored":n}));
        }
        _ => (),
    }
    ensure!(
        root.symlink_metadata()?.is_dir(),
        "expected a YapSB workspace"
    );
    // The directory lock covers local mutation and snapshot changes. The
    // server holds a separate inode lease while serving a particular copy.
    let lock = File::open(&root)?;
    let startup = matches!(command, Command::Serve { .. } | Command::Bootstrap);
    let write = matches!(
        command,
        Command::Import { .. }
            | Command::Local { .. }
            | Command::Replace { .. }
            | Command::Put { .. }
            | Command::Push { .. }
            | Command::Pull { .. }
    );
    if write || (startup && !repository::has_database(&root)?) {
        fs2::FileExt::try_lock_exclusive(&lock)?
    } else {
        fs2::FileExt::try_lock_shared(&lock)?
    }
    let config = Config::load(&root)?;
    let id = &config.library_id;
    let path = root.join(yapsb::SB_FILE);
    match command {
        Command::Status { check: true } => return output(repository::check(&root, &config)?),
        Command::Push {
            store: None,
            single_writer,
            upgrade_with,
        } => {
            return output(repository::push(
                &root,
                &config,
                single_writer,
                upgrade_with.as_deref(),
            )?)
        }
        Command::Push {
            store: Some(store), ..
        } => return output(sync::push(&root, &Store::Local(store))?),
        Command::Pull {
            store: None,
            remote: None,
            library_id: None,
            snapshot: None,
            ..
        } => return output(repository::pull(&root, &config)?),
        Command::Pull { .. } => anyhow::bail!("specify both a snapshot source and its receipt"),
        _ => (),
    }
    if startup && !repository::has_database(&root)? {
        let receipt = repository::pull(&root, &config)?;
        if matches!(command, Command::Bootstrap) {
            return output(receipt);
        }
    }
    ensure!(
        repository::has_database(&root)?,
        "no working database; use pull or bootstrap"
    );
    let _reference_lock = if matches!(
        command,
        Command::Local { .. }
            | Command::Replace { .. }
            | Command::Import { .. }
            | Command::Put { .. }
    ) {
        config.reference_lock(&root)?
    } else {
        None
    };
    let mut sb = if write && !matches!(command, Command::Put { .. }) {
        SB::open(&path, &MODEL)?
    } else {
        SB::open_readonly(&path, &MODEL)?
    };
    match command {
        Command::Serve {
            socket,
            port,
            saved_queries,
        } => {
            let saved = saved_queries
                .map(|dir| -> Result<_> {
                    use std::os::unix::fs::MetadataExt;
                    let meta = dir.symlink_metadata()?;
                    ensure!(
                        dir.is_absolute() && meta.is_dir() && meta.mode() & 0o077 == 0,
                        "expected a private absolute saved queries directory"
                    );
                    ensure!(
                        !dir.canonicalize()?.starts_with(root.canonicalize()?),
                        "saved queries must be outside the library"
                    );
                    stuffbase::SavedQueries::open(dir.join(format!("{id}.sqlite")))
                })
                .transpose()?;
            let lease = File::open(&path)?;
            fs2::FileExt::try_lock_shared(&lease)?;
            drop(lock);
            serve(sb, socket, port, saved)
        }
        Command::Bootstrap => output(json!({"installed":false,"library_id":id})),
        Command::Status { check: false } => {
            output(json!({"library_id":id,"entities":sb.ids()?.len(),"provider":config.provider()}))
        }
        Command::Verify { originals, storage } => {
            sb.verify()?;
            let needed = verify_domain(&sb)?;
            if originals {
                let b = config.store(&root)?;
                for hash in &needed {
                    b.verify(hash)?;
                }
            }
            if storage {
                config.store(&root)?.verify_storage(&needed)?;
            }
            output(
                json!({"database":"ok","blob_ids":needed.len(),"storage_checked":storage,"originals_checked":originals}),
            )
        }
        Command::ExportJsonl => transfer::export(&sb, io::BufWriter::new(io::stdout().lock())),
        Command::Get { id } => output(sb.get(id)?),
        Command::Thread { id } => output(thread::load(&sb, id)?),
        Command::Refs { blob_id } => {
            let key = domain::BlobId::parse(&blob_id)?;
            let refs = yapsb::validation::blob_references(&sb, &key)?;
            output(json!({"blob":key,"scope":"working_database","references":refs}))
        }
        Command::Query { file } => output(sb.query(serde_json::from_slice(&bytes(&file)?)?)?),
        Command::Source { name, id } => {
            let query = json!({"class":"Base","filters":[{"field":"Base.sources","member":[{"field":"Base.sources[].name","op":"eq","value":name},{"field":"Base.sources[].id","op":"eq","value":id}]}],"limit":1});
            let result = sb.query(serde_json::from_value(query)?)?;
            output(&result["items"][0]["id"])
        }
        Command::Import {
            file,
            format,
            dry_run,
        } => {
            let b = config.store(&root)?;
            output(import::import(
                &mut sb,
                &bytes(&file)?,
                matches!(format, Format::Yaml),
                dry_run,
                |digest| b.verify(digest),
            )?)
        }
        Command::Local { file } => output(local(&mut sb, &file, None, &config.store(&root)?)?),
        Command::Replace { id, file } => {
            output(local(&mut sb, &file, Some(id), &config.store(&root)?)?)
        }
        Command::Put { file, ext } => {
            let ext = ext
                .or_else(|| file.extension()?.to_str().map(str::to_ascii_lowercase))
                .unwrap_or_else(|| "bin".to_owned());
            output(config.store(&root)?.put_reader(input(&file)?, &ext)?)
        }
        Command::Cat { blob_id } => {
            let mut data = config.store(&root)?.open_verified(&blob_id)?;
            io::copy(&mut data, &mut io::stdout().lock())?;
            Ok(())
        }
        Command::Help { .. }
        | Command::Gc { .. }
        | Command::Rm { .. }
        | Command::PreviewScgi { .. }
        | Command::Push { .. }
        | Command::Pull { .. }
        | Command::Init
        | Command::RestoreJsonl { .. }
        | Command::Status { check: true } => unreachable!(),
    }
}
