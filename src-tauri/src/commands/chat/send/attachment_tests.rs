//! What the desktop's own user and the command line may attach.

use super::{AttachmentInput, prepare_user_send};

const MIB: usize = 1024 * 1024;

fn attach(name: &str, media_type: &str, bytes: &[u8]) -> Result<Option<String>, String> {
    let input = AttachmentInput {
        filename: name.into(),
        media_type: media_type.into(),
        data_base64: claudette::base64_encode(bytes),
        text_content: None,
    };
    let sent = prepare_user_send("w", "c", None, "hi", Some(&[input]), None)?;
    assert_eq!(sent.att_models[0].filename, name);
    assert_eq!(sent.att_models[0].data, bytes);
    Ok(sent.cli_atts[0].text_content.clone())
}

/// Every type with its cap and the errors, as they were before other
/// devices' attachments got a check of their own (#1201): that one changes
/// nothing here, so a local path as a name and an image of another type are
/// still taken.
#[test]
fn local_attachments_keep_their_types_and_caps() {
    let image = 3_932_160;
    for (media_type, max, text) in [
        ("image/png", image, false),
        ("image/jpeg", image, false),
        ("image/gif", image, false),
        ("image/webp", image, false),
        ("image/svg+xml", image, false),
        ("application/pdf", 20 * MIB, false),
        ("text/plain", MIB, true),
        ("text/csv", 2 * MIB, true),
        ("text/markdown", MIB, true),
        ("application/json", MIB, true),
    ] {
        let mut bytes = b"%PDF-".to_vec();
        bytes.resize(max, b' ');
        let sent = attach("/tmp/a file", media_type, &bytes).unwrap();
        assert_eq!(sent.is_some(), text, "{media_type}");
        bytes.push(b' ');
        assert_eq!(
            attach("a", media_type, &bytes).unwrap_err(),
            format!("Attachment too large: {} bytes (max {max})", max + 1)
        );
    }
    for (media_type, bytes, error) in [
        (
            "application/zip",
            &b"PK"[..],
            "Unsupported attachment type: application/zip",
        ),
        (
            "application/pdf",
            b"PK",
            "Invalid PDF: missing %PDF- header",
        ),
        (
            "text/plain",
            b"a\0",
            "Invalid text/plain attachment: binary content detected",
        ),
        (
            "text/csv",
            b"\xE9",
            "Invalid text/csv attachment: payload is not valid UTF-8",
        ),
    ] {
        assert_eq!(attach("a", media_type, bytes).unwrap_err(), error);
    }
}
