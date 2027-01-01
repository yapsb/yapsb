//! Native browser media. Resolve a typed slot, never a caller-supplied blob key.
use super::{decimal, load, media, write_headers, BlobId, Variant, MAX_BYTES, MISSING, TOO_LARGE};
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::{self, Write},
    ops::Range,
    path::Path,
};
use yapsb::domain::{File, FileCollection};

enum Action {
    Thumbnail,
    View,
    Download,
}

pub(super) struct Request {
    id: i64,
    position: Option<i64>,
    action: Action,
    head: bool,
    range: String,
}

impl Request {
    pub(super) fn parse(mut fields: BTreeMap<&str, &str>) -> Result<Self> {
        ensure!(fields.remove("MEDIA_ACTION") == Some("native"));
        let head = match fields.remove("REQUEST_METHOD") {
            Some("GET") => false,
            Some("HEAD") => true,
            _ => bail!("expected GET or HEAD"),
        };
        let uri = fields.remove("REQUEST_URI").context("missing URI")?;
        let range = fields.remove("HTTP_RANGE").unwrap_or_default();
        ensure!(fields.is_empty());
        ensure!(range.bytes().all(|b| matches!(b, b'\t' | b' '..=b'~')));

        // Match raw path components. Queries, escapes and aliases never normalize.
        let parts: Vec<_> = uri.split('/').collect();
        let (id, position, action) = match parts.as_slice() {
            ["", "media", id, "file", action] => (id, None, action),
            ["", "media", id, "entry", pos, action] => {
                let position = pos.parse::<i64>()?;
                ensure!(position.to_string() == *pos);
                (id, Some(position), action)
            }
            _ => bail!("invalid media path"),
        };
        let action = match *action {
            "thumbnail" => Action::Thumbnail,
            "view" => Action::View,
            "download" => Action::Download,
            _ => bail!("invalid media action"),
        };
        Ok(Self {
            id: decimal(id)?.try_into()?,
            position,
            action,
            head,
            range: range.to_owned(),
        })
    }

    fn select(&self, kind: &str, data: &serde_json::Value) -> Result<BlobId> {
        let key = match (kind, self.position) {
            ("File", None) => File::deserialize(data)?.blob,
            ("FileCollection", Some(pos)) => FileCollection::deserialize(data)?
                .entries
                .get_at(pos)
                .context("unknown position")?
                .blob
                .clone(),
            _ => bail!("not a file slot"),
        };
        if matches!(self.action, Action::View) {
            ensure!(media::mime(&key.as_str()[65..]).is_some());
        }
        Ok(key)
    }

    pub(super) fn respond(&self, root: Option<&Path>, out: &mut impl Write) -> io::Result<()> {
        let variant = match self.action {
            Action::Thumbnail => Variant::Thumbnail,
            _ => Variant::Original,
        };
        let (key, bytes) = match load(root, self.id, MAX_BYTES, variant, |kind, data| {
            self.select(kind, data)
        }) {
            Ok((key, Some(bytes))) => (key, bytes),
            Ok((_, None)) => return error(out, TOO_LARGE),
            Err(_) => return error(out, MISSING),
        };
        let ext = &key.as_str()[65..];
        let mime = match self.action {
            Action::Thumbnail => "image/jpeg",
            Action::Download => "application/octet-stream",
            Action::View => match media::mime(ext).filter(|mime| media::matches(mime, &bytes)) {
                Some(mime) => mime,
                None => return error(out, MISSING),
            },
        };

        // Only GET uses Range, and only after verifying the entire representation.
        let total = bytes.len();
        let range = if self.head { "" } else { &self.range };
        let body = match byte_range(range, total) {
            Ok(None) => {
                write_headers(out, "200 OK", mime, total)?;
                &bytes[..]
            }
            Ok(Some(part)) => {
                write_headers(out, "206 Partial Content", mime, part.len())?;
                write!(
                    out,
                    "Content-Range: bytes {}-{}/{total}\r\n",
                    part.start,
                    part.end - 1
                )?;
                &bytes[part]
            }
            Err(()) => {
                write_headers(
                    out,
                    "416 Range Not Satisfiable",
                    "application/octet-stream",
                    0,
                )?;
                write!(out, "Content-Range: bytes */{total}\r\n")?;
                &[][..]
            }
        };
        out.write_all(b"Accept-Ranges: bytes\r\nCross-Origin-Resource-Policy: same-origin\r\n")?;
        if matches!(self.action, Action::Download) {
            let suffix = if media::mime(ext).is_some() || matches!(ext, "pdf" | "txt") {
                ext
            } else {
                "bin"
            };
            write!(
                out,
                "Content-Disposition: attachment; filename=\"download.{suffix}\"\r\n\r\n"
            )?;
        } else {
            out.write_all(b"Content-Disposition: inline\r\n\r\n")?;
        }
        if !self.head {
            out.write_all(body)?;
        }
        Ok(())
    }
}

pub(super) fn error(out: &mut impl Write, status: &str) -> io::Result<()> {
    write_headers(out, status, "application/octet-stream", 0)?;
    out.write_all(b"Cross-Origin-Resource-Policy: same-origin\r\n\r\n")
}

// None means ignore the header (unknown unit or multiple ranges). Large decimal
// values saturate: an enormous start misses, an enormous end/suffix clips.
fn byte_range(value: &str, total: usize) -> Result<Option<Range<usize>>, ()> {
    fn number(s: &str) -> Result<usize, ()> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(());
        }
        Ok(s.parse().unwrap_or(usize::MAX))
    }

    let Some((unit, spec)) = value.trim().split_once('=') else {
        return Ok(None);
    };
    if !unit.eq_ignore_ascii_case("bytes") || spec.contains(',') {
        return Ok(None);
    }
    let (first, last) = spec.split_once('-').ok_or(())?;
    let range = match (first, last) {
        ("", n) => total.saturating_sub(number(n)?)..total,
        (n, "") => number(n)?..total,
        (a, b) => number(a)?..number(b)?.saturating_add(1).min(total),
    };
    if range.is_empty() {
        return Err(());
    }
    Ok(Some(range))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_byte_range_or_full_response() {
        for ignored in ["", "pages=0-1", "bytes=1-2,4-5"] {
            assert_eq!(byte_range(ignored, 9), Ok(None));
        }
        for (spec, range) in [
            ("0-0", 0..1),
            ("4-", 4..9),
            ("-1", 8..9),
            ("-10", 0..9),
            ("1-1000000000000000000000000", 1..9),
            ("-999999999999999999999999", 0..9),
        ] {
            let header = format!("Bytes={spec}");
            assert_eq!(byte_range(&header, 9), Ok(Some(range)));
            assert_eq!(byte_range(&header, 0), Err(()));
        }
        for spec in [
            "-0",
            "-",
            "9-",
            "9-10",
            "2-1",
            "+1-3",
            "1--3",
            "999999999999999999999-",
            "x",
        ] {
            assert_eq!(byte_range(&format!("bytes={spec}"), 9), Err(()));
        }
    }
}
