//! Strict package v3 import. Resolve identities against one transaction snapshot.
use crate::{
    domain::{self, BlobId, Object, Source},
    markdown::{self, Target},
    validation,
};
use anyhow::{ensure, Context, Result};
use serde::{
    de::{Error, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};
use stuffbase::{
    schema::{Address, List, Token},
    Database as SB, Writer,
};

#[derive(Debug, Serialize)]
pub struct Receipt {
    pub created: usize,
    pub existing: usize,
    pub dry_run: bool,
    pub bindings: Vec<Binding>,
}
#[derive(Debug, Serialize)]
pub struct Binding {
    pub key: String,
    pub id: i64,
    pub outcome: Outcome,
}
#[derive(Debug, Serialize, PartialEq, Eq)]
pub enum Outcome {
    Created,
    Existing,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    version: u8,
    entities: Vec<Input>,
    #[serde(default)]
    blobs: Vec<Declaration>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    key: Token,
    #[serde(rename = "type")]
    kind: String,
    sources: Vec<Source>,
    data: Value,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    sha256: String,
    size: u64,
    path: String,
    #[serde(default)]
    aliases: Vec<String>,
}

// Value normally silently accepts repeated map keys. Reject them at every depth,
// before selecting the concrete type. v3 has no floating point fields.
struct Strict(Value);

/// Validate the complete tree before selecting a concrete entity variant.
pub fn strict_json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let Strict(value) = serde_json::from_slice(bytes)?;
    ensure!(value.is_object(), "expected a named object");
    Ok(serde_json::from_value(value)?)
}
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(Self(Value::Null))
    }
}
impl<'de> Visitor<'de> for Strict {
    type Value = Self;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a v3 package value")
    }
    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(Self(Value::Null))
    }
    fn visit_bool<E>(self, v: bool) -> Result<Self, E> {
        Ok(Self(v.into()))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Self, E> {
        Ok(Self(v.into()))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Self, E> {
        Ok(Self(v.into()))
    }
    fn visit_str<E>(self, v: &str) -> Result<Self, E> {
        Ok(Self(v.into()))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Self, A::Error> {
        let mut items = Vec::new();
        while let Some(Strict(v)) = a.next_element()? {
            items.push(v);
        }
        Ok(Self(Value::Array(items)))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Self, A::Error> {
        let mut map = serde_json::Map::new();
        while let Some((key, Strict(v))) = a.next_entry::<String, Strict>()? {
            // Serde also accepts positional tuples for structs; require named fields.
            if matches!(key.as_str(), "entities" | "blobs" | "sources")
                && v.as_array()
                    .is_some_and(|xs| xs.iter().any(|x| !x.is_object()))
            {
                return Err(A::Error::custom("expected named objects"));
            }
            if map.insert(key, v).is_some() {
                return Err(A::Error::custom("duplicate field"));
            }
        }
        Ok(Self(Value::Object(map)))
    }
}

fn declarations(entries: Vec<Declaration>) -> Result<BTreeSet<String>> {
    let mut declared = BTreeSet::new();
    let mut digests = BTreeSet::new();
    for entry in entries {
        i64::try_from(entry.size).context("invalid blob size")?;
        ensure!(
            digests.insert(entry.sha256.clone()),
            "duplicate blob declaration"
        );
        for path in std::iter::once(entry.path).chain(entry.aliases) {
            let key = path.rsplit('/').next().context("missing blob key")?;
            let id = BlobId::parse(key)?;
            ensure!(
                entry.sha256 == id.digest() && path == format!("blobs/{}", id.path()),
                "invalid blob path or digest"
            );
            ensure!(declared.insert(key.to_owned()), "duplicate blob path");
        }
    }
    Ok(declared)
}

// The Writer API rolls back on Err. Only this private, typed success marker
// carries a completed preview out; real write/validation errors propagate.
#[derive(Debug)]
struct Preview(Receipt);
impl fmt::Display for Preview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("preview rollback")
    }
}
impl std::error::Error for Preview {}

pub fn import(
    sb: &mut SB<'_>,
    body: &[u8],
    yaml: bool,
    dry_run: bool,
    check: impl Fn(&str) -> Result<()>,
) -> Result<Receipt> {
    let Strict(value) = if yaml {
        serde_saphyr::from_str(std::str::from_utf8(body)?).context("invalid YAML package")?
    } else {
        serde_json::from_slice(body).context("invalid JSON package")?
    };
    ensure!(value.is_object(), "expected package object");
    let package: Package = serde_json::from_value(value)?;
    ensure!(package.version == 3, "expected package version 3");
    let declared = declarations(package.blobs)?;
    sb.transaction(|writer| {
        let mut receipt = apply(writer, package.entities, declared, check)?;
        if dry_run {
            receipt.dry_run = true;
            return Err(Preview(receipt).into());
        }
        Ok(receipt)
    })
    .or_else(|err| err.downcast::<Preview>().map(|p| p.0))
}

type Rows = BTreeMap<i64, Value>;
#[derive(Default)]
struct BlobKeys {
    referenced: BTreeSet<String>,
    needed: BTreeSet<String>,
}
impl BlobKeys {
    fn mark(&mut self, id: &BlobId, new: bool) {
        if new {
            self.needed.insert(id.as_str().to_owned());
        }
        self.referenced.insert(id.as_str().to_owned());
    }
}
struct Candidate {
    binding: Binding,
    object: Object,
    additions: Vec<Value>,
}

fn reserve(rows: &Rows, inputs: Vec<Input>, blobs: &mut BlobKeys) -> Result<Vec<Candidate>> {
    let mut index = BTreeMap::new();
    for (&id, row) in rows {
        for source in domain::sources(row["type"].as_str().context("missing type")?, &row["data"])?
        {
            let key = (
                source["name"].as_str().context("source name")?,
                source["id"].as_str().context("source id")?,
            );
            ensure!(
                index.insert(key, (id, source)).is_none(),
                "ambiguous stored source"
            );
        }
    }
    let mut last = rows.keys().next_back().copied().unwrap_or_default();
    let mut owners = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut keys = BTreeSet::new();
    let mut result = Vec::with_capacity(inputs.len());
    for input in inputs {
        let key = input.key.as_str().to_owned();
        ensure!(keys.insert(key.clone()), "duplicate package key");
        ensure!(!input.sources.is_empty(), "{key}: missing sources");
        let kind = &input.kind;
        ensure!(
            domain::sources(kind, &input.data).is_err(),
            "{key}: sources belong in the envelope"
        );
        let object =
            Object::decode(kind, &input.data).with_context(|| format!("{key}: invalid {kind}"))?;
        let mut owner = None;
        let mut additions = Vec::new();
        for source in input.sources {
            let pair = (source.name.as_str(), source.id.as_str());
            ensure!(
                seen.insert((pair.0.to_owned(), pair.1.to_owned())),
                "{key}: duplicate package source"
            );
            let prior = index.get(&pair);
            if let Some(id) = &source.original {
                blobs.mark(id, prior.is_none());
            }
            let value = serde_json::to_value(&source)?;
            if let Some(&(id, old)) = prior {
                ensure!(
                    owner.replace(id).is_none_or(|x| x == id),
                    "{key}: sources belong to different entities"
                );
                ensure!(rows[&id]["type"] == *kind, "{key}: type differs at #{id}");
                ensure!(old == &value, "{key}: source evidence differs at #{id}");
            } else {
                additions.push(value);
            }
        }
        let (id, outcome) = if let Some(id) = owner {
            ensure!(owners.insert(id), "{key}: multiple entries for #{id}");
            (id, Outcome::Existing)
        } else {
            last = last.checked_add(1).context("entity IDs exhausted")?;
            (last, Outcome::Created)
        };
        result.push(Candidate {
            binding: Binding { key, id, outcome },
            object,
            additions,
        });
    }
    Ok(result)
}

struct Targets<'a> {
    rows: &'a Rows,
    keys: BTreeMap<String, i64>,
    files: BTreeMap<i64, Object>,
}
impl Targets<'_> {
    fn resolve(&self, addr: &Address) -> Result<i64> {
        match addr {
            Address::Local(k) => self
                .keys
                .get(k.as_str())
                .copied()
                .context("unknown package reference"),
            Address::Stored(id) => {
                let id = i64::try_from(*id)?;
                ensure!(
                    self.rows.contains_key(&id),
                    "no pre-existing entity #{id}; use @key for new targets"
                );
                Ok(id)
            }
        }
    }
    fn file(&mut self, id: i64, pos: Option<i64>) -> Result<&BlobId> {
        // Decode an existing collection only once even for many member links.
        if let std::collections::btree_map::Entry::Vacant(e) = self.files.entry(id) {
            let row = self.rows.get(&id).context("expected file target")?;
            e.insert(Object::decode(
                row["type"].as_str().context("missing type")?,
                &row["data"],
            )?);
        }
        let blob = match (&self.files[&id], pos) {
            (Object::File(f), None) => &f.blob,
            (Object::FileCollection(c), Some(p)) => {
                &c.entries.get_at(p).context("unknown file position")?.blob
            }
            _ => anyhow::bail!("expected File or positioned FileCollection member"),
        };
        Ok(blob)
    }
    fn bind(&mut self, object: &mut Object, new: bool, blobs: &mut BlobKeys) -> Result<()> {
        object.resolve(&mut |_, addr| Ok(self.resolve(addr)? as u128))?;
        let links = validation::validate(object, |_| Ok(()))?;
        object.visit_blobs(|id| blobs.mark(id, new));
        let mut edits = Vec::new();
        for link in links {
            match link.target {
                Target::Blob(id) => blobs.mark(&id, new),
                Target::Entity(addr) => {
                    edits.push((link.span, format!("entity:{}", self.resolve(&addr)?)))
                }
                Target::File(addr, pos) => {
                    let blob = self.file(self.resolve(&addr)?, pos)?;
                    edits.push((link.span, format!("blob:{}", blob.as_str())));
                    blobs.mark(blob, new);
                }
            }
        }
        if !edits.is_empty() {
            markdown::rewrite(object.markdown_mut().context("missing body")?, edits)?;
        }
        Ok(())
    }
}

fn merge(mut item: Candidate, rows: &mut Rows) -> Result<(Binding, bool)> {
    let id = item.binding.id;
    let kind = item.object.kind();
    let mut sources = Vec::new();
    if let Some(row) = rows.get_mut(&id) {
        let old = &mut row["data"];
        sources = std::mem::take(domain::sources_mut(kind, old)?);
        let mut prior = Object::decode(kind, old)?;
        if let (Object::Chat(before), Object::Chat(delta)) = (&mut prior, &mut item.object) {
            // Compare everything except the two explicitly additive fields.
            let history = std::mem::take(&mut before.messages);
            let submitted = std::mem::take(&mut delta.messages);
            let members = std::mem::take(&mut before.participants);
            let additions = std::mem::take(&mut delta.participants);
            ensure!(before == delta, "existing content differs at #{id}");
            let mut messages: BTreeMap<_, _> = history.positioned().collect();
            for (p, message) in submitted.positioned() {
                ensure!(
                    messages.insert(p, message).is_none_or(|m| m == message),
                    "Chat #{id}: occupied position {p}"
                );
            }
            delta.messages =
                List::from_positioned(messages.into_iter().map(|(p, m)| (p, m.clone())))
                    .map_err(anyhow::Error::msg)?;
            delta.participants = members.iter().chain(additions.iter()).cloned().collect();
        } else {
            ensure!(prior == item.object, "existing content differs at #{id}");
        }
        *domain::sources_mut(kind, old)? = sources.clone();
    }
    sources.extend(item.additions);
    sources.sort_by_cached_key(Value::to_string);
    let mut data = item.object.to_data()?;
    *domain::sources_mut(kind, &mut data)? = sources;
    let changed = rows.get(&id).is_none_or(|row| row["data"] != data);
    if changed {
        rows.insert(id, json!({"id":id,"type":kind,"data":data}));
    }
    Ok((item.binding, changed))
}

fn apply(
    writer: &mut Writer<'_, '_>,
    inputs: Vec<Input>,
    declared: BTreeSet<String>,
    check: impl Fn(&str) -> Result<()>,
) -> Result<Receipt> {
    let mut rows = writer
        .ids()?
        .into_iter()
        .map(|id| Ok((id, writer.get(id)?)))
        .collect::<Result<Rows>>()?;
    let mut blobs = BlobKeys::default();
    let mut items = reserve(&rows, inputs, &mut blobs)?;
    let mut targets = Targets {
        rows: &rows,
        keys: BTreeMap::new(),
        files: BTreeMap::new(),
    };
    for item in &items {
        let b = &item.binding;
        targets.keys.insert(b.key.clone(), b.id);
        if b.outcome == Outcome::Created
            && matches!(item.object, Object::File(_) | Object::FileCollection(_))
        {
            targets.files.insert(b.id, item.object.clone());
        }
    }
    for item in &mut items {
        targets
            .bind(
                &mut item.object,
                item.binding.outcome == Outcome::Created,
                &mut blobs,
            )
            .with_context(|| item.binding.key.clone())?;
    }
    drop(targets);
    ensure!(
        declared.is_subset(&blobs.referenced),
        "unreferenced blob declaration"
    );
    let mut bindings = Vec::with_capacity(items.len());
    let mut changed = BTreeSet::new();
    for item in items {
        let (b, write) = merge(item, &mut rows)?;
        if write {
            changed.insert(b.id);
        }
        bindings.push(b);
    }
    validation::validate_all(&rows)?;
    for key in blobs.needed {
        check(&key)?;
    }
    for b in &bindings {
        if !changed.contains(&b.id) {
            continue;
        }
        let row = &rows[&b.id];
        let kind = row["type"].as_str().context("missing type")?;
        match b.outcome {
            Outcome::Created => writer.insert_at(b.id, kind, &row["data"])?,
            Outcome::Existing => writer.replace_data(b.id, kind, &row["data"])?,
        }
    }
    let created = bindings
        .iter()
        .filter(|b| b.outcome == Outcome::Created)
        .count();
    Ok(Receipt {
        created,
        existing: bindings.len() - created,
        dry_run: false,
        bindings,
    })
}
