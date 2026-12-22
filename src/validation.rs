//! Write-side policy for a complete, already bound collection. No I/O.
use crate::domain::{parent, Message, Object};
use crate::markdown::{self, Occurrence, Target};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use stuffbase::date_time;
use stuffbase::schema::{Address, Leaf};

/// Only Markdown occurrences, in traversal order, including repeated uses.
pub(crate) fn validate(
    item: &mut Object,
    mut inspect: impl FnMut(Leaf<'_>) -> Result<()>,
) -> Result<Vec<Occurrence>> {
    match item {
        Object::Identity(i) => {
            ensure!(
                i.namespace.is_some() == i.value.is_some(),
                "Identity.namespace and Identity.value must be supplied together"
            );
            ensure!(
                i.name.is_some() || i.namespace.is_some(),
                "Identity requires a name or account"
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
        Object::Publication(p) => ensure!(
            p.writing.is_some() || !p.files.is_empty(),
            "Publication requires writing or files"
        ),
        Object::Comment(c) => require_content(&c.message)?,
        Object::ChatMessage(m) => require_content(&m.message)?,
        Object::File(_) | Object::Email(_) | Object::Chat(_) => {}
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
    match item.markdown_mut() {
        Some(md) => markdown::links(md),
        None => Ok(Vec::new()),
    }
}

fn require_content(m: &Message) -> Result<()> {
    ensure!(
        m.body.is_some() || !m.files.is_empty(),
        "message requires body or files"
    );
    Ok(())
}

type Items = BTreeMap<i64, Value>;

/// Compare references on the object being edited, not on unrelated owners.
pub fn object_digests(kind: &str, data: &Value) -> Result<BTreeSet<String>> {
    let mut item = Object::decode(kind, data)?;
    let mut keys = BTreeSet::new();
    let occurrences = validate(&mut item, |_| Ok(()))?;
    item.visit_blobs(|id| {
        keys.insert(id.as_str().to_owned());
    });
    for link in occurrences {
        if let Target::Blob(id) = link.target {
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

/// Validate a final snapshot and return the complete keys required from the blob store.
/// Typed links and Markdown destinations must all be bound at this point.
pub fn validate_all(items: &BTreeMap<i64, Value>) -> Result<BTreeSet<String>> {
    let mut keys = BTreeSet::new();
    let mut owners = BTreeMap::new();
    let mut participants = BTreeSet::new();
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
        let mut item = Object::decode(kind, data).with_context(|| format!("{kind} #{id}"))?;
        let links = validate(&mut item, |leaf| match leaf {
            Leaf::Link(target, to) => check_link(items, to, target),
            Leaf::LocalLink(..) => bail!("unresolved link"),
            _ => Ok(()),
        })
        .with_context(|| format!("{kind} #{id}"))?;
        item.visit_blobs(|id| {
            keys.insert(id.as_str().to_owned());
        });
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
                Target::Blob(id) => {
                    keys.insert(id.as_str().to_owned());
                }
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
            Object::Chat(c) => {
                for p in c.participants.iter() {
                    participants.insert((id, p.id().context("unbound participant")?));
                }
                for link in &c.messages {
                    let message = link.id().context("unbound message")?;
                    ensure!(
                        owners.insert(message, id).is_none(),
                        "ChatMessage #{message} has multiple positions"
                    );
                }
            }
            Object::ChatMessage(m) => {
                let creator = m.message.record.creator.as_ref().and_then(|v| v.id());
                messages.push((id, creator, m.reply_to.and_then(|v| v.id())));
            }
            Object::Comment(c) => {
                if let Some(to) = c.reply_to.and_then(|v| v.id()) {
                    ensure!(
                        items[&(to as i64)]["data"]["publication"] == data["publication"],
                        "Comment #{id} replies across publications"
                    );
                }
            }
            _ => (),
        }
    }
    for (id, creator, reply) in messages {
        let chat = owners
            .get(&id)
            .with_context(|| format!("ChatMessage #{id} has no Chat"))?;
        if let Some(author) = creator {
            ensure!(
                participants.contains(&(*chat, author)),
                "ChatMessage #{id} creator is not a participant of Chat #{chat}"
            );
        }
        if let Some(to) = reply {
            ensure!(
                owners.get(&to) == Some(chat),
                "ChatMessage #{id} replies across chats"
            );
        }
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::Target;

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
            .map(|x| match x.target {
                Target::Blob(h) => h.as_str().to_owned(),
                _ => panic!(),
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
