//! Match Stuffbase Web's media.js signature and canvas checks before serving
//! native media. These are format gates, not a replacement for the decoder.

pub(super) fn mime(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "m4a" => "audio/mp4",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "ogv" => "video/ogg",
        _ => return None,
    })
}

pub(super) fn matches(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "audio/mpeg" => mp3(bytes),
        "audio/wav" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"),
        "audio/flac" => bytes.len() >= 42 && bytes.starts_with(b"fLaC"),
        "audio/ogg" | "video/ogg" => bytes.len() >= 27 && bytes.starts_with(b"OggS\0"),
        "audio/mp4" | "video/mp4" | "video/quicktime" => mp4(bytes),
        "video/webm" => {
            bytes.starts_with(b"\x1a\x45\xdf\xa3")
                && bytes[4..bytes.len().min(128)]
                    .windows(7)
                    .any(|w| w == b"\x42\x82\x84webm")
        }
        _ => {
            matches!(dimensions(mime, bytes), Some((w @ 1..=32768, h @ 1..=32768)) if w * h <= 40_000_000)
        }
    }
}

fn dimensions(mime: &str, b: &[u8]) -> Option<(u32, u32)> {
    match mime {
        "image/jpeg" => jpeg(b),
        "image/png" if b.len() >= 33 && b.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") => Some((
            u32::from_be_bytes(b[16..20].try_into().ok()?),
            u32::from_be_bytes(b[20..24].try_into().ok()?),
        )),
        "image/gif" if b.len() >= 13 && (b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a")) => {
            Some((
                u16::from_le_bytes([b[6], b[7]]).into(),
                u16::from_le_bytes([b[8], b[9]]).into(),
            ))
        }
        "image/webp" if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") => {
            match b.get(12..16)? {
                b"VP8X" if b.len() >= 30 => Some((
                    u32::from_le_bytes([b[24], b[25], b[26], 0]) + 1,
                    u32::from_le_bytes([b[27], b[28], b[29], 0]) + 1,
                )),
                b"VP8L" if b.len() >= 25 && b[20] == 0x2f => {
                    let bits = u32::from_le_bytes(b[21..25].try_into().ok()?);
                    Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
                }
                b"VP8 " if b.len() >= 30 && &b[23..26] == b"\x9d\x01\x2a" => Some((
                    (u16::from_le_bytes([b[26], b[27]]) & 0x3fff).into(),
                    (u16::from_le_bytes([b[28], b[29]]) & 0x3fff).into(),
                )),
                _ => None,
            }
        }
        _ => None,
    }
}

// Originals can be progressive JPEGs. Skip entire segments up to the first
// start of frame, never hunting for markers inside payloads or scan data.
fn jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut rest = bytes.strip_prefix(b"\xff\xd8")?;
    loop {
        rest = rest.strip_prefix(b"\xff")?;
        while rest.first() == Some(&0xff) {
            rest = &rest[1..];
        }
        let (&marker, data) = rest.split_first()?;
        let len = usize::from(u16::from_be_bytes(data.get(..2)?.try_into().ok()?));
        let segment = data.get(2..len)?;
        match marker {
            0xda | 0xd9 => return None,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                let [_, h1, h2, w1, w2, _, ..] = segment else {
                    return None;
                };
                return Some((
                    u16::from_be_bytes([*w1, *w2]).into(),
                    u16::from_be_bytes([*h1, *h2]).into(),
                ));
            }
            _ => rest = &data[len..],
        }
    }
}

fn mp3(mut b: &[u8]) -> bool {
    if b.starts_with(b"ID3") {
        if b.len() < 10 || !(2..=4).contains(&b[3]) || b[6..10].iter().any(|&n| n > 127) {
            return false;
        }
        let len = b[6..10]
            .iter()
            .fold(0usize, |n, &v| n * 128 + usize::from(v));
        let header = if b[3] == 4 && b[5] & 16 != 0 { 20 } else { 10 };
        b = b.get(header + len..).unwrap_or_default();
    }
    b.len() >= 4
        && b[0] == 255
        && b[1] & 0xe6 == 0xe2
        && b[1] & 24 != 8
        && b[2] & 0xf0 != 0xf0
        && b[2] & 12 != 12
}

fn mp4(b: &[u8]) -> bool {
    if b.len() < 16 || &b[4..8] != b"ftyp" {
        return false;
    }
    let size = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
    (16..=b.len()).contains(&size)
        && matches!(
            &b[8..12],
            [b'i', b's', b'o', b'2'..=b'9' | b'm']
                | b"mp41"
                | b"mp42"
                | b"M4A "
                | b"M4V "
                | b"M4B "
                | b"avc1"
                | b"dash"
                | b"MSNV"
                | b"qt  "
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_signatures_and_truncation() {
        let ogg = [b"OggS\0".as_slice(), &[0; 22]].concat();
        let flac = [b"fLaC".as_slice(), &[0; 38]].concat();
        let mp4 = b"\0\0\0\x10ftypisom\0\0\0\0";
        let cases: &[(&str, &str, &[u8])] = &[
            (
                "jpg jpeg",
                "image/jpeg",
                b"\xff\xd8\xff\xe0\0\x03x\xff\xff\xc2\0\x08\x08\0\x02\0\x03\x01",
            ),
            ("gif", "image/gif", b"GIF89a\x01\0\x02\0\0\0\0"),
            (
                "webp",
                "image/webp",
                b"RIFF....WEBPVP8X........\0\0\0\0\0\0",
            ),
            ("webp", "image/webp", b"RIFF....WEBPVP8L....\x2f\0\0\0\0"),
            (
                "webp",
                "image/webp",
                b"RIFF....WEBPVP8 .......\x9d\x01\x2a\x02\0\x03\0",
            ),
            ("mp3", "audio/mpeg", b"ID3\x03\0\0\0\0\0\x01x\xff\xfb\x90\0"),
            ("wav", "audio/wav", b"RIFF....WAVE"),
            ("flac", "audio/flac", &flac),
            ("ogg oga opus", "audio/ogg", &ogg),
            ("ogv", "video/ogg", &ogg),
            ("m4a", "audio/mp4", mp4),
            ("mp4 m4v", "video/mp4", mp4),
            ("mov", "video/quicktime", mp4),
            ("webm", "video/webm", b"\x1a\x45\xdf\xa3\x42\x82\x84webm"),
        ];
        for &(extensions, kind, bytes) in cases {
            for ext in extensions.split_whitespace() {
                assert_eq!(mime(ext), Some(kind));
            }
            assert!(matches(kind, bytes), "{kind}");
            assert!(!matches(kind, b"<svg></svg>"));
            for end in 0..bytes.len() {
                assert!(!matches(kind, &bytes[..end]), "{kind} {end}");
            }
        }
        assert!(!matches("video/mp4", b"\0\0\0\x10ftypavif\0\0\0\0"));
        assert!(!matches("image/jpeg", b"\xff\xd8\xff\xe0\0\x01"));
        for ext in ["txt", "pdf", "svg", "html", "json", "bin"] {
            assert_eq!(mime(ext), None);
        }
    }

    #[test]
    fn image_canvas_budget() {
        let kind = mime("png").unwrap();
        let mut b = [0; 33];
        b[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        for (w, h, valid) in [
            (8000u32, 5000u32, true),
            (8001, 5000, false),
            (32769, 1, false),
            (0, 1, false),
            (1, u32::MAX, false),
        ] {
            b[16..20].copy_from_slice(&w.to_be_bytes());
            b[20..24].copy_from_slice(&h.to_be_bytes());
            assert_eq!(matches(kind, &b), valid);
            assert!(!matches(kind, &b[..32]));
        }
    }
}
