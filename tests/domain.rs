use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use stuffbase::{
    schema::{Address, Describe, Leaf, Shape},
    Database as SB,
};
use yapsb::{
    domain::{normalize, sources, sources_mut, BlobId, File, Identity, Markdown, Object, MODEL},
    markdown::{self, Target},
    validation::validate_all,
};

fn item(id: i64, kind: &str, data: Value) -> (i64, Value) {
    (
        id,
        json!({"id":id,"type":kind,"data":normalize(kind,data).unwrap()}),
    )
}

#[test]
fn schema_lowers_scalars_and_inherits_source_uniqueness() -> Result<()> {
    assert_eq!(BlobId::SHAPE, Shape::Atom("Token"));
    assert_eq!(Markdown::SHAPE, Shape::Atom("Text"));
    let hash = "ab".repeat(32) + ".txt";
    let mut data = normalize("File", json!({"blob":hash}))?;
    assert_eq!(data["resource"]["record"]["base"]["sources"], json!([]));
    let source = json!({"name":"stage","id":"demo/stage/file","original":hash});
    sources_mut("File", &mut data)?.push(source.clone());
    let data = normalize("File", data)?;
    assert_eq!(sources("File", &data)?[0]["path"], Value::Null);
    let file: File = serde_json::from_value(data.clone())?;
    let mut paths = vec![];
    file.visit("", &mut |path, leaf| {
        if let Leaf::Token(key) = leaf {
            if key != hash {
                return;
            }
            paths.push(path.to_string());
        }
    });
    assert_eq!(paths, ["resource.record.base.sources[0].original", "blob"]);
    let mut sb = SB::memory(&MODEL)?;
    let id = sb.insert(&file)?;
    assert_eq!(sb.get(id)?["data"], data);
    let other: Identity =
        serde_json::from_value(json!({"name":"灯光组","base":{"sources":[source]}}))?;
    assert!(sb.insert(&other).is_err());
    Ok(())
}

#[test]
fn rejects_malformed_values_before_binding() {
    let source = json!({"name":"stage","id":"demo/stage/1"});
    for (kind, value) in [
        ("Base", json!({})),
        ("Identity", json!({"namespace":"stage"})),
        ("Contact", json!({"is_self":true})),
        ("Contact", json!({"name":"a","birthday":"2023-02-29"})),
        ("File", json!({"blob":"01"})),
        ("File", json!({"blob":"AF".repeat(32)})),
        ("FileCollection", json!({"entries":[]})),
        (
            "FileCollection",
            json!({"entries":[{"blob":"00".repeat(32) + ".txt","title":" \n"}]}),
        ),
        ("Writing", json!({"body":" "})),
        ("Publication", json!({})),
        ("Publication", json!({"writing":"1","likes":u64::MAX})),
        ("ChatMessage", json!({})),
        ("Comment", json!({"publication":"1"})),
        ("Email", json!({"message":{"body":"<img>"}})),
        ("Email", json!({"to":[1]})),
        ("Chat", json!({"name":" x"})),
        ("Chat", json!({"extra":false})),
        ("Chat", json!({"base":[[]]})),
        ("Chat", json!({"messages":{"deferred":true}})),
        ("Chat", json!({"base":{"sources":[source,source]}})),
        (
            "Chat",
            json!({"base":{"sources":[source,{"name":"stage","id":"demo/stage/1","path":"x"}]}}),
        ),
    ] {
        assert!(normalize(kind, value.clone()).is_err(), "{kind} {value}");
    }
}

#[test]
fn bind_only_typed_links_and_parsed_destinations() -> Result<()> {
    let data = json!({"message":{"record":{"creator":"@actor"},"body":"`[x](file:@f)` [![图](file:@f)](entity:@actor)"}});
    let mut object = Object::parse("Email", &data)?;
    object.resolve(&mut |kind, addr| {
        assert_eq!(kind, "Identity");
        assert!(matches!(addr,Address::Local(k) if k.as_str()=="actor"));
        Ok(5)
    })?;
    let body = object.markdown_mut().unwrap();
    let hash = "de".repeat(32) + ".png";
    let edits = markdown::links(body)?
        .into_iter()
        .map(|o| {
            (
                o.span,
                match o.target {
                    Target::Entity(_) => "entity:5".into(),
                    Target::File(_, None) => format!("blob:{hash}"),
                    _ => panic!(),
                },
            )
        })
        .collect();
    markdown::rewrite(body, edits)?;
    let out = object.to_data()?;
    assert_eq!(out["message"]["record"]["creator"], "5");
    assert_eq!(
        out["message"]["body"],
        format!("`[x](file:@f)` [![图](blob:{hash})](entity:5)")
    );
    Ok(())
}

#[test]
fn snapshot_checks_chat_ownership_participants_and_reply_scope() -> Result<()> {
    let mut items = BTreeMap::from([
        item(
            1,
            "ChatMessage",
            json!({"message":{"body":"x","record":{"creator":"3"}}}),
        ),
        item(
            2,
            "ChatMessage",
            json!({"message":{"body":" "},"reply_to":"1"}),
        ),
        item(3, "Identity", json!({"name":"灯光组"})),
        item(
            4,
            "Chat",
            json!({"messages":{"positioned":[{"position":"-1","value":"1"},{"position":"9","value":"2"}]},"participants":["3"]}),
        ),
    ]);
    validate_all(&items)?;
    for (field, replacement) in [
        ("messages", json!(["1"])),
        ("messages", json!(["1", "2", "1"])),
        ("participants", json!([])),
        ("participants", json!(["1"])),
    ] {
        let mut bad = items.clone();
        bad.get_mut(&4).unwrap()["data"][field] = replacement;
        assert!(validate_all(&bad).is_err());
    }
    items.get_mut(&4).unwrap()["data"]["messages"] = json!(["1"]);
    items.extend([item(5, "Chat", json!({"messages":["2"]}))]);
    assert!(validate_all(&items).is_err());
    Ok(())
}

#[test]
fn snapshot_collects_every_blob_and_checks_cross_links() -> Result<()> {
    let [original, file, entry, inline] =
        ["txt", "jpg", "png", "bin"].map(|ext| format!("{}.{ext}", "ab".repeat(32)));
    let items = BTreeMap::from([
        item(
            1,
            "File",
            json!({"blob":file,"resource":{"record":{"base":{"sources":[{"name":"stage","id":"demo/stage/1","original":original}]}}}}),
        ),
        item(
            2,
            "FileCollection",
            json!({"entries":[{"blob":entry,"title":"道具表"}]}),
        ),
        item(
            3,
            "Writing",
            json!({"body":format!("[x](entity:1) ![图](blob:{inline})"),"tags":["ab".repeat(32) + ".other"]}),
        ),
        item(
            4,
            "Publication",
            json!({"writing":"3","files":[{"resource":"1"},{"resource":"2"}]}),
        ),
        item(
            5,
            "Comment",
            json!({"publication":"4","message":{"body":"x"}}),
        ),
        item(6, "Contact", json!({"name":"甲","is_self":true})),
        item(7, "Publication", json!({"writing":"3"})),
    ]);
    assert_eq!(
        validate_all(&items)?,
        BTreeSet::from([original, file, entry, inline])
    );
    for extra in [
        item(8, "Contact", json!({"name":"乙","is_self":true})),
        item(
            8,
            "Comment",
            json!({"publication":"7","reply_to":"5","message":{"body":"x"}}),
        ),
        item(8, "Email", json!({"reply_to":"5"})),
        item(8, "Email", json!({"to":["@x"]})),
        item(8, "Writing", json!({"body":"[x](entity:9)"})),
        item(8, "Writing", json!({"body":"[x](file:1)"})),
        item(8, "Writing", json!({"body":"[x](entity:@x)"})),
        item(8, "Publication", json!({"files":[{"resource":"3"}]})),
    ] {
        let mut bad = items.clone();
        bad.extend([extra]);
        assert!(validate_all(&bad).is_err());
    }
    Ok(())
}

#[test]
fn blob_id_is_a_single_safe_filename() -> Result<()> {
    let hash = "ab".repeat(32);
    for ext in ["a-_09", &"z".repeat(190)] {
        let key = format!("{hash}.{ext}");
        let id = BlobId::parse(&key)?;
        assert_eq!(id.digest(), hash);
        assert_eq!(id.path(), format!("ab/{key}"));
        assert_eq!(id.as_str(), key);
        assert_eq!(serde_json::to_value(&id)?, key);
        assert_eq!(serde_json::from_value::<BlobId>(json!(key))?, id);
    }
    for bad in [
        hash.clone(),
        format!("{}.txt", hash.to_uppercase()),
        format!("{}.txt", &hash[1..]),
        format!("{hash}0.txt"),
        format!("{hash}.{}", "a".repeat(191)),
    ]
    .into_iter()
    .chain(
        [
            "", "../a", "jpg/a", r"a\b", "a.b", "A", "中", "txt#x", "x%2f", "x\0", "x\n",
        ]
        .map(|ext| format!("{hash}.{ext}")),
    ) {
        assert!(BlobId::parse(&bad).is_err(), "{bad:?}");
        assert!(serde_json::from_value::<BlobId>(json!(bad)).is_err());
    }
    Ok(())
}
