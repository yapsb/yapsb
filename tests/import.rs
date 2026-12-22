use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::cell::RefCell;
use stuffbase::Database as SB;
use yapsb::{
    domain::{sources, MODEL},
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
  data: {reply_to: '@a', message: {body: '[a](entity:@a)'}}
"#;
    let preview = import(&mut sb, yaml, true, true, |_| Ok(()))?;
    assert!(preview.dry_run);
    assert_eq!(preview.created, 2);
    assert!(sb.ids()?.is_empty());
    let actual = import(&mut sb, yaml, true, false, |_| Ok(()))?;
    assert!(!actual.dry_run);
    let (a, b) = (actual.bindings[0].id, actual.bindings[1].id);
    assert_eq!(actual.bindings[0].key, "a");
    assert_eq!(sb.get(a)?["data"]["reply_to"], b.to_string());
    assert_eq!(
        sb.get(b)?["data"]["message"]["body"],
        format!("[a](entity:{a})")
    );
    let replay = import(&mut sb, yaml, true, false, |_| Ok(()))?;
    assert_eq!((replay.created, replay.existing), (0, 2));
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
fn markdown_bindings_declarations_and_delivery_are_distinct() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let digest = "ab".repeat(32);
    let h = format!("{digest}.jpg");
    let g = format!("{digest}.png");
    let inline = "ef".repeat(32) + ".txt";
    let mut pkg = json!({"version":3,"blobs":[{"sha256":digest,"size":4,"path":format!("blobs/ab/{h}"),"aliases":[format!("blobs/ab/{g}")]}],"entities":[
        entity("w","Writing",json!({"body":format!("[![灯](file:@f)](entity:@c) [图](file:@c#-7) `[x](file:@unknown)` [a](blob:{inline})")})),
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
    let c = r.bindings[2].id;
    assert_eq!(
        sb.get(r.bindings[0].id)?["data"]["body"],
        format!(
            "[![灯](blob:{h})](entity:{c}) [图](blob:{g}) `[x](file:@unknown)` [a](blob:{inline})"
        )
    );
    assert_eq!(
        import(&mut sb, &bytes, false, false, |_| bail!("replay"))
            .unwrap()
            .existing,
        3
    );
    let w = entity(
        "later",
        "Writing",
        json!({"body":format!("[图](file:{c}#-7)")}),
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
    for body in [
        format!("[x](file:{c}#0)"),
        format!("[x](file:{c})"),
        "[x](entity:@unknown)".into(),
    ] {
        assert!(batch(
            &mut sb,
            json!([entity("bad", "Writing", json!({"body":body}))])
        )
        .is_err());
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
fn chat_backfill_participants_and_atomic_rejection() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let chat = |pos: &str, link: &str, people: Value| {
        entity(
            "chat",
            "Chat",
            json!({"participants":people,"messages":{"positioned":[{"position":pos,"value":link}]}}),
        )
    };
    let first = json!([
        chat("20", "@m", json!(["@a"])),
        entity("a", "Identity", json!({"name":"场务"})),
        entity(
            "m",
            "ChatMessage",
            json!({"message":{"record":{"creator":"@a"},"body":"开场"}})
        )
    ]);
    let result = batch(&mut sb, first.clone())?;
    let id = result.bindings[0].id;
    let m = result.bindings[2].id.to_string();
    let b = entity("b", "Identity", json!({"name":"灯光"}));
    let n = entity(
        "n",
        "ChatMessage",
        json!({"message":{"record":{"creator":"@b"},"body":"试灯"},"reply_to":m}),
    );
    let before = snapshot(&sb)?;
    for invalid in [
        json!([chat("-5", "@n", json!([])), b, n]),
        json!([chat("20", "@n", json!(["@b"])), b, n]),
        json!([chat("-5", &m, json!([])), b]),
        json!([b, n]),
        json!([
            entity(
                "another",
                "Chat",
                json!({"participants":["@b"],"messages":["@n"]})
            ),
            b,
            n
        ]),
    ] {
        assert!(batch(&mut sb, invalid).is_err());
        assert_eq!(snapshot(&sb)?, before);
    }
    let delta = json!([chat("-5", "@n", json!(["@b"])), b, n]);
    let body = serde_json::to_vec(&json!({"version":3,"entities":delta}))?;
    assert_eq!(import(&mut sb, &body, false, true, |_| Ok(()))?.created, 2);
    assert_eq!(snapshot(&sb)?, before);
    batch(&mut sb, delta.clone())?;
    assert_eq!(batch(&mut sb, delta)?.existing, 3);
    batch(&mut sb, first)?;
    batch(&mut sb, json!([entity("chat", "Chat", json!({}))]))?;
    let row = sb.get(id)?;
    assert_eq!(row["data"]["participants"].as_array().unwrap().len(), 2);
    assert_eq!(row["data"]["messages"]["positioned"][0]["position"], "-5");
    assert_eq!(row["data"]["messages"]["positioned"][1]["value"], m);
    sb.verify()
}

#[test]
fn reject_unknown_duplicate_unbound_and_guessed_ids() -> Result<()> {
    let mut sb = SB::memory(&MODEL)?;
    let a = entity("a", "Identity", json!({"name":"灯光"}));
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
        json!([entity("c", "Chat", json!({"messages":{"deferred":true}}))]),
        json!([entity("c", "Chat", json!({"base":{"sources":[]}}))]),
        json!([entity("c", "Chat", json!({"extra":1}))]),
        json!([entity("c", "Chat", json!({"participants":["@absent"]}))]),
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
