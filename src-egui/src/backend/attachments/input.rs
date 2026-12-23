//! Shared file limits and content checks for chat input. CLI bytes
//! are never resampled. Oversize composer photos can be fitted first.
use super::super::ComposerAttachment;
use std::sync::Arc;
pub const MAX_FILES: usize = 5;
const MAX_PHOTO_INPUT: usize = 20 * 1024 * 1024;

const ALLOWED_MIME: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/svg+xml",
    "application/pdf",
    "text/plain",
    "text/csv",
    "text/markdown",
    "application/json",
];

pub fn max_bytes(media_type: &str) -> usize {
    match media_type {
        "application/pdf" => 20 * 1024 * 1024,
        "text/csv" => 2 * 1024 * 1024,
        "text/plain" | "text/markdown" | "application/json" => 1024 * 1024,
        _ => 3_932_160,
    }
}

fn is_text(media_type: &str) -> bool {
    matches!(
        media_type,
        "text/plain" | "text/csv" | "text/markdown" | "application/json"
    )
}

pub fn supported(mime: &str) -> Result<(), String> {
    if !ALLOWED_MIME.contains(&mime) {
        return Err(format!("Unsupported attachment type: {mime}"));
    }
    Ok(())
}

pub fn file_limit(mime: &str) -> usize {
    if cfg!(claudette_image_bridge) && matches!(mime, "image/jpeg" | "image/png" | "image/webp") {
        MAX_PHOTO_INPUT
    } else {
        max_bytes(mime)
    }
}
pub fn from_file(
    filename: String,
    mime: &str,
    data: Vec<u8>,
) -> Result<ComposerAttachment, String> {
    #[cfg(claudette_image_bridge)]
    if data.len() > max_bytes(mime)
        && data.len() <= file_limit(mime)
        && let Some(image) = super::paste::compress(&data)
    {
        let stem = std::path::Path::new(&filename)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy();
        return checked(format!("{stem}.jpg"), "image/jpeg".into(), image, None);
    }
    checked(filename, mime.to_string(), data, None)
}

pub fn checked(
    filename: String,
    media_type: String,
    data: Vec<u8>,
    text_content: Option<String>,
) -> Result<ComposerAttachment, String> {
    supported(&media_type)?;
    let max = max_bytes(&media_type);
    if data.len() > max {
        return Err(format!(
            "Attachment too large: {} bytes (max {max})",
            data.len()
        ));
    }
    if media_type == "application/pdf" && !data.starts_with(b"%PDF-") {
        return Err("Invalid PDF: missing %PDF- header".to_string());
    }
    let text = if is_text(&media_type) {
        if data[..data.len().min(8192)].contains(&0) {
            return Err(format!(
                "Invalid {} attachment: binary content detected",
                media_type
            ));
        }
        let decoded = std::str::from_utf8(&data).map_err(|_| {
            format!(
                "Invalid {} attachment: payload is not valid UTF-8",
                media_type
            )
        })?;
        Some(text_content.unwrap_or_else(|| decoded.to_owned()))
    } else {
        None
    };
    Ok(ComposerAttachment {
        preview_id: uuid::Uuid::new_v4(),
        filename,
        media_type,
        data: Arc::new(data),
        text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drops_and_ipc_share_binary_checks_and_csv_limit() {
        for (mime, data) in [
            ("application/pdf", &b"not pdf"[..]),
            ("text/plain", b"hi\0"),
            ("text/csv", b"\xff"),
            ("unknown", b"x"),
        ] {
            assert!(from_file("f".into(), mime, data.to_vec()).is_err());
        }
        let bytes = vec![b'b'; 1024 * 1024 + 1];
        assert!(from_file("f.txt".into(), "text/plain", bytes.clone()).is_err());
        let file = from_file("f.csv".into(), "text/csv", bytes.clone()).unwrap();
        assert_eq!(file.text.unwrap().as_bytes(), bytes);
        assert!(checked("f.png".into(), "image/png".into(), vec![1; 3_932_161], None).is_err());
    }

    #[cfg(claudette_image_bridge)]
    #[test]
    fn oversize_composer_images_are_fitted_but_ipc_data_is_not_transcoded() {
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, 2304, 648);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::NoCompression);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&vec![42; 2304 * 648 * 3])
            .unwrap();
        assert!(png.len() > max_bytes("image/png"));
        assert!(checked("wide.png".into(), "image/png".into(), png.clone(), None).is_err());
        let fitted = from_file("wide.png".into(), "image/png", png).unwrap();
        assert_eq!(fitted.filename, "wide.jpg");
        assert_eq!(fitted.media_type, "image/jpeg");
        assert!(fitted.data.len() < max_bytes("image/jpeg"));
        assert!(fitted.data.starts_with(&[0xff, 0xd8]));
        let pic = crate::ui::pictures::upload(
            &egui::Context::default(),
            "test".into(),
            "wide.jpg",
            &fitted.data,
        )
        .unwrap();
        assert_eq!(pic.size[0], 2000);
    }
}
