//! Write-side policy and explicit maintenance for a complete, already bound collection.
use crate::domain::{parent, BlobField, BlobId, Object};
use crate::markdown::{self, Occurrence, Target};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use stuffbase::date_time;
use stuffbase::schema::{Address, Leaf};

/// Only Markdown occurrences, in traversal order, including repeated uses.
pub(crate) fn validate(
    item: &Object,
    mut inspect: impl FnMut(Leaf<'_>) -> Result<()>,
) -> Result<Vec<Occurrence>> {
    match item {
        Object::Identity(i) => {
            ensure!(
                i.namespace.is_some() == i.value.is_some(),
                "Identity.namespace and Identity.value must be supplied together"
            );
            ensure!(
                i.members.is_some() || i.name.is_some() || i.namespace.is_some(),
                "atomic Identity requires a name or account"
            );
        }
        Object::Contact(c) => {
            if c.name.is_none() {
                ensure!(
                    c.aliases.iter().next().is_some() || c.identities.iter().next().is_some(),
                    "Contact requires a name, alias or identity"
                );
            }
        }
        Object::FileCollection(c) => {
            ensure!(!c.entries.is_empty(), "FileCollection requires entries");
            for (i, entry) in c.entries.iter().enumerate() {
                ensure!(
                    !entry.title.trim().is_empty(),
                    "entries[{i}].title cannot be blank"
                );
            }
        }
        Object::Writing(w) => ensure!(!w.body.0.trim().is_empty(), "Writing.body cannot be blank"),
        Object::Post(p) => ensure!(
            p.body.is_some() || !p.attachments.is_empty(),
            "Post requires body or attachments"
        ),
        Object::ChatMessage(m) => {
            ensure!(!m.contents.is_empty(), "ChatMessage requires contents");
            crate::domain::decode_position(m.position.as_str())?;
        }
        Object::File(_) | Object::Email(_) => {}
    }

    let mut result = Ok(());
    item.visit("", &mut |path, leaf| {
        if result.is_ok() {
            result = match leaf {
                Leaf::UInt(n) if n > i64::MAX as u64 => {
                    Err(anyhow::anyhow!("UInt exceeds i64::MAX"))
                }
                Leaf::DateTime(s) if !date_time(s) => Err(anyhow::anyhow!("invalid DateTime")),
                _ => inspect(leaf),
            }
            .with_context(|| path.to_owned());
        }
    });
    result?;
    match item {
        Object::Writing(w) => markdown::links(&w.body.0),
        _ => Ok(Vec::new()),
    }
}

type Items = BTreeMap<i64, Value>;

/// Compare references on the object being edited, not on unrelated owners.
pub fn object_digests(kind: &str, data: &Value) -> Result<BTreeSet<String>> {
    let item = Object::decode(kind, data)?;
    let mut keys = BTreeSet::new();
    let occurrences = validate(&item, |_| Ok(()))?;
    item.visit_blobs(|id| {
        keys.insert(id.as_str().to_owned());
    });
    for occurrence in occurrences {
        if let Target::Blob(id) = occurrence.target {
            keys.insert(id.as_str().to_owned());
        }
    }
    Ok(keys)
}

fn check_link(items: &Items, id: u128, target: &str) -> Result<()> {
    let id = i64::try_from(id)?;
    let mut kind = items
        .get(&id)
        .and_then(|v| v["type"].as_str())
        .with_context(|| format!("missing {target} #{id}"))?;
    while kind != target {
        kind = parent(kind)
            .with_context(|| format!("#{id} is not a {target}"))?
            .1;
    }
    Ok(())
}

// Iterative topological check. Targets outside this graph (e.g. atomic
// members) are terminal; link existence and types have already been checked.
fn check_acyclic(edges: &BTreeMap<u128, BTreeSet<u128>>, relation: &str) -> Result<()> {
    let mut incoming: BTreeMap<_, usize> = edges.keys().map(|&id| (id, 0)).collect();
    for targets in edges.values() {
        for target in targets {
            if let Some(count) = incoming.get_mut(target) {
                *count += 1;
            }
        }
    }
    let mut ready: Vec<_> = incoming
        .iter()
        .filter_map(|(&id, &n)| (n == 0).then_some(id))
        .collect();
    while let Some(id) = ready.pop() {
        for target in &edges[&id] {
            if let Some(count) = incoming.get_mut(target) {
                *count -= 1;
                if *count == 0 {
                    ready.push(*target);
                }
            }
        }
    }
    ensure!(incoming.values().all(|&n| n == 0), "cyclic {relation}");
    Ok(())
}

/// Report every use of an exact key in verified metadata. Do not read the blob store.
pub fn blob_references(sb: &crate::SB<'_>, key: &BlobId) -> Result<Vec<Value>> {
    sb.verify()?;
    let items = sb
        .ids()?
        .into_iter()
        .map(|id| Ok((id, sb.get(id)?)))
        .collect::<Result<Items>>()?;
    let mut references = Vec::new();
    let keys = validate_all_with(&items, |id, kind, blob, field| {
        if blob != key {
            return;
        }
        let (field, position) = match field {
            BlobField::SourceOriginal => ("Base.sources[].original", None),
            BlobField::FileBlob => ("File.blob", None),
            BlobField::EntryBlob(p) => ("FileCollection.entries[].blob", Some(p)),
            BlobField::WritingBody => ("Writing.body", None),
        };
        let mut location = json!({"id":id, "type":kind, "field":field});
        if let Some(p) = position {
            location["position"] = json!(p.to_string());
        }
        references.push(location);
    })
    .map_err(|_| anyhow::anyhow!("domain validation failed during blob reference lookup"))?;
    ensure!(
        keys.contains(key.as_str()) != references.is_empty(),
        "blob references disagree with validated keys"
    );
    Ok(references)
}

/// Validate a final snapshot and return the complete keys required from the blob store.
/// Typed links and Markdown destinations must all be bound at this point.
pub fn validate_all(items: &BTreeMap<i64, Value>) -> Result<BTreeSet<String>> {
    validate_all_with(items, |_, _, _, _| {})
}

// Observe uses before deduplication. Results are only valid if the entire pass succeeds.
fn validate_all_with(
    items: &Items,
    mut observe: impl FnMut(i64, &str, &BlobId, BlobField),
) -> Result<BTreeSet<String>> {
    let mut keys = BTreeSet::new();
    let mut groups = BTreeMap::new();
    let mut replies = BTreeMap::new();
    let mut positions = BTreeSet::new();
    let mut messages = Vec::new();
    let mut has_self = false;
    let mut sources = BTreeSet::new();
    for (&id, row) in items {
        ensure!(
            id > 0 && row["id"].as_i64() == Some(id),
            "invalid object id #{id}"
        );
        let kind = row["type"].as_str().context("missing entity type")?;
        let data = &row["data"];
        let item = Object::decode(kind, data).with_context(|| format!("{kind} #{id}"))?;
        let links = validate(&item, |leaf| match leaf {
            Leaf::Link(target, to) => check_link(items, to, target),
            Leaf::LocalLink(..) => bail!("unresolved link"),
            _ => Ok(()),
        })
        .with_context(|| format!("{kind} #{id}"))?;
        let mut record_blob = |blob: &BlobId, field| {
            keys.insert(blob.as_str().to_owned());
            observe(id, kind, blob, field);
        };
        item.visit_blob_fields(&mut record_blob);
        // Read source keys by reference; omitted parents mean an empty source set.
        if let Ok(entries) = crate::domain::sources(kind, data) {
            for entry in entries {
                ensure!(
                    sources.insert((entry["name"].as_str(), entry["id"].as_str())),
                    "duplicate source key at #{id}"
                );
            }
        }
        for occurrence in links {
            match occurrence.target {
                Target::Blob(blob) => record_blob(&blob, BlobField::WritingBody),
                Target::Entity(Address::Stored(to)) => check_link(items, to, "Base")?,
                _ => bail!("unresolved Markdown reference in #{id}"),
            }
        }
        // All Link IDs are now known to be stored and to fit i64.
        let id = id as u128;
        match item {
            Object::Contact(c) if c.is_self => {
                ensure!(!has_self, "multiple self contacts");
                has_self = true;
            }
            Object::Identity(i) => {
                if let Some(members) = i.members {
                    let mut ids = BTreeSet::new();
                    for member in members.iter() {
                        let target = member.identity.id().context("unbound member")?;
                        ensure!(target != id, "Identity #{id} cannot contain itself");
                        ids.insert(target);
                    }
                    groups.insert(id, ids);
                }
            }
            Object::ChatMessage(m) => {
                let group = m.group.id().context("unbound group")?;
                ensure!(
                    positions.insert((group, m.position.as_str().to_owned())),
                    "occupied message position in group #{group}"
                );
                let creator = m.record.creator.as_ref().and_then(|v| v.id());
                messages.push((id, group, creator));
                if let Some(to) = m.reply_to.and_then(|v| v.id()) {
                    ensure!(
                        items[&(to as i64)]["data"]["group"] == data["group"],
                        "ChatMessage #{id} replies across groups"
                    );
                }
            }
            Object::Post(p) => {
                if let Some(to) = p.reply_to.and_then(|link| link.id()) {
                    ensure!(to != id, "Post #{id} cannot reply to itself");
                    replies.insert(id, BTreeSet::from([to]));
                }
            }
            _ => (),
        }
    }
    check_acyclic(&groups, "Identity membership")?;
    check_acyclic(&replies, "Post.reply_to")?;
    for (id, group, creator) in messages {
        let members = groups
            .get(&group)
            .with_context(|| format!("ChatMessage #{id} requires a group Identity"))?;
        if let Some(author) = creator {
            ensure!(
                members.contains(&author),
                "ChatMessage #{id} creator is not a member of group #{group}"
            );
        }
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_references_preserve_uses_without_disclosing_content() -> Result<()> {
        use crate::domain::{File, FileCollection, Writing, MODEL};
        let mut sb = crate::SB::memory(&MODEL)?;
        let key = "ab".repeat(32) + ".txt";
        let other = "ab".repeat(32) + ".md";
        let sources = json!([
            {"name":"demo", "id":other, "original":key},
            {"name":"demo", "id":"private", "path":"private/path", "original":key}
        ]);
        let file = sb.insert(&serde_json::from_value::<File>(json!({
            "blob":key,
            "content":{"title":"private", "record":{"tags":[other], "base":{"sources":sources}}}
        }))?)?;
        let pages = sb.insert(&serde_json::from_value::<FileCollection>(json!({
            "entries":{"positioned":[
                {"position":"-7", "value":{"title":"first", "blob":key}},
                {"position":"9223372036854775807", "value":{"title":"last", "blob":key}}
            ]}
        }))?)?;
        let body = format!(
            "![image][ref] [text][ref] blob:{other} `[link](blob:{key})`\n\n\
             ```\n[link](blob:{other})\n```\n\n[ref]: blob:{key}"
        );
        let writing = sb.insert(&serde_json::from_value::<Writing>(json!({"body":body}))?)?;
        assert_eq!(crate::verify_domain(&sb)?, BTreeSet::from([key.clone()]));
        assert_eq!(
            blob_references(&sb, &BlobId::parse(&key)?)?,
            vec![
                json!({"id":file,"type":"File","field":"File.blob"}),
                json!({"id":file,"type":"File","field":"Base.sources[].original"}),
                json!({"id":file,"type":"File","field":"Base.sources[].original"}),
                json!({
                    "id":pages, "type":"FileCollection",
                    "field":"FileCollection.entries[].blob", "position":"-7"
                }),
                json!({
                    "id":pages, "type":"FileCollection",
                    "field":"FileCollection.entries[].blob", "position":"9223372036854775807"
                }),
                json!({"id":writing,"type":"Writing","field":"Writing.body"}),
                json!({"id":writing,"type":"Writing","field":"Writing.body"}),
            ]
        );
        assert!(blob_references(&sb, &BlobId::parse(&other)?)?.is_empty());

        // Even an unrelated, structurally valid record can invalidate the whole snapshot.
        sb.insert(&serde_json::from_value::<Writing>(
            json!({"body":"[x](entity:999)"}),
        )?)?;
        assert!(blob_references(&sb, &BlobId::parse(&key)?).is_err());
        assert!(blob_references(&sb, &BlobId::parse(&other)?).is_err());
        Ok(())
    }

    #[test]
    fn date_precision_and_ranges() {
        for s in [
            "2024",
            "2024-02",
            "2024-02-29",
            "--02-29",
            "09:04",
            "01:02:03Z",
            "2021-07-03T12:30:01.002-03:30",
            "12:00+08:00",
        ] {
            assert!(date_time(s), "{s}");
        }
        for s in [
            "",
            "2023-02-29",
            "--04-31",
            "2020-13",
            "2020-1-02",
            "2024T12:00",
            "24:00",
            "12:60",
            "00:00:60",
            "12:12:12.",
            "12:00+00:60",
            "12:00Z+01:00",
        ] {
            assert!(!date_time(s), "{s}");
        }
    }

    #[test]
    fn markdown_occurrences() {
        let a = "ab".repeat(32) + ".jpg";
        let b = "01".repeat(32) + ".png";
        let s = format!("![a][id] [b](blob:{b}) [id] `[x](local)` [link](#top) <a@example.org> <https://example.org>\n\n[id]: blob:{a}");
        let blobs: Vec<_> = markdown::links(&s)
            .unwrap()
            .into_iter()
            .map(|link| match link.target {
                Target::Blob(id) => id.as_str().to_owned(),
                _ => panic!("expected a blob"),
            })
            .collect();
        assert_eq!(blobs, [a.clone(), b, a]);
    }

    #[test]
    fn invalid_destinations() {
        for s in [
            "[x](blob:ab)",
            "![x](./x)",
            "[x](entity:01)",
            "[x][missing]",
            "<img src='x'>",
            "text <a href='x'>x</a>",
            "[x](file:///x)",
            "[x](//host)",
            &format!("[x](blob:{})", "AA".repeat(32) + ".txt"),
            &format!("[x](blob:{})", "aa".repeat(32)),
        ] {
            assert!(markdown::links(s).is_err(), "{s}");
        }
    }
}
