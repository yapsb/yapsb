//! YapSB's business model. The storage schema only sees built-in scalars.
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use stuffbase::schema::{
    fields, DateTime, Describe, Leaf, Link, List, Parent, Set, Shape, Text, Token, UInt,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct BlobId(Token);

impl BlobId {
    pub fn parse(s: &str) -> Result<Self> {
        ensure!(s.len() <= 255, "blob filename too long");
        let (digest, ext) = s.split_once('.').context("missing blob extension")?;
        ensure!(
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "expected 64 lowercase hex digits"
        );
        ensure!(
            !ext.is_empty()
                && ext
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b)),
            "invalid blob extension"
        );
        Ok(Self(Token::new(s).map_err(anyhow::Error::msg)?))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn digest(&self) -> &str {
        &self.as_str()[..64]
    }

    pub fn path(&self) -> String {
        format!("{}/{}", &self.digest()[..2], self.as_str())
    }
}

impl<'de> Deserialize<'de> for BlobId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

impl Describe for BlobId {
    const SHAPE: Shape = Token::SHAPE;
    fn visit(&self, path: &str, emit: &mut impl FnMut(&str, Leaf<'_>)) {
        self.0.visit(path, emit);
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Markdown(pub Text);

impl Describe for Markdown {
    const SHAPE: Shape = Shape::Atom("Text");
    fn visit(&self, path: &str, emit: &mut impl FnMut(&str, Leaf<'_>)) {
        self.0.visit(path, emit);
    }
}

// Only concrete types are accepted on the wire. Delegate traversal, binding and
// serialization to the generated structs, never to a second field-path table.
macro_rules! entities {
    ($($ty:ident),+ $(,)?) => {
        #[derive(Clone, Debug, Eq, PartialEq, Serialize)]
        #[serde(untagged)]
        pub enum Object { $($ty($ty)),+ }

        impl Object {
            pub(crate) fn decode(kind: &str, data: &Value) -> Result<Self> {
                check_objects(Shape::Object(MODEL.get(kind).context("unknown type")?.name), data)?;
                Ok(match kind {
                    $(stringify!($ty) => Self::$ty($ty::deserialize(data)?),)+
                    _ => bail!("expected a concrete entity"),
                })
            }

            pub fn visit(&self, path: &str, emit: &mut impl FnMut(&str, Leaf<'_>)) {
                match self { $(Self::$ty(x) => x.visit(path, emit)),+ }
            }

            /// Resolve temporary links in place; discard this value on error.
            pub fn resolve(&mut self, f: &mut impl FnMut(&'static str, &stuffbase::schema::Address) -> Result<u128>) -> Result<()> {
                match self { $(Self::$ty(x) => x.resolve(f)),+ }
            }

            pub fn kind(&self) -> &'static str {
                match self { $(Self::$ty(_) => stringify!($ty)),+ }
            }
        }
    }
}

// Feed one token stream to Stuffbase and retain only Entity roots for Object.
macro_rules! model_fields {
    (pub static $model:ident; $($rest:tt)*) => {
        fields! { pub static $model; $($rest)* }
        collect_entities!([] $($rest)*);
    };
}
macro_rules! collect_entities {
    ([$($names:ident,)*] unique $paths:tt; $($rest:tt)*) => {
        collect_entities!([$($names,)*] $($rest)*);
    };
    ([$($names:ident,)*] $(#[$attr:meta])* $name:ident : Entity $fields:tt $($rest:tt)*) => {
        collect_entities!([$($names,)* $name,] $($rest)*);
    };
    ([$($names:ident,)*] $(#[$attr:meta])* $name:ident : $kind:ident $fields:tt $($rest:tt)*) => {
        collect_entities!([$($names,)*] $($rest)*);
    };
    ([$($names:ident,)*]) => { entities!($($names),*); };
}

model_fields! {
    pub static MODEL;
    unique("Base.sources[].name", "Base.sources[].id");

    #[derive(Default)]
    Base: Abstract {
        #[serde(default)] sources: Set<Source>,
    }

    Source: Value {
        name: Token,
        id: Token,
        path: Option<Text>,
        original: Option<BlobId>,
    }

    // 值：随拥有者保存，没有独立来源。
    ResourceEntry: Value {
        resource: Link<Resource>,
        title: Option<Text>,
    }

    FileEntry: Value {
        title: Text,
        blob: BlobId,
    }

    // 当时的账号与署名；同一账号可以有不同历史署名。
    Identity: Entity {
        #[serde(default)] base: Parent<Base>,
        namespace: Option<Token>,
        value: Option<Token>,
        name: Option<Token>,
        relation: Option<Token>,
    }

    // 由人整理的联系人；不同联系人可以关联同一身份。
    Contact: Entity {
        #[serde(default)] base: Parent<Base>,
        name: Option<Token>,
        #[serde(default)] aliases: Set<Token>,
        #[serde(default)] identities: Set<Link<Identity>>,
        birthday: Option<DateTime>,
        relation: Option<Token>,
        #[serde(default)] is_self: bool,
    }

    // 抽象类型，禁止单独建档。creator 是当时的署名主体；subjects 是描述对象。
    #[derive(Default)]
    Record: Abstract {
        #[serde(default)] base: Parent<Base>,
        created: Option<DateTime>,
        creator: Option<Link<Identity>>,
        #[serde(default)] subjects: Set<Link<Contact>>,
    }

    // 来源记录可保留附件原名，整理稿可另有标题。
    #[derive(Default)]
    Resource: Abstract {
        #[serde(default)] record: Parent<Record>,
        title: Option<Text>,
        #[serde(default)] tags: Set<Token>,
    }

    File: Entity {
        #[serde(default)] resource: Parent<Resource>,
        blob: BlobId,
    }

    FileCollection: Entity {
        #[serde(default)] resource: Parent<Resource>,
        entries: List<FileEntry>,
    }

    #[derive(Default)]
    Message: Abstract {
        #[serde(default)] record: Parent<Record>,
        body: Option<Markdown>,
        #[serde(default)] files: List<ResourceEntry>,
    }

    // 创作与发布：同一篇创作可以发布多次，也允许仅发布文件。
    Writing: Entity {
        #[serde(default)] record: Parent<Record>,
        title: Option<Text>,
        body: Markdown,
        updated: Option<DateTime>,
        #[serde(default)] tags: Set<Token>,
    }

    Publication: Entity {
        #[serde(default)] record: Parent<Record>,
        writing: Option<Link<Writing>>,
        #[serde(default)] files: List<ResourceEntry>,
        device: Option<Token>,
        location: Option<Token>,
        reads: Option<UInt>,
        likes: Option<UInt>,
        #[serde(default)] like_users: List<Link<Identity>>,
    }

    // 回复边放在具体类型，以 Rust 类型保证不会跨类型回复。
    Comment: Entity {
        #[serde(default)] message: Parent<Message>,
        publication: Link<Publication>,
        reply_to: Option<Link<Comment>>,
    }

    Email: Entity {
        #[serde(default)] message: Parent<Message>,
        message_id: Option<Token>,
        title: Option<Text>,
        #[serde(default)] to: List<Link<Identity>>,
        #[serde(default)] cc: List<Link<Identity>>,
        #[serde(default)] bcc: List<Link<Identity>>,
        reply_to: Option<Link<Email>>,
    }

    // 参与者无序，包含所有明确的消息署名。消息有独立来源，按位置分页。
    Chat: Entity {
        #[serde(default)] base: Parent<Base>,
        name: Option<Token>,
        #[serde(default)] participants: Set<Link<Identity>>,
        #[serde(default)] messages: List<Link<ChatMessage>>,
    }

    ChatMessage: Entity {
        #[serde(default)] message: Parent<Message>,
        is_system: Option<bool>,
        reply_to: Option<Link<ChatMessage>>,
    }
}

impl Object {
    pub fn parse(kind: &str, data: &Value) -> Result<Self> {
        let mut object = Self::decode(kind, data)?;
        crate::validation::validate(&mut object, |_| Ok(()))?;
        Ok(object)
    }

    // BlobId lowers to an ordinary Token. Only typed fields identify originals;
    // a tag or source ID that happens to look like a filename is not a reference.
    pub(crate) fn visit_blobs(&self, mut emit: impl FnMut(&BlobId)) {
        let base = match self {
            Self::Identity(i) => &i.base,
            Self::Contact(c) => &c.base,
            Self::File(f) => {
                emit(&f.blob);
                &f.resource.record.base
            }
            Self::FileCollection(c) => {
                for entry in &c.entries {
                    emit(&entry.blob);
                }
                &c.resource.record.base
            }
            Self::Writing(w) => &w.record.base,
            Self::Publication(p) => &p.record.base,
            Self::Comment(c) => &c.message.record.base,
            Self::Email(e) => &e.message.record.base,
            Self::Chat(c) => &c.base,
            Self::ChatMessage(m) => &m.message.record.base,
        };
        for source in base.sources.iter() {
            if let Some(original) = &source.original {
                emit(original);
            }
        }
    }

    pub fn markdown_mut(&mut self) -> Option<&mut String> {
        let body = match self {
            Self::Writing(w) => return Some(&mut w.body.0),
            Self::Email(e) => &mut e.message.0.body,
            Self::Comment(c) => &mut c.message.0.body,
            Self::ChatMessage(m) => &mut m.message.0.body,
            _ => return None,
        };
        body.as_mut().map(|v| &mut v.0)
    }

    pub fn to_data(&self) -> Result<Value> {
        let mut data = serde_json::to_value(self)?;
        // Match the storage wire order, including sets changed by link resolution.
        let mut kind = self.kind();
        let mut node = &mut data;
        while let Some(def) = MODEL.get(kind) {
            for field in def.fields {
                if matches!(field.shape, Shape::Set(_)) {
                    node[field.name]
                        .as_array_mut()
                        .context("expected set")?
                        .sort_by_cached_key(Value::to_string);
                }
            }
            let Some((field, target)) = parent(kind) else {
                break;
            };
            node = &mut node[field];
            kind = target;
        }
        Ok(data)
    }
}

/// Expand parent defaults and check local rules. Links may still be package keys.
pub fn normalize(kind: &str, data: Value) -> Result<Value> {
    Object::parse(kind, &data)?.to_data()
}

// Serde structs also accept positional tuples. Require named JSON objects, and
// detect repeated source keys before Set deserialization collapses equal values.
fn check_objects(shape: Shape, data: &Value) -> Result<()> {
    match shape {
        Shape::Parent(name) | Shape::Object(name) => {
            let map = data.as_object().context("expected a JSON object")?;
            if name == "Base" {
                let mut seen = std::collections::BTreeSet::new();
                if let Some(sources) = data["sources"].as_array() {
                    for s in sources {
                        ensure!(
                            seen.insert((s["name"].as_str(), s["id"].as_str())),
                            "duplicate source key"
                        );
                    }
                }
            }
            for field in MODEL.get(name).context("unknown type")?.fields {
                if let Some(value) = map.get(field.name) {
                    check_objects(field.shape, value).context(field.name)?;
                }
            }
        }
        Shape::List(inner) | Shape::Set(inner) if matches!(inner, Shape::Object(_)) => {
            if let Some(items) = data.as_array() {
                for value in items {
                    check_objects(*inner, value)?;
                }
            } else if let Some(items) = data["positioned"].as_array() {
                for entry in items {
                    check_objects(*inner, &entry["value"])?;
                }
            }
        }
        _ => (),
    }
    Ok(())
}

pub(crate) fn parent(kind: &str) -> Option<(&'static str, &'static str)> {
    MODEL.get(kind)?.fields.iter().find_map(|f| match f.shape {
        Shape::Parent(target) => Some((f.name, target)),
        _ => None,
    })
}

/// Access the inherited field in normalized entity data, not in the envelope.
pub fn sources<'a>(mut kind: &str, mut data: &'a Value) -> Result<&'a Vec<Value>> {
    while kind != "Base" {
        let (field, target) = parent(kind).context("entity must inherit Base")?;
        data = data.get(field).context(field)?;
        kind = target;
    }
    data["sources"].as_array().context("expected Base.sources")
}

pub fn sources_mut<'a>(mut kind: &str, mut data: &'a mut Value) -> Result<&'a mut Vec<Value>> {
    while kind != "Base" {
        let (field, target) = parent(kind).context("entity must inherit Base")?;
        data = data.get_mut(field).context(field)?;
        kind = target;
    }
    data.get_mut("sources")
        .and_then(Value::as_array_mut)
        .context("expected Base.sources")
}
