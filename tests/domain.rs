use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use stuffbase::{
    schema::{Address, Describe, Leaf, Shape},
    Database as SB,
};
use yapsb::{
    domain::{
        decode_position, encode_position, normalize, sources, sources_mut, BlobId, ChatMessage,
        File, Identity, Markdown, Object, Writing, MODEL,
    },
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
    assert_eq!(data["content"]["record"]["base"]["sources"], json!([]));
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
    assert_eq!(paths, ["content.record.base.sources[0].original", "blob"]);
    let mut sb = SB::memory(&MODEL)?;
    let id = sb.insert(&file)?;
    assert_eq!(sb.get(id)?["data"], data);
    let other: Identity =
        serde_json::from_value(json!({"name":"灯光组","base":{"sources":[source]}}))?;
    assert!(sb.insert(&other).is_err());
    Ok(())
}

#[test]
fn record_tags_default_to_a_set_for_every_record_kind() -> Result<()> {
    let blob = "01".repeat(32) + ".txt";
    for (kind, value) in [
        ("File", json!({"blob":blob})),
        (
            "FileCollection",
            json!({"entries":[{"title":"图","blob":blob}]}),
        ),
        ("Writing", json!({"body":"试灯"})),
        ("Post", json!({"body":"1"})),
        ("Email", json!({})),
        (
            "ChatMessage",
            json!({"group":"3","position":encode_position(0),"contents":["1"]}),
        ),
    ] {
        let mut data = normalize(kind, value)?;
        let path = match kind {
            "File" | "FileCollection" | "Writing" => "/content/record/tags",
            _ => "/record/tags",
        };
        assert_eq!(data.pointer(path), Some(&json!([])), "{kind}");
        *data.pointer_mut(path).unwrap() = json!(["stage", "demo", "stage"]);
        let tagged = normalize(kind, data)?;
        assert_eq!(
            tagged.pointer(path),
            Some(&json!(["demo", "stage"])),
            "{kind}"
        );
    }
    Ok(())
}

#[test]
fn rejects_removed_types_and_legacy_fields() {
    for kind in [
        "ResourceEntry",
        "Resource",
        "Message",
        "Publication",
        "Comment",
    ] {
        assert!(MODEL.get(kind).is_none(), "{kind}");
    }
    assert!(MODEL.get("Content").is_some());
    let blob = "01".repeat(32) + ".txt";
    for (kind, data) in [
        ("Content", json!({"title":"图"})),
        ("File", json!({"blob":blob,"resource":{"title":"图"}})),
        (
            "FileCollection",
            json!({"entries":[{"title":"图","blob":blob}],"resource":{}}),
        ),
        ("Writing", json!({"body":"x","record":{}})),
        ("Writing", json!({"body":"x","title":"旧标题"})),
        ("Writing", json!({"body":"x","tags":[]})),
        ("Writing", json!({"body":"x","content":{"tags":[]}})),
        ("Post", json!({"body":"1","writing":"1"})),
        ("Post", json!({"body":"1","files":[{"resource":"2"}]})),
        ("Post", json!({"body":"1","message":{"body":"x"}})),
        ("Post", json!({"body":"1","contents":["1"]})),
        ("Post", json!({"body":"1","publication":"2"})),
        ("Post", json!({"body":"1","root":"2"})),
        ("Email", json!({"message":{"body":"x"}})),
        (
            "ChatMessage",
            json!({"group":"1","position":encode_position(0),"contents":["2"],"message":{"body":"x"}}),
        ),
    ] {
        assert!(normalize(kind, data.clone()).is_err(), "{kind} {data}");
    }
}

#[test]
fn rejects_malformed_values_before_binding() {
    let source = json!({"name":"stage","id":"demo/stage/1"});
    let position = encode_position(0);
    for (kind, value) in [
        ("Base", json!({})),
        ("Chat", json!({"name":"剧场"})),
        ("Member", json!({"identity":"1"})),
        ("Identity", json!({})),
        ("Identity", json!({"members":null})),
        ("Identity", json!({"name":"a","namespace":"stage"})),
        ("Identity", json!({"members":[],"value":"a"})),
        ("Identity", json!({"members":["1"]})),
        ("Identity", json!({"members":[["1",null]]})),
        ("Identity", json!({"members":[{"role":"灯光"}]})),
        (
            "Identity",
            json!({"members":[{"identity":"1","role":" x"}]}),
        ),
        ("Identity", json!({"members":[{"identity":"1","extra":1}]})),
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
        ("Post", json!({})),
        ("Post", json!({"body":null,"attachments":[]})),
        ("Post", json!({"body":"1","likes":u64::MAX})),
        ("Post", json!({"body":1})),
        ("Post", json!({"attachments":[{"resource":"1"}]})),
        ("Post", json!({"reply_to":"1"})),
        ("Post", json!({"reply_to":"1","attachments":[]})),
        ("Post", json!({"reply_to":"1","attachments":[{"id":"2"}]})),
        ("Post", json!({"reply_to":1,"body":"2"})),
        ("ChatMessage", json!({"group":"1","position":position})),
        ("ChatMessage", json!({"group":"1","contents":["2"]})),
        ("ChatMessage", json!({"position":position,"contents":["2"]})),
        (
            "ChatMessage",
            json!({"group":"1","position":0,"contents":["2"]}),
        ),
        (
            "ChatMessage",
            json!({"group":"1","position":position,"contents":[]}),
        ),
        ("Writing", json!({"body":"<img>"})),
        ("Email", json!({"body":"plain text"})),
        ("Email", json!({"attachments":[1]})),
        ("Email", json!({"record":{"tags":[" x"]}})),
        ("Email", json!({"to":[1]})),
        ("Identity", json!({"name":" x"})),
        ("Email", json!({"extra":false})),
        ("Identity", json!({"members":[],"base":[[]]})),
        ("Email", json!({"to":{"deferred":true}})),
        (
            "Identity",
            json!({"members":[],"base":{"sources":[source,source]}}),
        ),
        (
            "Identity",
            json!({"members":[],"base":{"sources":[source,{"name":"stage","id":"demo/stage/1","path":"x"}]}}),
        ),
    ] {
        assert!(normalize(kind, value.clone()).is_err(), "{kind} {value}");
    }
}

#[test]
fn message_positions_are_canonical_sortable_i64_tokens() -> Result<()> {
    let message = |position: &str| {
        normalize(
            "ChatMessage",
            json!({"group":"1","position":position,"contents":["2"]}),
        )
    };
    for (value, token) in [
        (i64::MIN, "00000000000000000000"),
        (-1, "09223372036854775807"),
        (0, "09223372036854775808"),
        (1, "09223372036854775809"),
        (i64::MAX, "18446744073709551615"),
    ] {
        assert_eq!(encode_position(value), token);
        assert_eq!(decode_position(token)?, value);
        assert_eq!(message(token)?["position"], token);
    }
    for token in [
        "",
        "-1",
        "0",
        "9223372036854775808",
        "009223372036854775808",
        "+9223372036854775808",
        "-9223372036854775808",
        "0000000000000000000x",
        "18446744073709551616",
        "99999999999999999999",
    ] {
        assert!(decode_position(token).is_err(), "{token:?}");
        assert!(message(token).is_err(), "{token:?}");
    }
    Ok(())
}

#[test]
fn storage_enforces_position_uniqueness_within_each_group() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let group: Identity = serde_json::from_value(json!({"members":[]}))?;
    let first = sb.insert(&group)?;
    let second = sb.insert(&group)?;
    let opening = sb.insert(&serde_json::from_value::<Writing>(json!({"body":"开场"}))?)?;
    let conflict = sb.insert(&serde_json::from_value::<Writing>(json!({"body":"冲突"}))?)?;
    let message = |group: i64, body: i64| {
        serde_json::from_value::<ChatMessage>(json!({
            "group":group.to_string(),"position":encode_position(0),"contents":[body.to_string()]
        }))
    };
    sb.insert(&message(first, opening)?)?;
    sb.insert(&message(second, opening)?)?;
    assert!(sb.insert(&message(first, conflict)?).is_err());
    sb.verify()
}

#[test]
fn bind_only_typed_links_not_tags_or_markdown() -> Result<()> {
    let body =
        "`[x](file:@f)` [原文](https://example.invalid/actor)\n\n```md\n[x](entity:@actor)\n```";
    let data = json!({"content":{"record":{"creator":"@actor","tags":["@actor"]}},"body":body});
    let mut object = Object::parse("Writing", &data)?;
    object.resolve(&mut |kind, addr| {
        assert_eq!(kind, "Identity");
        assert!(matches!(addr,Address::Local(k) if k.as_str()=="actor"));
        Ok(5)
    })?;
    let out = object.to_data()?;
    assert_eq!(out["content"]["record"]["creator"], "5");
    assert_eq!(out["content"]["record"]["tags"], json!(["@actor"]));
    assert_eq!(out["body"], body);
    Ok(())
}

#[test]
fn bound_members_are_canonical_and_role_tokens_are_not_links() -> Result<()> {
    let mut group = Object::parse(
        "Identity",
        &json!({"members":[
            {"identity":"@actor","role":"@lead"},
            {"identity":"2"},
            {"identity":"1","role":"@lead"}
        ]}),
    )?;
    group.resolve(&mut |kind, address| {
        assert_eq!(kind, "Identity");
        Ok(match address {
            Address::Stored(id) => *id,
            Address::Local(key) => {
                assert_eq!(key.as_str(), "actor");
                1
            }
        })
    })?;
    assert_eq!(
        group.to_data()?["members"],
        json!([{"identity":"1","role":"@lead"},{"identity":"2","role":null}])
    );
    Ok(())
}

#[test]
fn identities_distinguish_atoms_from_acyclic_groups() -> Result<()> {
    assert!(MODEL.get("Chat").is_none());
    let atom = normalize("Identity", json!({"namespace":"stage","value":"a"}))?;
    assert_eq!(atom.get("members"), Some(&Value::Null));
    assert_eq!(
        normalize("Identity", json!({"members":[]}))?["members"],
        json!([])
    );
    // A shared subgroup reached along two paths is not a cycle.
    let items = BTreeMap::from([
        item(
            1,
            "Identity",
            json!({"members":[{"identity":"2"},{"identity":"3"}]}),
        ),
        item(2, "Identity", json!({"members":[{"identity":"4"}]})),
        item(3, "Identity", json!({"members":[{"identity":"4"}]})),
        item(
            4,
            "Identity",
            json!({"members":[{"identity":"5","role":"导演"},{"identity":"5","role":"编剧"}]}),
        ),
        item(5, "Identity", json!({"name":"甲","members":null})),
        item(6, "Contact", json!({"name":"乙"})),
    ]);
    validate_all(&items)?;
    for target in ["4", "1", "6", "7"] {
        let mut bad = items.clone();
        bad.get_mut(&4).unwrap()["data"]["members"] = json!([{"identity":target}]);
        assert!(validate_all(&bad).is_err(), "member {target}");
    }
    Ok(())
}

#[test]
fn snapshot_checks_group_position_direct_author_and_reply_scope() -> Result<()> {
    let items = BTreeMap::from([
        item(
            1,
            "ChatMessage",
            json!({"group":"4","position":encode_position(-1),"contents":["7"],"record":{"creator":"3"}}),
        ),
        item(
            2,
            "ChatMessage",
            json!({"group":"4","position":encode_position(0),"contents":["7"],"reply_to":"1"}),
        ),
        item(3, "Identity", json!({"name":"灯光组"})),
        item(
            4,
            "Identity",
            json!({"members":[{"identity":"3","role":"灯光"}]}),
        ),
        item(5, "Identity", json!({"members":[{"identity":"4"}]})),
        item(
            6,
            "ChatMessage",
            json!({"group":"5","position":encode_position(0),"contents":["7"]}),
        ),
        item(7, "Writing", json!({"body":"x"})),
        item(8, "Post", json!({"body":"7"})),
    ]);
    validate_all(&items)?;
    for (id, field, replacement) in [
        (2, "position", json!(encode_position(-1))),
        (2, "reply_to", json!("6")),
        (2, "reply_to", json!("8")),
        (4, "members", json!([])),
        (6, "group", json!("3")),
        (6, "record", json!({"creator":"3"})),
        (6, "contents", json!(["1"])),
        (8, "reply_to", json!("6")),
    ] {
        let mut bad = items.clone();
        bad.get_mut(&id).unwrap()["data"][field] = replacement;
        assert!(validate_all(&bad).is_err(), "#{id}.{field}");
    }
    Ok(())
}

#[test]
fn post_replies_allow_shared_ancestors_but_no_cycles_at_any_depth() -> Result<()> {
    // The shared Writing links back to the thread. Only reply edges count.
    let mut items = BTreeMap::from([
        item(1, "Writing", json!({"body":"[原帖](entity:512)"})),
        item(512, "Post", json!({"body":"1"})),
        item(513, "Post", json!({"attachments":["1"],"reply_to":"511"})),
    ]);
    for id in 2..512 {
        items.extend([item(
            id,
            "Post",
            json!({"body":"1","reply_to":(id + 1).to_string()}),
        )]);
    }
    validate_all(&items)?;
    // Self, two-node, internal and full-length cycles, wrong type and missing ID.
    for target in ["512", "511", "300", "2", "1", "999"] {
        items.get_mut(&512).unwrap()["data"]["reply_to"] = json!(target);
        assert!(validate_all(&items).is_err(), "reply to #{target}");
    }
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
            json!({"blob":file,"content":{"record":{"base":{"sources":[{"name":"stage","id":"demo/stage/1","original":original}]}}}}),
        ),
        item(
            2,
            "FileCollection",
            json!({"entries":[{"blob":entry,"title":"道具表"}]}),
        ),
        item(
            3,
            "Writing",
            json!({"body":format!("[证据](entity:1) ![图](blob:{inline})"),"content":{"record":{"tags":["ab".repeat(32) + ".other"]}}}),
        ),
        item(4, "Post", json!({"body":"3","attachments":["1","2","3"]})),
        item(
            5,
            "Post",
            json!({"reply_to":"4","body":"3","attachments":["2","1"]}),
        ),
        item(6, "Contact", json!({"name":"甲","is_self":true})),
        item(7, "Post", json!({"attachments":["3"]})),
        item(9, "Email", json!({"body":"3","attachments":["1","2","3"]})),
    ]);
    assert_eq!(
        validate_all(&items)?,
        BTreeSet::from([original, file, entry, inline])
    );
    // Stored data must obey the same Markdown policy even outside import.
    for body in [
        "[x](entity:999)",
        "[x](entity:@x)",
        "[x](file:1)",
        "![x](file:@x)",
        "[x](blob:missing)",
    ] {
        let mut bad = items.clone();
        bad.get_mut(&3).unwrap()["data"]["body"] = json!(body);
        assert!(validate_all(&bad).is_err(), "{body}");
    }
    for extra in [
        item(8, "Contact", json!({"name":"乙","is_self":true})),
        item(8, "Post", json!({"body":"3","reply_to":"9"})),
        item(8, "Post", json!({"body":"3","like_users":["6"]})),
        item(8, "Email", json!({"reply_to":"5"})),
        item(8, "Email", json!({"to":["@x"]})),
        item(8, "Email", json!({"body":"1"})),
        item(8, "Email", json!({"attachments":["6"]})),
        item(8, "Post", json!({"body":"2"})),
        item(8, "Post", json!({"attachments":["4"]})),
        item(8, "Post", json!({"reply_to":"4","attachments":["9"]})),
        item(8, "Post", json!({"reply_to":"4","attachments":["10"]})),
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
