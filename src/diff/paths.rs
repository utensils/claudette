//! Parse Git's -z streams. Paths are opaque strings, including tabs,
//! repeated spaces and leading or trailing whitespace. Keep them intact
//! from the sidebar through the eventual Git operation.
use super::{DiffFile, FileStatus};
use std::collections::HashMap;

pub(super) fn parse_name_status(output: &str) -> Vec<DiffFile> {
    let mut fields = output.split_terminator('\0');
    let mut files = Vec::new();
    while let (Some(code), Some(first)) = (fields.next(), fields.next()) {
        let (status, path) = match code.as_bytes().first() {
            Some(b'A') => (FileStatus::Added, first),
            Some(b'M') => (FileStatus::Modified, first),
            Some(b'D') => (FileStatus::Deleted, first),
            Some(b'R' | b'C') => {
                let Some(target) = fields.next() else { break };
                if code.starts_with('R') {
                    (FileStatus::Renamed { from: first.into() }, target)
                } else {
                    (FileStatus::Added, target)
                }
            }
            _ => continue,
        };
        files.push(DiffFile {
            path: path.into(),
            status,
            additions: None,
            deletions: None,
        });
    }
    files
}

pub(super) fn parse_untracked(output: &str) -> Vec<DiffFile> {
    output
        .split_terminator('\0')
        .filter(|path| !path.is_empty())
        .map(|path| DiffFile {
            path: path.into(),
            status: FileStatus::Added,
            additions: None,
            deletions: None,
        })
        .collect()
}

pub(super) fn apply_numstat(files: &mut [DiffFile], output: &str) {
    let mut records = output.split_terminator('\0');
    let mut stats = HashMap::new();
    while let Some(record) = records.next() {
        let mut parts = record.splitn(3, '\t');
        let (Some(added), Some(deleted), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        // In a rename/copy record the third field is empty. Both paths
        // follow it, even for binary files with missing line counts.
        let path = if path.is_empty() {
            let (Some(_), Some(target)) = (records.next(), records.next()) else {
                break;
            };
            target
        } else {
            path
        };
        if let (Ok(a), Ok(d)) = (added.parse::<u32>(), deleted.parse::<u32>()) {
            stats.insert(path, (a, d));
        }
    }
    for file in files {
        if let Some(&(added, deleted)) = stats.get(file.path.as_str()) {
            file.additions = Some(added);
            file.deletions = Some(deleted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renames_binary_records_and_newlines_keep_the_next_record_aligned() {
        let mut files =
            parse_name_status("R100\0old\0new  name \0R100\0a\0b\0M\0one\ttwo\nthree\0");
        apply_numstat(
            &mut files,
            "3\t1\t\0old\0new  name \0-\t-\t\0a\0b\x004\t2\tone\ttwo\nthree\0",
        );
        assert_eq!(files[0].path, "new  name ");
        assert_eq!(files[0].additions, Some(3));
        assert_eq!(files[1].additions, None);
        assert_eq!(files[2].path, "one\ttwo\nthree");
        assert_eq!(files[2].deletions, Some(2));
    }
}
