//! Private domain and write policy. All storage and read APIs belong to Stuffbase.
pub mod blobs;
pub mod config;
pub mod domain;
mod history;
pub mod import;
pub mod markdown;
pub mod repository;
pub mod sync;
pub mod transfer;
pub mod validation;

use anyhow::Result;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
pub use stuffbase::Database as SB;

/// Native Stuffbase workspace file, distinct from a legacy SQLite file.
pub const SB_FILE: &str = "library.sb";

/// Explicit maintenance only. Never runs on the web read path.
pub fn verify_domain(sb: &SB<'_>) -> Result<BTreeSet<String>> {
    let items = sb
        .ids()?
        .into_iter()
        .map(|id| Ok((id, sb.get(id)?)))
        .collect::<Result<BTreeMap<i64, Value>>>()?;
    validation::validate_all(&items)
}
