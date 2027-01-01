//! One verified original in, one bounded JPEG out. No names or paths from the request.
use anyhow::{ensure, Context, Result};
use std::{
    io::{Read, Seek, Write},
    process::{Command, Stdio},
};

const MAX_JPEG: u64 = 256 * 1024;

enum Source {
    Visual(&'static str),
    Audio(&'static str),
    Pdf,
}

fn source(extension: &str) -> Option<Source> {
    use Source::*;
    Some(match extension {
        "jpg" | "jpeg" => Visual("jpeg_pipe"),
        "png" => Visual("png_pipe"),
        "gif" => Visual("gif"),
        "webp" => Visual("webp_pipe"),
        "mp4" | "m4v" | "mov" => Visual("mov"),
        "webm" => Visual("matroska"),
        "ogv" => Visual("ogg"),
        "wav" => Audio("wav"),
        "mp3" => Audio("mp3"),
        "flac" => Audio("flac"),
        "ogg" | "oga" | "opus" => Audio("ogg"),
        "m4a" => Audio("mov"),
        "pdf" => Pdf,
        _ => return None,
    })
}

pub(super) fn supported(extension: &str) -> bool {
    source(extension).is_some()
}

fn decoder(source: Source) -> Command {
    let mut cmd = Command::new("/usr/bin/timeout");
    cmd.env_clear()
        .current_dir("/")
        .stderr(Stdio::null())
        .args(["-k", "1", "8", "/usr/bin/prlimit"])
        .args(["--as=805306368", "--cpu=5", "--core=0", "--nofile=64"])
        .arg(format!("--fsize={MAX_JPEG}"))
        .arg("--");
    match source {
        Source::Pdf => {
            cmd.args(["/usr/bin/pdftoppm", "-q"])
                .args(["-f", "1", "-l", "1", "-singlefile"])
                .args(["-scale-to", "480", "-sz", "480"])
                .args(["-jpeg", "-jpegopt", "quality=80", "-"]);
        }
        Source::Visual(format) | Source::Audio(format) => {
            cmd.args(["/usr/bin/ffmpeg", "-nostdin", "-v", "quiet", "-xerror"])
                .args(["-cpucount", "1", "-threads", "1"])
                .args(["-filter_threads", "1", "-filter_complex_threads", "1"])
                .args(["-max_alloc", "268435456", "-max_pixels", "40000000"])
                .args(["-protocol_whitelist", "fd", "-f", format]);
            if format == "mov" {
                cmd.args(["-enable_drefs", "0", "-use_absolute_path", "0"]);
            }
            cmd.args(["-i", "fd:"]);
            if matches!(source, Source::Audio(_)) {
                // showwavespic buffers its input. Keep at most 60 s of 8 kHz mono.
                cmd.args([
                    "-filter_complex",
                    "[0:a:0]aformat=channel_layouts=mono:sample_rates=8000,\
                     atrim=end_sample=480000,apad=whole_len=480,\
                     showwavespic=s=480x160:colors=0x6ACFC1:scale=sqrt:filter=peak[v]",
                    "-map",
                    "[v]",
                ]);
            } else {
                // Exclude attached pictures and round even very thin images to at least 1 px.
                cmd.args(["-map", "0:V:0", "-vf"]).arg(
                    "scale='max(1,round(iw*min(1,480/max(iw,ih))))':\
                     'max(1,round(ih*min(1,480/max(iw,ih))))',setsar=1,sidedata=mode=delete",
                );
            }
            cmd.args(["-map_metadata", "-1", "-map_chapters", "-1", "-bitexact"])
                .args(["-frames:v", "1", "-threads", "1", "-c:v", "mjpeg"])
                // Avoid vertical chroma subsampling for one-row thumbnails.
                .args(["-q:v", "6", "-pix_fmt", "yuvj422p"])
                .args(["-f", "image2pipe", "fd:"]);
        }
    }
    cmd
}

// Check the baseline frame header emitted by either encoder, skipping complete
// marker segments rather than looking for a byte pattern inside a payload.
fn dimensions(jpeg: &[u8]) -> Option<(u16, u16)> {
    let mut rest = jpeg.strip_prefix(b"\xff\xd8")?.strip_suffix(b"\xff\xd9")?;
    let mut size = None;
    while let [0xff, marker, a, b, ..] = rest {
        let end = 2 + usize::from(u16::from_be_bytes([*a, *b]));
        let segment = rest.get(4..end)?;
        rest = &rest[end..];
        match marker {
            0xc0 => {
                let [8, h1, h2, w1, w2, ..] = segment else {
                    return None;
                };
                size = Some((
                    u16::from_be_bytes([*w1, *w2]),
                    u16::from_be_bytes([*h1, *h2]),
                ));
            }
            0xda if !rest.is_empty() => return size,
            _ => (),
        }
    }
    None
}

pub(super) fn render(extension: &str, bytes: &[u8]) -> Result<Vec<u8>> {
    let source = source(extension).context("unsupported thumbnail format")?;
    ensure!(!bytes.is_empty());
    // Anonymous regular files allow seeking (e.g. a trailing MOV index) and
    // enforce RLIMIT_FSIZE on stdout, unlike a pipe or Command::output().
    let mut input = tempfile::tempfile()?;
    input.write_all(bytes)?;
    input.rewind()?;
    let mut output = tempfile::tempfile()?;
    let status = decoder(source)
        .stdin(input)
        .stdout(output.try_clone()?)
        .status()?;
    ensure!(status.success(), "thumbnail decoder failed");
    output.rewind()?;
    let mut jpeg = Vec::new();
    output.take(MAX_JPEG + 1).read_to_end(&mut jpeg)?;
    ensure!(jpeg.len() as u64 <= MAX_JPEG);
    ensure!(matches!(dimensions(&jpeg), Some((1..=480, 1..=480))));
    Ok(jpeg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_formats_and_complete_headers() {
        for ext in "jpg jpeg png gif webp mp4 m4v mov webm ogv wav mp3 flac ogg oga opus m4a pdf"
            .split_whitespace()
        {
            assert!(supported(ext));
        }
        for ext in ["", "JPG", ".png", "svg", "html", "m3u8", "file:pdf"] {
            assert!(!supported(ext));
            assert!(render(ext, b"not a thumbnail").is_err());
        }
        assert!(render("pdf", b"").is_err());
        assert_eq!(dimensions(b"\xff\xd8\xff\xc0\x00\x01\xff\xd9"), None);
        assert_eq!(dimensions(b"\xff\xd8\xff\xc0\xff\xff\xff\xd9"), None);
    }

    #[test]
    #[ignore = "requires FFmpeg with fd protocol, prlimit and timeout"]
    fn tiny_png_is_reencoded_and_bad_data_fails_closed() {
        let png = hex::decode(
            "89504e470d0a1a0a0000000d49484452000000010000000108000000003a7e9b55\
             0000000a49444154789c636800000082008177cd72b60000000049454e44ae426082",
        )
        .unwrap();
        let jpeg = render("png", &png).unwrap();
        assert_eq!(dimensions(&jpeg), Some((1, 1)));
        assert!(render("png", b"not a png").is_err());
    }
}
