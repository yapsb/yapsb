//! One SCGI exchange per process. Only a trusted, authenticating gateway may
//! connect; it and the service manager bound connections and request duration.
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};
use yapsb::{
    config::Config,
    domain::{BlobId, MODEL},
    import, repository, validation, SB, SB_FILE,
};

mod codec;
mod thumbnail;

const MAX_BODY: usize = 1024;
const MAX_BYTES: u64 = 32 * 1024 * 1024;
const INVALID: &str = "400 Bad Request";
const MISSING: &str = "404 Not Found";
const TOO_LARGE: &str = "413 Payload Too Large";

fn decimal(s: &str) -> Result<u64> {
    ensure!(!s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit()));
    Ok(s.parse()?)
}

fn content_length(input: &mut impl Read) -> Result<usize> {
    // The fixed five fields fit comfortably even with a 20-digit body length.
    let mut buf = [0; 256];
    let mut len = 0;
    loop {
        let mut byte = [0];
        input.read_exact(&mut byte)?;
        if byte[0] == b':' {
            break;
        }
        ensure!(byte[0].is_ascii_digit());
        len = len * 10 + usize::from(byte[0] - b'0');
        ensure!((1..=buf.len()).contains(&len));
    }
    input.read_exact(&mut buf[..len])?;
    let mut comma = [0];
    input.read_exact(&mut comma)?;
    ensure!(comma == [b',']);
    let headers = std::str::from_utf8(&buf[..len])?;
    let mut fields = headers
        .strip_suffix('\0')
        .context("missing NUL")?
        .split('\0');
    ensure!(fields.next() == Some("CONTENT_LENGTH"));
    let size = decimal(fields.next().context("missing length")?)?;
    let mut required = BTreeMap::from([
        ("SCGI", "1"),
        ("REQUEST_METHOD", "POST"),
        ("CONTENT_TYPE", "application/json"),
        ("PREVIEW_ACTION", "preview"),
    ]);
    while let Some(name) = fields.next() {
        let value = fields.next().context("missing value")?;
        ensure!(required.remove(name) == Some(value));
    }
    ensure!(required.is_empty());
    Ok(size.try_into()?)
}

#[derive(Default, Deserialize, Debug, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Variant {
    #[default]
    Original,
    Thumbnail,
}

fn parse(body: &[u8]) -> Result<(i64, BlobId, u64, Variant)> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct Request {
        id: String,
        key: BlobId,
        max_bytes: u64,
        #[serde(default)]
        variant: Variant,
    }
    let request: Request = import::strict_json(body)?;
    ensure!((1..=MAX_BYTES).contains(&request.max_bytes));
    if matches!(request.variant, Variant::Thumbnail) {
        ensure!(request.max_bytes == thumbnail::MAX_OUTPUT as u64);
    }
    Ok((
        decimal(&request.id)?.try_into()?,
        request.key,
        request.max_bytes,
        request.variant,
    ))
}

fn load(
    root: Option<&Path>,
    id: i64,
    key: &BlobId,
    limit: u64,
    variant: Variant,
) -> Result<Option<Vec<u8>>> {
    let root = std::path::absolute(root.context("explicit workspace required")?)?;
    ensure!(root.symlink_metadata()?.is_dir());
    let lock = File::open(&root)?;
    fs2::FileExt::try_lock_shared(&lock)?;
    ensure!(repository::has_database(&root)?);
    {
        let sb = SB::open_readonly(root.join(SB_FILE), &MODEL)?;
        let object = sb.get(id)?;
        let kind = object["type"].as_str().context("missing type")?;
        ensure!(validation::object_digests(kind, &object["data"])?.contains(key.as_str()));
    }
    // Even a warm thumbnail must pass the same live owner check first.
    let config = Config::load(&root)?;
    match variant {
        Variant::Original => config.store(&root)?.get_limited(key, limit),
        Variant::Thumbnail => thumbnail::get(&root, &config, key),
    }
}

fn process(
    root: Option<&Path>,
    mut input: impl Read,
) -> Result<(&'static str, Vec<u8>), &'static str> {
    let size = content_length(&mut input).map_err(|_| INVALID)?;
    if size > MAX_BODY {
        return Err(TOO_LARGE);
    }
    // Never wait for EOF: the gateway is waiting for our reply on this socket.
    let mut body = [0; MAX_BODY];
    input.read_exact(&mut body[..size]).map_err(|_| INVALID)?;
    let (id, key, limit, variant) = parse(&body[..size]).map_err(|_| INVALID)?;
    let bytes = load(root, id, &key, limit, variant)
        .map_err(|_| MISSING)?
        .ok_or(TOO_LARGE)?;
    let mime = match variant {
        Variant::Original => "application/octet-stream",
        Variant::Thumbnail => "image/jpeg",
    };
    Ok((mime, bytes))
}

pub fn run(root: Option<&Path>) -> io::Result<()> {
    let (status, mime, bytes) = match process(root, io::stdin().lock()) {
        Ok((mime, bytes)) => ("200 OK", mime, bytes),
        Err(status) => (status, "application/octet-stream", Vec::new()),
    };
    let mut out = io::stdout().lock();
    write!(
        out,
        "Status: {status}\r\n\
         Content-Type: {mime}\r\n\
        Content-Length: {}\r\n\
        Cache-Control: private, no-store\r\n\
        X-Content-Type-Options: nosniff\r\n\
        Content-Disposition: attachment\r\n\r\n",
        bytes.len()
    )?;
    out.write_all(&bytes)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "CONTENT_LENGTH\x001024\0PREVIEW_ACTION\0preview\0SCGI\x001\0REQUEST_METHOD\0POST\0CONTENT_TYPE\0application/json\0";

    fn frame(headers: &str) -> String {
        format!("{}:{headers},", headers.len())
    }

    #[test]
    fn exact_scgi_fields_and_netstring() {
        let valid = frame(HEAD);
        assert_eq!(content_length(&mut valid.as_bytes()).unwrap(), 1024);
        for invalid in [
            format!("0{valid}"),
            format!("+{valid}"),
            "99999999999999999999999:".into(),
            valid.replace(',', ";"),
            frame(HEAD.trim_end_matches('\0')),
            frame(&HEAD.replace("POST", "GET")),
            frame(&HEAD.replace("application/json", "application/json; charset=utf-8")),
            frame(&HEAD.replace("preview", "other")),
            frame(&HEAD.replace("SCGI\x001\0", "")),
            frame(&HEAD.replace("SCGI\x001", "SCGI\x000")),
            frame(&HEAD.replace("1024", "01024")),
            frame(&format!("{HEAD}HTTP_COOKIE\0test\0")),
            frame(&format!("{HEAD}SCGI\x001\0")),
            frame(&format!("{HEAD}CONTENT_LENGTH\x001024\0")),
            frame(&format!("SCGI\x001\0{}", HEAD.replace("SCGI\x001\0", ""))),
        ] {
            assert!(content_length(&mut invalid.as_bytes()).is_err());
        }
    }

    #[test]
    fn body_is_bounded_and_exactly_one_frame_is_consumed() {
        let oversized = frame(&HEAD.replace("1024", "1025"));
        assert_eq!(process(None, oversized.as_bytes()), Err(TOO_LARGE));
        assert_eq!(process(None, frame(HEAD).as_bytes()), Err(INVALID));
        let body = format!(
            r#"{{"id":"1","key":"{}.bin","maxBytes":1}}"#,
            "a".repeat(64)
        );
        let input = format!("{}{body:1024}next", frame(HEAD));
        let mut input = input.as_bytes();
        assert_eq!(process(None, &mut input), Err(MISSING));
        assert_eq!(input, b"next");
    }

    #[test]
    fn strict_named_json_fields_and_ranges() {
        let key = format!("{}.bin", "a".repeat(64));
        let valid = format!(r#"{{"id":"1","key":"{key}","maxBytes":33554432}}"#);
        assert!(parse(valid.as_bytes()).is_ok());
        assert!(parse(valid.replace("\"1\"", "\"9223372036854775807\"").as_bytes()).is_ok());
        for id in [
            "1",
            "null",
            "\"\"",
            "\"+1\"",
            "\"-1\"",
            "\"0\"",
            "\"01\"",
            "\"9223372036854775808\"",
        ] {
            assert!(parse(valid.replace("\"1\"", id).as_bytes()).is_err());
        }
        for size in ["0", "-1", "33554433", "1.0", "1e2", "\"1\"", "true"] {
            assert!(parse(valid.replace("33554432", size).as_bytes()).is_err());
        }
        for bad in [
            valid.replace(".bin", ""),
            valid.replace(".bin", ".BIN"),
            valid.replace(&key, &format!("../{key}")),
            valid.replace('{', r#"{"id":"1","#),
            valid.replace('{', r#"{"extra":true,"#),
            valid.replace("maxBytes", "max_bytes"),
            valid.replace('{', r#"{"variant":null,"#),
            valid.replace('{', r#"{"variant":"poster","#),
            valid.replace('{', r#"{"variant":"thumbnail","#),
            format!("{valid}{{}}"),
            format!(r#"["1","{key}",1]"#),
        ] {
            assert!(parse(bad.as_bytes()).is_err());
        }
    }
}
