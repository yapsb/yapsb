//! Explicit, isolated exchange with old exports. Never part of the read API.
use crate::{
    config::Config,
    domain::{self, BlobId, MODEL},
    validation,
};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufRead, Write},
    path::Path,
};
use stuffbase::Database as SB;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    id: i64,
    #[serde(rename = "type")]
    kind: String,
    data: Value,
    sources: Vec<Value>,
}

pub fn check_id(id: &str) -> Result<()> {
    ensure!(
        id.len() == 32 && id.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')),
        "invalid library ID"
    );
    Ok(())
}

// Stage the database out of sight. The config is the activation marker and
// is installed last. Never replace a failed or pre-existing workspace.
fn initialize(
    root: &Path,
    id: &str,
    populate: impl FnOnce(&mut SB<'_>) -> Result<()>,
) -> Result<()> {
    check_id(id)?;
    ensure!(
        root.symlink_metadata()?.is_dir() && fs::read_dir(root)?.next().is_none(),
        "expected an empty workspace directory"
    );
    let tmp = tempfile::tempdir_in(root)?;
    let path = tmp.path().join(crate::SB_FILE);
    let mut sb = SB::create(&path, &MODEL)?;
    populate(&mut sb)?;
    sb.verify()?;
    drop(sb);
    File::open(&path)?.sync_all()?;
    fs::hard_link(&path, root.join(crate::SB_FILE))?;
    tmp.close()?;
    Config::local(id)?.write_new(root)
}

pub fn init(root: &Path, id: &str) -> Result<()> {
    initialize(root, id, |_| Ok(()))
}

pub fn restore(
    root: &Path,
    id: &str,
    input: impl BufRead,
    inventory: impl BufRead,
) -> Result<usize> {
    // The independently audited list is input to the offline restore only.
    // It is not a lookup table and is never installed in the workspace.
    let mut known = BTreeSet::new();
    for line in inventory.lines() {
        let value = line?;
        BlobId::parse(&value)?;
        ensure!(known.insert(value), "duplicate inventory entry");
    }
    let mut rows = BTreeMap::new();
    for (i, line) in input.lines().enumerate() {
        let line = line?;
        ensure!(
            line.trim_start().starts_with('{'),
            "invalid object at line {}",
            i + 1
        );
        let Row {
            id,
            kind,
            data,
            sources,
        } = crate::import::strict_json(line.as_bytes())
            .with_context(|| format!("invalid row {}", i + 1))?;
        ensure!(id > 0 && !rows.contains_key(&id), "duplicate or invalid ID");
        let mut data = domain::normalize(&kind, data)?;
        let current = domain::sources_mut(&kind, &mut data)?;
        ensure!(current.is_empty(), "sources must be supplied only once");
        *current = sources;
        let data = domain::normalize(&kind, data)?;
        rows.insert(id, json!({"id":id,"type":kind,"data":data}));
    }
    let required = validation::validate_all(&rows)?;
    ensure!(
        required.is_subset(&known),
        "inventory is missing referenced originals"
    );
    initialize(root, id, |sb| {
        sb.transaction(|tx| {
            for (&id, row) in &rows {
                tx.insert_at(id, row["type"].as_str().unwrap(), &row["data"])?;
            }
            Ok(())
        })
    })?;
    Ok(rows.len())
}

/// Reproduce the old envelope for independent semantic comparison only.
pub fn export(sb: &SB<'_>, mut out: impl Write) -> Result<()> {
    for id in sb.ids()? {
        let mut row = sb.get(id)?;
        let kind = row["type"].as_str().context("missing type")?.to_owned();
        let mut current = kind.as_str();
        let mut parent = &mut row["data"];
        loop {
            let (field, ty) = domain::parent(current).context("missing base")?;
            if ty == "Base" {
                let mut base = parent
                    .as_object_mut()
                    .context("bad parent")?
                    .remove(field)
                    .context("missing base data")?;
                let mut sources = base["sources"].take();
                sources
                    .as_array_mut()
                    .context("bad sources")?
                    .sort_by(|a, b| {
                        (a["name"].as_str(), a["id"].as_str())
                            .cmp(&(b["name"].as_str(), b["id"].as_str()))
                    });
                row["sources"] = sources;
                break;
            }
            parent = &mut parent[field];
            current = ty;
        }
        serde_json::to_writer(&mut out, &row)?;
        writeln!(out)?;
    }
    out.flush()?;
    Ok(())
}
