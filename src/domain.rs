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

// A fixed-width, sign-biased Token preserves the full signed List position
// range and has the same order under textual and numeric comparisons.
pub fn encode_position(value: i64) -> String {
    format!("{:020}", (value as u64) ^ (1 << 63))
}

pub fn decode_position(token: &str) -> Result<i64> {
    ensure!(
        token.len() == 20 && token.bytes().all(|b| b.is_ascii_digit()),
        "expected a 20-digit position; see yapsb help guide identity"
    );
    let biased = token.parse::<u64>().context("position out of range")?;
    Ok((biased ^ (1 << 63)) as i64)
}

model_fields! {
    pub static MODEL;
    unique("Base.sources[].name", "Base.sources[].id");
    unique("ChatMessage.group", "ChatMessage.position");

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

    FileEntry: Value {
        title: Text,
        blob: BlobId,
    }

    Member: Value {
        identity: Link<Identity>,
        role: Option<Token>,
    }

    // members 为 None 表示原子身份；Some(空集) 仍是群体，允许匿名。
    Identity: Entity {
        #[serde(default)] base: Parent<Base>,
        namespace: Option<Token>,
        value: Option<Token>,
        name: Option<Token>,
        relation: Option<Token>,
        members: Option<Set<Member>>,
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
        #[serde(default)] tags: Set<Token>,
    }

    // 内容不持有传播记录；正文、附件等角色在使用方声明。
    #[derive(Default)]
    Content: Abstract {
        #[serde(default)] record: Parent<Record>,
        title: Option<Text>,
    }

    File: Entity {
        #[serde(default)] content: Parent<Content>,
        blob: BlobId,
    }

    FileCollection: Entity {
        #[serde(default)] content: Parent<Content>,
        entries: List<FileEntry>,
    }

    Writing: Entity {
        #[serde(default)] content: Parent<Content>,
        body: Markdown,
        updated: Option<DateTime>,
    }

    // 主帖无父帖，回复只记录直接父帖；根由回复链推导。
    Post: Entity {
        #[serde(default)] record: Parent<Record>,
        body: Option<Link<Writing>>,
        #[serde(default)] attachments: List<Link<Content>>,
        reply_to: Option<Link<Post>>,
        device: Option<Token>,
        location: Option<Token>,
        reads: Option<UInt>,
        likes: Option<UInt>,
        #[serde(default)] like_users: List<Link<Identity>>,
    }

    Email: Entity {
        #[serde(default)] record: Parent<Record>,
        message_id: Option<Token>,
        title: Option<Text>,
        body: Option<Link<Writing>>,
        #[serde(default)] attachments: Set<Link<Content>>,
        #[serde(default)] to: List<Link<Identity>>,
        #[serde(default)] cc: List<Link<Identity>>,
        #[serde(default)] bcc: List<Link<Identity>>,
        reply_to: Option<Link<Email>>,
    }

    ChatMessage: Entity {
        #[serde(default)] record: Parent<Record>,
        contents: List<Link<Content>>,
        group: Link<Identity>,
        position: Token,
        is_system: Option<bool>,
        reply_to: Option<Link<ChatMessage>>,
    }
}

/// One use of an original, without any source identifiers or content.
pub(crate) enum BlobField {
    SourceOriginal,
    FileBlob,
    EntryBlob(i64),
    WritingBody,
}

impl Object {
    pub fn parse(kind: &str, data: &Value) -> Result<Self> {
        let object = Self::decode(kind, data)?;
        crate::validation::validate(&object, |_| Ok(()))?;
        Ok(object)
    }

    // BlobId lowers to an ordinary Token. Only typed fields identify originals;
    // a tag or source ID that happens to look like a filename is not a reference.
    pub(crate) fn visit_blobs(&self, mut emit: impl FnMut(&BlobId)) {
        self.visit_blob_fields(|blob, _| emit(blob));
    }

    pub(crate) fn visit_blob_fields(&self, mut emit: impl FnMut(&BlobId, BlobField)) {
        let base = match self {
            Self::Identity(i) => &i.base,
            Self::Contact(c) => &c.base,
            Self::File(f) => {
                emit(&f.blob, BlobField::FileBlob);
                &f.content.record.base
            }
            Self::FileCollection(c) => {
                for (position, entry) in c.entries.positioned() {
                    emit(&entry.blob, BlobField::EntryBlob(position));
                }
                &c.content.record.base
            }
            Self::Writing(w) => &w.content.record.base,
            Self::Post(p) => &p.record.base,
            Self::Email(e) => &e.record.base,
            Self::ChatMessage(m) => &m.record.base,
        };
        for source in base.sources.iter() {
            if let Some(original) = &source.original {
                emit(original, BlobField::SourceOriginal);
            }
        }
    }

    pub fn to_data(&self) -> Result<Value> {
        let mut data = serde_json::to_value(self)?;
        // Match the storage wire order, including sets changed by link resolution.
        let mut kind = self.kind();
        let mut node = &mut data;
        while let Some(def) = MODEL.get(kind) {
            for field in def.fields {
                if matches!(field.shape, Shape::Set(_) | Shape::Option(Shape::Set(_)))
                    && !node[field.name].is_null()
                {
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
        Shape::Option(inner) if !data.is_null() => check_objects(*inner, data)?,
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
