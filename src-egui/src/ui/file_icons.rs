//! The glyph for a file name.

pub fn file_icon(name: &str) -> &'static str {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return "file";
    };
    match ext.to_ascii_lowercase().as_str() {
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "rb" | "rs" | "go" | "java" | "kt"
        | "swift" | "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "php" | "sh" | "bash" | "zsh"
        | "fish" | "lua" | "pl" | "scala" | "dart" | "vue" | "svelte" | "css" | "scss" | "sass"
        | "less" | "html" | "htm" | "sql" => "file-code",
        "json" | "jsonc" | "json5" => "file-data",
        "md" | "markdown" | "mdx" | "txt" | "log" | "rst" | "adoc" | "yaml" | "yml" | "toml"
        | "ini" | "env" | "conf" | "cfg" | "pdf" => "file-text",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" => "file-image",
        "zip" | "tar" | "gz" | "bz2" | "7z" | "rar" => "file-archive",
        "csv" | "tsv" | "xlsx" | "xls" => "file-sheet",
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => "file-audio",
        "mp4" | "mov" | "mkv" | "avi" | "webm" => "file-video",
        _ => "file",
    }
}

#[cfg(test)]
mod tests {
    use super::file_icon;

    #[test]
    fn maps_extensions_to_icons() {
        assert_eq!(file_icon("lib.rs"), "file-code");
        assert_eq!(file_icon("README.md"), "file-text");
        assert_eq!(file_icon("Cargo.lock"), "file");
        assert_eq!(file_icon("Makefile"), "file");
        assert_eq!(file_icon("a.JSON"), "file-data");
    }
}
