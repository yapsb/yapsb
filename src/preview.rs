//! One SCGI exchange per request process. Only a trusted, authenticating
//! gateway may connect, including when using the optional listener pool.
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
mod media;
mod native;
mod pool;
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

enum Headers {
    Post(usize),
    Native(native::Request),
}

fn headers(input: &mut impl Read) -> Result<Headers> {
    // Bound the netstring, leaving room for a raw URI and a Range header.
    let mut buf = [0; 8192];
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
    let size = fields.next().context("missing length")?;
    let mut params = BTreeMap::new();
    while let Some(name) = fields.next() {
        let value = fields.next().context("missing value")?;
        ensure!(params.insert(name, value).is_none());
    }
    ensure!(params.remove("SCGI") == Some("1"));
    if size == "0" {
        return Ok(Headers::Native(native::Request::parse(params)?));
    }
    ensure!(len <= 256);
    ensure!(params.remove("REQUEST_METHOD") == Some("POST"));
    ensure!(params.remove("CONTENT_TYPE") == Some("application/json"));
    ensure!(params.remove("PREVIEW_ACTION") == Some("preview"));
    ensure!(params.is_empty());
    Ok(Headers::Post(decimal(size)?.try_into()?))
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
    limit: u64,
    variant: Variant,
    select: impl FnOnce(&str, &serde_json::Value) -> Result<BlobId>,
) -> Result<(BlobId, Option<Vec<u8>>)> {
    let root = std::path::absolute(root.context("explicit workspace required")?)?;
    ensure!(root.symlink_metadata()?.is_dir());
    let lock = File::open(&root)?;
    fs2::FileExt::try_lock_shared(&lock)?;
    ensure!(repository::has_database(&root)?);
    let key = {
        let sb = SB::open_readonly(root.join(SB_FILE), &MODEL)?;
        let object = sb.get(id)?;
        let kind = object["type"].as_str().context("missing type")?;
        select(kind, &object["data"])?
    };
    // Even a warm thumbnail must pass the same live owner check first.
    let config = Config::load(&root)?;
    let bytes = match variant {
        Variant::Original => config.store(&root)?.get_limited(&key, limit)?,
        Variant::Thumbnail => thumbnail::get(&root, &config, &key)?,
    };
    Ok((key, bytes))
}

fn post(
    root: Option<&Path>,
    size: usize,
    mut input: impl Read,
) -> Result<(&'static str, Vec<u8>), &'static str> {
    if size > MAX_BODY {
        return Err(TOO_LARGE);
    }
    // Never wait for EOF: the gateway is waiting for our reply on this socket.
    let mut body = [0; MAX_BODY];
    input.read_exact(&mut body[..size]).map_err(|_| INVALID)?;
    let (id, key, limit, variant) = parse(&body[..size]).map_err(|_| INVALID)?;
    let (_, bytes) = load(root, id, limit, variant, |kind, data| {
        ensure!(validation::object_digests(kind, data)?.contains(key.as_str()));
        Ok(key)
    })
    .map_err(|_| MISSING)?;
    let mime = match variant {
        Variant::Original => "application/octet-stream",
        Variant::Thumbnail => "image/jpeg",
    };
    Ok((mime, bytes.ok_or(TOO_LARGE)?))
}

fn write_headers(out: &mut impl Write, status: &str, mime: &str, len: usize) -> io::Result<()> {
    write!(
        out,
        "Status: {status}\r\n\
        Content-Type: {mime}\r\n\
        Content-Length: {len}\r\n\
        Cache-Control: private, no-store\r\n\
        X-Content-Type-Options: nosniff\r\n"
    )
}

fn exchange(root: Option<&Path>, mut input: impl Read, out: &mut impl Write) -> io::Result<()> {
    let size = match headers(&mut input) {
        Ok(Headers::Native(request)) => return request.respond(root, out),
        Ok(Headers::Post(size)) => size,
        Err(_) => return native::error(out, INVALID),
    };
    let (status, mime, bytes) = match post(root, size, input) {
        Ok((mime, bytes)) => ("200 OK", mime, bytes),
        Err(status) => (status, "application/octet-stream", Vec::new()),
    };
    write_headers(out, status, mime, bytes.len())?;
    out.write_all(b"Content-Disposition: attachment\r\n\r\n")?;
    out.write_all(&bytes)
}

pub fn run(root: &Path, workers: Option<u8>) -> Result<()> {
    if let Some(workers) = workers {
        return pool::run(root, workers);
    }
    let mut out = io::stdout().lock();
    exchange(Some(root), io::stdin().lock(), &mut out)?;
    Ok(out.flush()?)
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
        assert!(matches!(
            headers(&mut valid.as_bytes()),
            Ok(Headers::Post(1024))
        ));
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
            assert!(headers(&mut invalid.as_bytes()).is_err());
        }
    }

    #[test]
    fn native_headers_are_distinct_and_use_raw_canonical_paths() {
        const GET: &str = "CONTENT_LENGTH\x000\0SCGI\x001\0REQUEST_METHOD\0GET\0REQUEST_URI\0/media/1/file/view\0MEDIA_ACTION\0native\0";
        let valid = |h: &str| matches!(headers(&mut frame(h).as_bytes()), Ok(Headers::Native(_)));
        assert!(valid(GET));
        assert!(valid(&format!("{GET}HTTP_RANGE\0\0")));
        assert!(valid(&format!(
            "{GET}HTTP_RANGE\0bytes=0-{}\0",
            "9".repeat(256)
        )));
        assert!(valid(&GET.replace("GET", "HEAD").replace(
            "1/file/view",
            "9223372036854775807/entry/-9223372036854775808/thumbnail"
        )));
        for wrong in [
            GET.replace("\x000\0", "\x0000\0"),
            GET.replace("\x000\0", "\x001\0"),
            GET.replace("GET", "POST"),
            GET.replace("SCGI\x001\0", ""),
            GET.replace("native", "preview"),
            GET.replace("REQUEST_URI", "DOCUMENT_URI"),
            GET.replace("MEDIA_ACTION\0native\0", ""),
            format!("{GET}HTTP_COOKIE\0test\0"),
            format!("{GET}PREVIEW_ACTION\0preview\0"),
            format!("{GET}HTTP_RANGE\0\0HTTP_RANGE\0\0"),
            format!("{GET}HTTP_RANGE\0bytes=1-2\r\nfoo\0"),
            format!("{GET}CONTENT_LENGTH\x000\0"),
        ] {
            assert!(headers(&mut frame(&wrong).as_bytes()).is_err());
        }
        for path in [
            "0/file/view",
            "01/file/view",
            "+1/file/view",
            "-1/file/view",
            "9223372036854775808/file/view",
            "1/entry/+1/view",
            "1/entry/01/view",
            "1/entry/-0/view",
            "1/entry/9223372036854775808/view",
            "1/entry//view",
            "1/file/view?",
            "1/file/view?key=abc",
            "1/file/view/",
            "1/file/../view",
            "1/file/%76iew",
            "1/file/original",
            "1/blob/view",
        ] {
            assert!(!valid(&GET.replace("1/file/view", path)), "{path}");
        }
    }

    #[test]
    fn body_is_bounded_and_exactly_one_frame_is_consumed() {
        fn expect(input: impl Read, status: &str) {
            let mut reply = Vec::new();
            exchange(None, input, &mut reply).unwrap();
            assert!(reply.starts_with(format!("Status: {status}\r\n").as_bytes()));
            assert!(reply.ends_with(b"\r\n\r\n"));
        }
        let oversized = frame(&HEAD.replace("1024", "1025"));
        expect(oversized.as_bytes(), TOO_LARGE);
        expect(frame(HEAD).as_bytes(), INVALID);
        let body = format!(
            r#"{{"id":"1","key":"{}.bin","maxBytes":1}}"#,
            "a".repeat(64)
        );
        let input = format!("{}{body:1024}next", frame(HEAD));
        let mut input = input.as_bytes();
        expect(&mut input, MISSING);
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
