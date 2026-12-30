//! The files a prompt may carry: which types, how large, and, for a prompt
//! from another device, whether each is what it says (D104).
//!
//! The types and caps are the same for everyone. What the desktop's own user
//! or the command line attaches is checked where it is sent, as it always
//! was. A paired or relayed device's attachments go through [`check_remote`]
//! first: the content must match the claimed type, and the name must be a
//! file's name, since some agents are given it as a `file://` address.
//!
//! The photos of `send_chat_photos` are stricter: see [`super::photos`].

use base64::Engine as _;
use serde_json::{Value, json};

use super::photos::{MAX_PHOTO_BYTES, max_encoded_len, sniff_image};

const MIB: usize = 1024 * 1024;

/// Every type that may be attached, with its largest size, decoded.
///
/// Mirrors the agent's side in `agent_mcp::tools::send_to_user::policy`. Keep
/// the two in sync: an agent may deliver what a user may attach.
const TYPES: &[(&str, usize)] = &[
    ("image/png", MAX_PHOTO_BYTES),
    ("image/jpeg", MAX_PHOTO_BYTES),
    ("image/gif", MAX_PHOTO_BYTES),
    ("image/webp", MAX_PHOTO_BYTES),
    (SVG, MAX_PHOTO_BYTES),
    (PDF, 20 * MIB),
    ("text/plain", MIB),
    ("text/csv", 2 * MIB),
    ("text/markdown", MIB),
    ("application/json", MIB),
];
const SVG: &str = "image/svg+xml";
const PDF: &str = "application/pdf";

/// Longest file name from another device, in bytes: the longest most file
/// systems hold.
const MAX_FILENAME_BYTES: usize = 255;

/// The largest size of an attachment of this type, or `None` when the type
/// cannot be attached.
pub fn max_bytes(media_type: &str) -> Option<usize> {
    let known = TYPES.iter().find(|(name, _)| *name == media_type);
    known.map(|(_, max)| *max)
}

/// Whether an agent is given the attachment as text.
pub fn is_text(media_type: &str) -> bool {
    matches!(
        media_type,
        "text/plain" | "text/csv" | "text/markdown" | "application/json"
    )
}

/// Check the `attachments` of a prompt or steer from another device before
/// anything is stored; the first one that fails refuses the whole message.
/// Every type stays allowed that may be attached at the desktop.
///
/// Only the name, type and bytes that were checked are kept. A `text_content`
/// the client added is dropped with the rest: the host reads the text from the
/// bytes, so the agent gets what is stored and shown.
pub fn check_remote(params: &mut Value) -> Result<(), String> {
    let list = match params.get_mut("attachments") {
        None | Some(Value::Null) => return Ok(()),
        Some(Value::Array(list)) => list,
        Some(_) => return Err("attachments must be a list".into()),
    };
    for (i, attachment) in list.iter_mut().enumerate() {
        check_one(attachment).map_err(|why| format!("Attachment {}: {why}", i + 1))?;
    }
    Ok(())
}

fn check_one(attachment: &mut Value) -> Result<(), String> {
    let text = |key: &str| {
        let value = attachment.get(key).and_then(Value::as_str);
        value.ok_or_else(|| format!("missing {key}"))
    };
    let filename = text("filename")?;
    check_filename(filename)?;
    let media_type = text("media_type")?;
    let max = max_bytes(media_type)
        .ok_or_else(|| format!("unsupported attachment type: {}", media_type.escape_debug()))?;
    let too_large = || format!("too large (at most {max} bytes for {media_type})");
    let encoded = text("data_base64")?;
    // Before anything is decoded.
    if encoded.len() > max_encoded_len(max) {
        return Err(too_large());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| "not valid base64".to_string())?;
    if bytes.len() > max {
        return Err(too_large());
    }
    if !content_matches(media_type, &bytes) {
        return Err(format!("the content is not {media_type}"));
    }
    *attachment = json!({
        "filename": filename,
        "media_type": media_type,
        "data_base64": encoded,
    });
    Ok(())
}

/// A name, not a path or an address: nothing the client chooses may point an
/// agent at a file on this machine.
fn check_filename(name: &str) -> Result<(), String> {
    if name.len() > MAX_FILENAME_BYTES {
        return Err(format!(
            "the file name is too long (at most {MAX_FILENAME_BYTES} bytes)"
        ));
    }
    let bad = |c: char| matches!(c, '/' | '\\') || c.is_control();
    if name.contains(bad) || matches!(name.trim(), "." | "..") {
        return Err("the file name must be a name, not a path".into());
    }
    Ok(())
}

fn content_matches(media_type: &str, bytes: &[u8]) -> bool {
    match media_type {
        SVG => text_of(bytes).is_some_and(is_svg),
        PDF => bytes.starts_with(b"%PDF-"),
        _ if is_text(media_type) => text_of(bytes).is_some(),
        _ => sniff_image(bytes).is_some_and(|(sniffed, _)| sniffed == media_type),
    }
}

/// `bytes` as text, by the rule the send path has for text files: UTF-8, and
/// no NUL near the start, which means a binary file.
fn text_of(bytes: &[u8]) -> Option<&str> {
    let start = &bytes[..bytes.len().min(8192)];
    let text = std::str::from_utf8(bytes).ok()?;
    (!start.contains(&0)).then_some(text)
}

/// Whether the first element is `<svg>`, after what XML allows before it: a
/// byte order mark, a declaration, comments and a document type.
fn is_svg(text: &str) -> bool {
    let mut rest = text.trim_start_matches('\u{FEFF}').trim_start();
    loop {
        let end = if rest.starts_with("<!--") {
            "-->"
        } else if rest.starts_with("<?") {
            "?>"
        } else if rest.starts_with("<!DOCTYPE") {
            // One with declarations of its own ends after their bracket.
            match (rest.find('['), rest.find('>')) {
                (Some(open), Some(close)) if open < close => "]>",
                _ => ">",
            }
        } else {
            break;
        };
        let Some((_, after)) = rest.split_once(end) else {
            return false;
        };
        rest = after.trim_start();
    }
    let Some(tag) = rest.strip_prefix('<') else {
        return false;
    };
    let name = tag
        .split(|c: char| c.is_whitespace() || matches!(c, '>' | '/'))
        .next()
        .unwrap_or_default();
    name == "svg" || name.ends_with(":svg")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn check(name: &str, media_type: &str, bytes: &[u8]) -> Result<(), String> {
        check_remote(&mut json!({ "attachments": [
            { "filename": name, "media_type": media_type, "data_base64": encode(bytes) },
        ]}))
    }

    /// One valid file of every type.
    const SAMPLES: &[(&str, &[u8])] = &[
        ("image/png", b"\x89PNG\r\n\x1a\nrest"),
        ("image/jpeg", b"\xFF\xD8\xFF\xE0rest"),
        ("image/gif", b"GIF89arest"),
        ("image/webp", b"RIFF\x04\0\0\0WEBPVP8 "),
        (SVG, b"<svg xmlns='http://www.w3.org/2000/svg'/>"),
        (PDF, b"%PDF-1.7\n\xE2\xE3"),
        ("text/plain", "naïve\ttext\r\n".as_bytes()),
        ("text/csv", b"a,b\n1,2\n"),
        ("text/markdown", b"# Title"),
        ("application/json", b"{\"a\": 1}"),
    ];

    /// D104: every type that may be attached at the desktop may still be sent
    /// from another device.
    #[test]
    fn every_type_is_accepted_when_its_content_matches() {
        let types: Vec<_> = TYPES.iter().map(|(name, _)| *name).collect();
        let sampled: Vec<_> = SAMPLES.iter().map(|(name, _)| *name).collect();
        assert_eq!(types, sampled);
        for (media_type, bytes) in SAMPLES {
            assert_eq!(check("a file", media_type, bytes), Ok(()), "{media_type}");
        }
        assert_eq!(check("", "text/plain", b""), Ok(()), "an empty note");
        assert!(check("a", "application/zip", b"PK").is_err());
        assert!(check("a", "Image/PNG", SAMPLES[0].1).is_err());
    }

    #[test]
    fn content_of_another_type_is_refused() {
        for (claimed, _) in SAMPLES {
            for (actual, bytes) in SAMPLES {
                // Any readable text may be called plain text, CSV or the like.
                let fits = is_text(claimed) && text_of(bytes).is_some();
                if claimed == actual || fits {
                    continue;
                }
                let why = check("a", claimed, bytes).expect_err(actual);
                assert!(why.contains(claimed), "{actual} as {claimed}: {why}");
            }
            if !is_text(claimed) {
                assert!(check("a", claimed, b"").is_err(), "empty {claimed}");
            }
        }
        for bytes in [&b"caf\xE9"[..], b"a\0b"] {
            for (media_type, _) in SAMPLES.iter().filter(|(t, _)| is_text(t) || *t == SVG) {
                assert!(check("a", media_type, bytes).is_err(), "{media_type}");
            }
        }
        // Not only near the start.
        let late = [vec![b'a'; 10_000], vec![0xE9]].concat();
        assert!(check("a", "text/plain", &late).is_err());
    }

    #[test]
    fn an_svg_starts_with_an_svg_element() {
        for svg in [
            "\u{FEFF}<?xml version=\"1.0\"?>\n<!-- a > b -->\n<svg></svg>",
            "<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"u\">\n<svg\nwidth='1'/>",
            "<!DOCTYPE svg [<!ENTITY ns \"u\">]><svg:svg/>",
        ] {
            assert_eq!(check("a.svg", SVG, svg.as_bytes()), Ok(()), "{svg}");
        }
        for other in [
            "",
            "<html><svg/></html>",
            "<!-- <svg/>",
            "<svgx/>",
            "svg",
            "<!DOCTYPE html><html/>",
        ] {
            assert!(check("a.svg", SVG, other.as_bytes()).is_err(), "{other}");
        }
    }

    #[test]
    fn each_type_keeps_its_cap() {
        for (media_type, start) in SAMPLES {
            let max = max_bytes(media_type).unwrap();
            let sized = |len: usize| {
                let mut bytes = start.to_vec();
                bytes.resize(len, b' ');
                check("a", media_type, &bytes)
            };
            assert_eq!(sized(max), Ok(()), "{media_type}");
            let why = sized(max + 1).unwrap_err();
            assert!(why.contains("too large"), "{media_type}: {why}");
        }
        // Refused by its length, without decoding.
        let mut huge = json!({ "attachments": [{
            "filename": "a", "media_type": "text/plain", "data_base64": "!".repeat(2 * MIB),
        }]});
        assert!(check_remote(&mut huge).unwrap_err().contains("too large"));
    }

    #[test]
    fn a_name_that_is_a_path_is_refused() {
        for name in [
            "/etc/passwd",
            "../secret",
            "a/b",
            "file:///etc/passwd",
            "C:\\Users\\kim\\id",
            "..",
            ".",
            "a\nb",
            "a\0",
        ] {
            let why = check(name, "text/plain", b"x").unwrap_err();
            assert!(why.contains("not a path"), "{name:?}: {why}");
        }
        for name in [
            "notes.txt",
            "Screenshot 10:30.png",
            ".env",
            "a..b",
            "写真.png",
        ] {
            assert_eq!(check(name, "text/plain", b"x"), Ok(()), "{name}");
        }
        assert!(check(&"a".repeat(256), "text/plain", b"x").is_err());
    }

    /// The agent reads the text of the stored bytes, not another one the
    /// client put next to them, and nothing unchecked goes on to the host.
    #[test]
    fn only_what_was_checked_is_kept() {
        let mut params = json!({ "attachments": [{
            "filename": "a.txt", "media_type": "text/plain", "data_base64": encode(b"shown"),
            "text_content": "hidden", "path": "/etc/passwd",
        }], "content": "hi" });
        check_remote(&mut params).unwrap();
        let kept = json!({
            "filename": "a.txt", "media_type": "text/plain", "data_base64": encode(b"shown"),
        });
        assert_eq!(params, json!({ "attachments": [kept], "content": "hi" }));
    }

    #[test]
    fn malformed_lists_are_refused_and_none_is_fine() {
        for fine in [
            json!({}),
            json!({ "attachments": null }),
            json!({ "attachments": [] }),
        ] {
            assert_eq!(check_remote(&mut fine.clone()), Ok(()));
        }
        for bad in [
            json!("x"),
            json!(["x"]),
            json!([{ "filename": "a", "media_type": "text/plain" }]),
            json!([{ "media_type": "text/plain", "data_base64": "" }]),
            json!([{ "filename": "a", "media_type": "text/plain", "data_base64": "%" }]),
        ] {
            let mut params = json!({ "attachments": bad });
            assert!(check_remote(&mut params).is_err(), "{params}");
        }
        // The second one is found too, and named.
        let ok = json!({ "filename": "a", "media_type": "text/plain", "data_base64": "" });
        let bad = json!({ "filename": "/a", "media_type": "text/plain", "data_base64": "" });
        let why = check_remote(&mut json!({ "attachments": [ok, bad] })).unwrap_err();
        assert!(why.starts_with("Attachment 2: "), "{why}");
    }
}
