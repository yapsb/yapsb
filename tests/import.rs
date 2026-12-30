use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::cell::RefCell;
use stuffbase::{
    schema::{Link, List},
    Database as SB,
};
use yapsb::{
    domain::{encode_position, sources, Content, Post, MODEL},
    import::{import, Receipt},
};

fn entity(key: &str, kind: &str, data: Value) -> Value {
    json!({"key":key,"type":kind,"sources":[{"name":"stage","id":format!("demo/stage/{key}")}],"data":data})
}
fn batch(sb: &mut SB<'_>, entities: Value) -> Result<Receipt> {
    import(
        sb,
        &serde_json::to_vec(&json!({"version":3,"entities":entities}))?,
        false,
        false,
        |_| bail!("unexpected blob"),
    )
}
fn snapshot(sb: &SB<'_>) -> Result<Vec<Value>> {
    sb.ids()?.into_iter().map(|id| sb.get(id)).collect()
}

#[test]
fn yaml_preview_forward_cycle_and_replay() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let yaml = br#"version: 3
entities:
- key: a
  type: Email
  sources: [{name: stage, id: demo/stage/a}]
  data: {reply_to: '@b', title: null}
- key: b
  type: Email
  sources: [{name: stage, id: demo/stage/b}]
  data: {reply_to: '@a', body: '@text'}
- key: text
  type: Writing
  sources: [{name: stage, id: demo/stage/b/body}]
  data: {body: '[original](https://example.invalid/a)'}
"#;
    let preview = import(&mut sb, yaml, true, true, |_| Ok(()))?;
    assert!(preview.dry_run);
    assert_eq!(preview.created, 3);
    assert!(sb.ids()?.is_empty());
    let actual = import(&mut sb, yaml, true, false, |_| Ok(()))?;
    assert!(!actual.dry_run);
    let (a, b) = (actual.bindings[0].id, actual.bindings[1].id);
    assert_eq!(actual.bindings[0].key, "a");
    assert_eq!(sb.get(a)?["data"]["reply_to"], b.to_string());
    assert_eq!(sb.get(a)?["data"]["body"], Value::Null);
    assert_eq!(sb.get(a)?["data"]["attachments"], json!([]));
    assert_eq!(sb.get(b)?["data"]["reply_to"], a.to_string());
    assert_eq!(
        sb.get(b)?["data"]["body"],
        actual.bindings[2].id.to_string()
    );
    let replay = import(&mut sb, yaml, true, false, |_| Ok(()))?;
    assert_eq!((replay.created, replay.existing), (0, 3));
    sb.verify()
}

#[test]
fn source_union_evidence_and_ambiguous_owners() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let a = entity("a", "Identity", json!({"name":"灯光"}));
    let b = entity("b", "Identity", a["data"].clone());
    let first = batch(&mut sb, json!([a, b]))?;
    assert_eq!(first.created, 2);
    let id = first.bindings[0].id;
    let hash = "01".repeat(32) + ".txt";
    let mut more = a.clone();
    more["sources"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"stage","id":"demo/stage/roster","path":"名册","original":hash}));
    let body = serde_json::to_vec(&json!({"version":3,"entities":[more]}))?;
    let checked = RefCell::new(Vec::new());
    let r = import(&mut sb, &body, false, false, |s| {
        checked.borrow_mut().push(s.to_owned());
        Ok(())
    })?;
    assert_eq!((r.created, r.existing), (0, 1));
    assert_eq!(*checked.borrow(), [hash]);
    batch(&mut sb, json!([more]))?;
    batch(&mut sb, json!([a]))?;
    assert_eq!(sources("Identity", &sb.get(id)?["data"])?.len(), 2);
    let before = snapshot(&sb)?;
    let mut split = more.clone();
    split["key"] = json!("split");
    split["sources"] = json!([more["sources"][1]]);
    let mut mixed = more.clone();
    mixed["sources"][1] = b["sources"][0].clone();
    let mut omitted = more.clone();
    omitted["sources"][1]["path"] = Value::Null;
    let mut renamed = more.clone();
    renamed["sources"][1]["original"] = json!("01".repeat(32) + ".bin");
    let mut changed = a.clone();
    changed["data"]["name"] = json!("场务");
    let mut other = a.clone();
    other["type"] = json!("Contact");
    for invalid in [
        json!([a, split]),
        json!([mixed]),
        json!([omitted]),
        json!([renamed]),
        json!([changed]),
        json!([other]),
    ] {
        assert!(batch(&mut sb, invalid).is_err());
        assert_eq!(snapshot(&sb)?, before);
    }
    Ok(())
}

#[test]
fn markdown_blob_references_declarations_and_delivery_are_distinct() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let digest = "ab".repeat(32);
    let h = format!("{digest}.jpg");
    let g = format!("{digest}.png");
    let inline = "ef".repeat(32) + ".txt";
    let body = format!("[![灯](blob:{h})](https://example.invalid/stage) [图](blob:{g}) `[x](file:@unknown)` [a](blob:{inline})");
    let mut pkg = json!({"version":3,"blobs":[{"sha256":digest,"size":4,"path":format!("blobs/ab/{h}"),"aliases":[format!("blobs/ab/{g}")]}],"entities":[
        entity("w","Writing",json!({"body":body})),
        entity("f","File",json!({"blob":h})),
        entity("c","FileCollection",json!({"entries":{"positioned":[{"position":"-7","value":{"title":"图","blob":g}}]}}))]});
    let bytes = serde_json::to_vec(&pkg)?;
    assert!(import(&mut sb, &bytes, false, false, |_| bail!("not delivered")).is_err());
    assert!(sb.ids()?.is_empty());
    let checked = RefCell::new(Vec::new());
    let r = import(&mut sb, &bytes, false, false, |s| {
        checked.borrow_mut().push(s.to_owned());
        Ok(())
    })?;
    assert_eq!(*checked.borrow(), [h.clone(), g.clone(), inline.clone()]);
    assert_eq!(sb.get(r.bindings[0].id)?["data"]["body"], body);
    assert_eq!(
        import(&mut sb, &bytes, false, false, |_| bail!("replay"))
            .unwrap()
            .existing,
        3
    );
    let w = entity(
        "later",
        "Writing",
        json!({"body":format!("[图](blob:{g})")}),
    );
    import(
        &mut sb,
        &serde_json::to_vec(&json!({"version":3,"entities":[w]}))?,
        false,
        false,
        |s| {
            assert_eq!(s, g);
            Ok(())
        },
    )?;
    let f = r.bindings[1].id;
    let c = r.bindings[2].id;
    let mut valid = pkg.clone();
    let md =
        format!("[原文](entity:@f) [原件](file:{f}) ![图](file:@c#-7) `[例](entity:@unknown)`");
    valid["entities"][0] = entity("linked", "Writing", json!({"body":md}));
    let bytes = serde_json::to_vec(&valid)?;
    let result = import(&mut sb, &bytes, false, false, |_| Ok(()))?;
    assert_eq!(
        sb.get(result.bindings[0].id)?["data"]["body"],
        format!("[原文](entity:{f}) [原件](blob:{h}) ![图](blob:{g}) `[例](entity:@unknown)`")
    );
    assert_eq!(
        import(&mut sb, &bytes, false, false, |_| bail!("replay"))?.created,
        0
    );
    let before = snapshot(&sb)?;
    for body in [
        format!("![x](entity:{f})"),
        format!("[x](file:{f}#0)"),
        format!("[x](file:{c}#0)"),
        format!("[x](file:{c})"),
        "[x](file:@unknown)".into(),
        "[x](file:@c#-6)".into(),
        "[x](entity:@unknown)".into(),
    ] {
        // Missing or mistyped targets must roll back, even when delivery succeeds.
        let mut bad = pkg.clone();
        bad["entities"][0] = entity("bad", "Writing", json!({"body":body}));
        let bytes = serde_json::to_vec(&bad)?;
        assert!(
            import(&mut sb, &bytes, false, false, |_| Ok(())).is_err(),
            "{body}"
        );
        assert_eq!(snapshot(&sb)?, before);
    }
    for declaration in [
        json!({"sha256":digest,"size":2,"path":"bad"}),
        json!({"sha256":digest,"size":2,"path":format!("blobs/ab/{digest}")}),
        json!({"sha256":digest,"size":2,"path":format!("blobs/ab/{digest}.gif")}),
        json!({"sha256":digest,"size":2,"path":format!("blobs/cd/{h}")}),
        json!({"sha256":h,"size":2,"path":format!("blobs/ab/{h}")}),
        json!({"sha256":digest,"size":2,"path":format!("blobs/ab/{h}"),"aliases":[format!("blobs/ab/{h}")]}),
        json!({"sha256":digest,"size":2,"path":format!("blobs/ab/{h}"),"aliases":[format!("blobs/ab/{digest}.gif")]}),
        json!({"sha256":digest,"size":2,"path":format!("blobs/ab/{h}"),"aliases":[format!("blobs/ef/{inline}")]}),
        json!({"sha256":"00".repeat(32),"size":0,"path":format!("blobs/00/{}.txt","00".repeat(32))}),
    ] {
        pkg["blobs"] = json!([declaration]);
        assert!(import(
            &mut sb,
            &serde_json::to_vec(&pkg)?,
            false,
            false,
            |_| Ok(())
        )
        .is_err());
    }
    Ok(())
}

#[test]
fn content_lists_keep_order_and_repetitions_but_email_attachments_are_a_set() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let first = entity("first", "Writing", json!({"body":"开场"}));
    let id = batch(&mut sb, json!([first]))?.bindings[0].id.to_string();
    // Two spellings of one content link become equal only after binding.
    let contents = json!(["@second", "@first", "@second", id]);
    let package = json!([
        entity(
            "mail",
            "Email",
            json!({"record":{"tags":["stage","stage"]},"body":"@first","attachments":contents})
        ),
        entity("post", "Post", json!({"attachments":contents})),
        entity(
            "reply",
            "Post",
            json!({"reply_to":"@post","attachments":contents})
        ),
        entity(
            "chat",
            "ChatMessage",
            json!({"group":"@room","position":encode_position(0),"contents":contents})
        ),
        entity("room", "Identity", json!({"members":[]})),
        entity("second", "Writing", json!({"body":"试灯"})),
        first
    ]);
    let receipt = batch(&mut sb, package.clone())?;
    assert_eq!((receipt.created, receipt.existing), (6, 1));
    let bindings = receipt.bindings;
    let other = bindings[5].id.to_string();
    let mail = sb.get(bindings[0].id)?;
    assert_eq!(mail["data"]["body"], id);
    assert_eq!(mail["data"]["attachments"], json!([id, other]));
    assert_eq!(mail["data"]["record"]["tags"], json!(["stage"]));
    let before = snapshot(&sb)?;
    let mut replay = package.clone();
    replay[0]["data"]["attachments"] = json!([id, other]);
    replay[0]["data"]["record"]["tags"] = json!(["stage"]);
    assert_eq!(batch(&mut sb, replay)?.existing, 7);
    for (index, field) in [(1, "attachments"), (2, "attachments"), (3, "contents")] {
        let row = sb.get(bindings[index].id)?;
        let links: List<Link<Content>> = serde_json::from_value(row["data"][field].clone())?;
        let ids: Vec<_> = links.iter().map(|link| link.id().unwrap()).collect();
        let first_id = bindings[6].id as u128;
        let second_id = bindings[5].id as u128;
        assert_eq!(ids, [second_id, first_id, second_id, first_id]);
        for changed in [json!([other, id]), json!([id, other, other, id])] {
            let mut invalid = package.clone();
            invalid[index]["data"][field] = changed;
            assert!(batch(&mut sb, invalid).is_err(), "{index}.{field}");
        }
    }
    // Neither tags nor attachments have the incremental union policy of members.
    for (field, value) in [
        ("record", json!({"tags":["stage","new"]})),
        ("attachments", json!([id])),
    ] {
        let mut invalid = package.clone();
        invalid[0]["data"][field] = value;
        assert!(batch(&mut sb, invalid).is_err(), "{field}");
    }
    assert_eq!(snapshot(&sb)?, before);
    sb.verify()
}

#[test]
fn post_replies_bind_direct_parents_and_reject_cycles_and_rewrites_atomically() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let text = entity("text", "Writing", json!({"body":"开场"}));
    let mut post = entity("post", "Post", json!({"body":"@text"}));
    let initial = batch(&mut sb, json!([post, text]))?;
    let id = initial.bindings[0].id;
    let root: Post = serde_json::from_value(sb.get(id)?["data"].clone())?;
    assert!(root.reply_to.is_none());
    assert!(root.attachments.is_empty());
    assert!(root.like_users.is_empty());

    // A rejected chain must also roll back the new source on the existing post.
    post["sources"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"stage","id":"demo/stage/archive"}));
    let chain = |target: &str| {
        json!([
            post,
            text,
            entity(
                "third",
                "Post",
                json!({"attachments":["@text"],"reply_to":"@second"})
            ),
            entity(
                "second",
                "Post",
                json!({"body":"@text","reply_to":"@first"})
            ),
            entity(
                "first",
                "Post",
                json!({
                    "body":"@text","reply_to":target,"device":"phone","location":"剧场",
                    "reads":0,"likes":2,"like_users":["@reader"]
                })
            ),
            entity("reader", "Identity", json!({"name":"甲"}))
        ])
    };
    let before = snapshot(&sb)?;
    for target in ["@first", "@second", "@third", "@text", "@absent"] {
        assert!(batch(&mut sb, chain(target)).is_err(), "{target}");
        assert_eq!(snapshot(&sb)?, before);
    }
    let result = batch(&mut sb, chain(&id.to_string()))?;
    assert_eq!((result.created, result.existing), (4, 2));
    assert_eq!(sources("Post", &sb.get(id)?["data"])?.len(), 2);
    let bindings = result.bindings;
    for (reply, parent) in [(2, 3), (3, 4), (4, 0)] {
        assert_eq!(
            sb.get(bindings[reply].id)?["data"]["reply_to"],
            bindings[parent].id.to_string()
        );
    }
    let after = snapshot(&sb)?;
    let replay = batch(&mut sb, chain("@post"))?;
    assert_eq!((replay.created, replay.existing), (0, 6));
    assert_eq!(snapshot(&sb)?, after);

    // Reparenting to an otherwise valid ancestor is still a replay conflict.
    for (index, field, value) in [
        (2, "reply_to", json!("@post")),
        (3, "reply_to", Value::Null),
        (4, "likes", json!(3)),
        (4, "like_users", json!([])),
    ] {
        let mut changed = chain("@post");
        changed[index]["data"][field] = value;
        changed
            .as_array_mut()
            .unwrap()
            .insert(0, entity("extra", "Writing", json!({"body":"散场"})));
        assert!(batch(&mut sb, changed).is_err(), "{index}.{field}");
        assert_eq!(snapshot(&sb)?, after);
    }
    sb.verify()
}

#[test]
fn group_members_deduplicate_after_binding_and_union_by_role() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let actor = entity("actor", "Identity", json!({"name":"甲"}));
    let actor_id = batch(&mut sb, json!([actor]))?.bindings[0].id.to_string();
    let group = |members: Value| {
        entity(
            "group",
            "Identity",
            json!({"name":"剧组","members":members}),
        )
    };
    // The local key and the stored ID are different until resolution.
    let first = json!([
        group(json!([
            {"identity":"@actor","role":"编剧"}, {"identity":actor_id,"role":"编剧"},
            {"identity":"@actor"}, {"identity":actor_id,"role":null}
        ])),
        actor
    ]);
    let id = batch(&mut sb, first.clone())?.bindings[0].id;
    assert_eq!(sb.get(id)?["data"]["members"].as_array().unwrap().len(), 2);
    let mut more = group(json!([
        {"identity":"@actor","role":"编剧"},
        {"identity":"@actor","role":"导演"}, {"identity":actor_id,"role":"导演"}
    ]));
    more["sources"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"stage","id":"demo/stage/credits"}));
    let delta = json!([more, actor]);
    let update = batch(&mut sb, delta.clone())?;
    assert_eq!((update.created, update.existing), (0, 2));
    let row = sb.get(id)?;
    assert_eq!(sources("Identity", &row["data"])?.len(), 2);
    let members = row["data"]["members"].as_array().unwrap();
    assert_eq!(members.len(), 3);
    for role in [None, Some("编剧"), Some("导演")] {
        assert!(members.contains(&json!({"identity":actor_id,"role":role})));
    }
    let before = snapshot(&sb)?;
    for replay in [
        first,
        delta,
        json!([group(json!([]))]),
        json!([entity(
            "actor",
            "Identity",
            json!({"name":"甲","members":null})
        )]),
    ] {
        assert_eq!(batch(&mut sb, replay)?.created, 0);
        assert_eq!(snapshot(&sb)?, before);
    }
    for invalid in [
        entity("group", "Identity", json!({"name":"剧组"})),
        group(Value::Null),
        entity("actor", "Identity", json!({"name":"甲","members":[]})),
        entity("group", "Identity", json!({"name":"改名","members":[]})),
        entity(
            "group",
            "Identity",
            json!({"name":"剧组","members":[],"relation":"合作"}),
        ),
    ] {
        assert!(batch(&mut sb, json!([invalid])).is_err(), "{invalid}");
        assert_eq!(snapshot(&sb)?, before);
    }
    sb.verify()
}

#[test]
fn membership_cycle_through_stored_groups_rolls_back_the_batch() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let group = |key: &str, members: Value| entity(key, "Identity", json!({"members":members}));
    let initial = batch(
        &mut sb,
        json!([
            group("outer", json!([{"identity":"@inner"}])),
            group("inner", json!([]))
        ]),
    )?;
    let outer = initial.bindings[0].id.to_string();
    let before = snapshot(&sb)?;
    // The edge outer -> inner is not repeated by this package.
    for target in ["@inner", "@new"] {
        let delta = json!([
            group("new", json!([{"identity":outer}])),
            group("inner", json!([{"identity":target,"role":"协作"}]))
        ]);
        assert!(batch(&mut sb, delta).is_err());
        assert_eq!(snapshot(&sb)?, before);
    }
    Ok(())
}

#[test]
fn message_backfill_group_union_and_atomic_rejection() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let group = |members: Value| entity("room", "Identity", json!({"members":members}));
    let first = json!([
        group(json!([{"identity":"@a"}])),
        entity("a", "Identity", json!({"name":"场务"})),
        entity(
            "m",
            "ChatMessage",
            json!({"group":"@room","position":encode_position(20),"record":{"creator":"@a"},"contents":["@opening"]})
        ),
        entity("opening", "Writing", json!({"body":"开场"}))
    ]);
    let result = batch(&mut sb, first.clone())?;
    let id = result.bindings[0].id;
    let m = result.bindings[2].id;
    let b = entity("b", "Identity", json!({"name":"灯光"}));
    let check = entity("check", "Writing", json!({"body":"试灯"}));
    let n = |position| {
        entity(
            "n",
            "ChatMessage",
            json!({"group":"@room","position":encode_position(position),"record":{"creator":"@b"},"contents":["@check"],"reply_to":m.to_string()}),
        )
    };
    let add_b = group(json!([{"identity":"@b","role":"技术"}]));
    let mut other_group = add_b.clone();
    other_group["sources"][0]["id"] = json!("demo/stage/other");
    let mut moved = first.clone();
    moved[2]["data"]["position"] = json!(encode_position(-5));
    let mut regrouped = first.clone();
    regrouped[0]["sources"] = other_group["sources"].clone();
    let before = snapshot(&sb)?;
    for invalid in [
        json!([group(json!([])), b, n(-5), check]),
        json!([add_b, b, n(20), check]),
        json!([other_group, b, n(-5), check]),
        moved,
        regrouped,
    ] {
        assert!(batch(&mut sb, invalid.clone()).is_err(), "{invalid}");
        assert_eq!(snapshot(&sb)?, before);
    }
    let delta = json!([add_b, b, n(-5), check]);
    let body = serde_json::to_vec(&json!({"version":3,"entities":delta}))?;
    assert_eq!(import(&mut sb, &body, false, true, |_| Ok(()))?.created, 3);
    assert_eq!(snapshot(&sb)?, before);
    let update = batch(&mut sb, delta.clone())?;
    assert_eq!((update.created, update.existing), (3, 1));
    let earlier = sb.get(update.bindings[2].id)?;
    assert_eq!(earlier["data"]["group"], id.to_string());
    assert_eq!(earlier["data"]["position"], encode_position(-5));
    assert_eq!(earlier["data"]["reply_to"], m.to_string());
    assert_eq!(sb.get(m)?["data"]["position"], encode_position(20));
    assert_eq!(sb.get(id)?["data"]["members"].as_array().unwrap().len(), 2);
    let after = snapshot(&sb)?;
    assert_eq!(batch(&mut sb, delta)?.existing, 4);
    assert_eq!(batch(&mut sb, first)?.existing, 4);
    assert_eq!(snapshot(&sb)?, after);

    // A message may reference a stored group and content without resubmission.
    let only_message = entity(
        "notice",
        "ChatMessage",
        json!({"group":id.to_string(),"position":encode_position(21),"is_system":true,"contents":[result.bindings[3].id.to_string()]}),
    );
    assert_eq!(batch(&mut sb, json!([only_message]))?.created, 1);
    assert_eq!(batch(&mut sb, json!([only_message]))?.existing, 1);
    sb.verify()
}

#[test]
fn reject_unknown_duplicate_unbound_and_guessed_ids() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let a = entity("a", "Identity", json!({"name":"灯光"}));
    let w = entity("w", "Writing", json!({"body":"开幕"}));
    let mut duplicate = a.clone();
    duplicate["key"] = json!("another");
    let mut same_key = entity("b", "Identity", json!({"name":"场务"}));
    same_key["key"] = a["key"].clone();
    for invalid in [
        json!([a, duplicate]),
        json!([a, same_key]),
        json!([a, entity("e", "Email", json!({"to":["1"]}))]),
        json!([a, entity("e", "Email", json!({"to":[1]}))]),
        json!([a, entity("w", "Writing", json!({"body":"[a](entity:1)"}))]),
        json!([a, entity("e", "Email", json!({"reply_to":"@a"}))]),
        json!([a, entity("e", "Email", json!({"body":"@a"}))]),
        json!([a, entity("e", "Email", json!({"attachments":["@a"]}))]),
        json!([w, entity("p", "Publication", json!({"body":"@w"}))]),
        json!([
            w,
            entity("p", "Post", json!({"body":"@w"})),
            entity(
                "c",
                "Comment",
                json!({"publication":"@p","contents":["@w"]})
            )
        ]),
        json!([w, entity("p", "Post", json!({"body":"1"}))]),
        json!([w, entity("p", "Post", json!({"attachments":["1"]}))]),
        json!([w, entity("p", "Post", json!({"body":"@absent"}))]),
        json!([w, entity("p", "Post", json!({"writing":"@w"}))]),
        json!([w, entity("p", "Post", json!({"body":"@w","reply_to":"@w"}))]),
        json!([w, entity("p", "Post", json!({"body":"@w","root":"@p"}))]),
        json!([w, entity("e", "Email", json!({"message":{"body":"x"}}))]),
        json!([entity(
            "w",
            "Writing",
            json!({"content":{"record":{"base":{"sources":[]}}},"body":"x"})
        )]),
        json!([entity("c", "Email", json!({"to":{"deferred":true}}))]),
        json!([entity(
            "c",
            "Identity",
            json!({"members":[],"base":{"sources":[]}})
        )]),
        json!([entity("c", "Identity", json!({"members":[],"extra":1}))]),
        json!([entity(
            "c",
            "Identity",
            json!({"members":[{"identity":"@absent"}]})
        )]),
        json!([
            a,
            entity("c", "Identity", json!({"members":[{"identity":"1"}]}))
        ]),
        json!([
            entity("e", "Email", json!({})),
            entity("c", "Identity", json!({"members":[{"identity":"@e"}]}))
        ]),
    ] {
        assert!(batch(&mut sb, invalid.clone()).is_err(), "{invalid}");
    }
    for bad in [
        r#"{"version":2,"entities":[]}"#,
        r#"{"version":3,"extra":0,"entities":[]}"#,
        r#"{"version":3,"entities":[{"key":"a","type":"Identity","sources":[{"name":"stage","id":"demo/stage/a"}],"data":{"name":"a","name":"b"}}]}"#,
    ] {
        assert!(import(&mut sb, bad.as_bytes(), false, false, |_| Ok(())).is_err());
    }
    assert!(sb.ids()?.is_empty());
    Ok(())
}

#[test]
fn examples_deliver_and_verify_only_explicit_keys() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let checked = RefCell::new(std::collections::BTreeSet::new());
    for package in [
        include_bytes!("../examples/library.json").as_slice(),
        include_bytes!("../examples/maintenance.json").as_slice(),
    ] {
        import(&mut sb, package, false, false, |key| {
            assert!(key.ends_with(".txt"));
            assert!(checked.borrow_mut().insert(key.to_owned()));
            Ok(())
        })?;
    }
    let lookalike = "ab".repeat(32) + ".txt";
    batch(
        &mut sb,
        json!([entity("unrelated", "Identity", json!({"name":lookalike}))]),
    )?;
    let keys = checked.into_inner();
    assert_eq!(keys.len(), 3);
    assert_eq!(yapsb::verify_domain(&sb)?, keys);
    let mut by_object = std::collections::BTreeSet::new();
    for row in snapshot(&sb)? {
        by_object.extend(yapsb::validation::object_digests(
            row["type"].as_str().unwrap(),
            &row["data"],
        )?);
    }
    assert_eq!(by_object, keys);
    Ok(())
}
