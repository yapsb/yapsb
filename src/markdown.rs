//! Only parsed link destinations can bind an object. No fetches or path access.
use crate::domain::BlobId;
use anyhow::{bail, ensure, Context, Result};
use pulldown_cmark::{BrokenLink, Event, LinkType, Options, Parser, Tag};
use std::ops::Range;
use stuffbase::schema::{Address, Token};

pub enum Target {
    Blob(BlobId),
    File(Address, Option<i64>),
    Entity(Address),
}
pub struct Occurrence {
    pub target: Target,
    pub span: Range<usize>,
}

fn address(s: &str) -> Result<Address> {
    if let Some(key) = s.strip_prefix('@') {
        ensure!(
            key.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-:/".contains(&c)),
            "invalid Markdown key"
        );
        return Ok(Address::Local(Token::new(key).map_err(anyhow::Error::msg)?));
    }
    let id = s
        .parse::<i64>()
        .context("expected a Markdown key or entity ID")?;
    ensure!(id > 0 && id.to_string() == s, "invalid Markdown ID");
    Ok(Address::Stored(id as u128))
}

fn file_target(s: &str) -> Result<Target> {
    let (id, pos) = match s.split_once('#') {
        None => (s, None),
        Some((id, position)) => {
            let n = position
                .parse::<i64>()
                .context("invalid collection position")?;
            ensure!(
                n.to_string() == position,
                "noncanonical collection position"
            );
            (id, Some(n))
        }
    };
    Ok(Target::File(address(id)?, pos))
}

fn external(url: &str) -> bool {
    url.starts_with('#')
        || url.split_once(':').is_some_and(|(scheme, rest)| {
            if scheme.eq_ignore_ascii_case("mailto") {
                return !rest.is_empty();
            }
            (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
                && rest
                    .strip_prefix("//")
                    .is_some_and(|host| !host.is_empty() && !host.starts_with(['/', '?', '#']))
        })
}

/// Syntax preflight only. Local keys and referenced records are checked on import.
pub fn valid_markdown(s: &str) -> bool {
    links(s).is_ok()
}

pub fn links(s: &str) -> Result<Vec<Occurrence>> {
    let mut result = Vec::new();
    // An undefined shortcut such as [smile] can be literal text, unlike [x][id].
    let mut unresolved = false;
    let broken = |link: BrokenLink<'_>| {
        unresolved |= matches!(link.link_type, LinkType::Reference | LinkType::Collapsed);
        None
    };
    let events = Parser::new_with_broken_link_callback(s, Options::ENABLE_TABLES, Some(broken));
    for (event, range) in events.into_offset_iter() {
        let (url, kind, image) = match event {
            Event::Start(Tag::Link {
                link_type: LinkType::Email,
                ..
            }) => continue,
            Event::Start(Tag::Link {
                dest_url,
                link_type,
                ..
            }) => (dest_url, link_type, false),
            Event::Start(Tag::Image {
                dest_url,
                link_type,
                ..
            }) => (dest_url, link_type, true),
            Event::Html(_) | Event::InlineHtml(_) => bail!("raw HTML is not supported"),
            _ => continue,
        };
        if let Some(key) = url.strip_prefix("blob:") {
            result.push(Occurrence {
                target: Target::Blob(BlobId::parse(key).context("invalid blob: destination")?),
                span: range,
            });
            continue;
        }
        if !image && external(&url) {
            continue;
        }
        let target = if let Some(value) = url.strip_prefix("file:") {
            file_target(value)?
        } else if let Some(value) = url.strip_prefix("entity:") {
            ensure!(!image, "an inline image must target file bytes");
            Target::Entity(address(value)?)
        } else {
            bail!("unsupported Markdown destination")
        };
        // Limit rewrites to unambiguous literal inline URLs. Offsets refer to UTF-8
        // source bytes, not the decoded label, title or shared reference definition.
        ensure!(
            kind == LinkType::Inline && s[range.clone()].ends_with(&format!("]({url})")),
            "use a literal inline destination for file: and entity:"
        );
        let end = range.end - 1;
        result.push(Occurrence {
            target,
            span: end - url.len()..end,
        });
    }
    ensure!(!unresolved, "undefined Markdown reference");
    Ok(result)
}

/// Nested image links produce outer events first; source spans may arrive out of order.
pub fn rewrite(body: &mut String, mut edits: Vec<(Range<usize>, String)>) -> Result<()> {
    edits.sort_unstable_by_key(|e| e.0.start);
    let mut out = String::with_capacity(body.len());
    let mut start = 0;
    for (span, value) in edits {
        out.push_str(
            body.get(start..span.start)
                .context("overlapping Markdown references")?,
        );
        out.push_str(&value);
        start = span.end;
    }
    out.push_str(&body[start..]);
    *body = out;
    Ok(())
}
