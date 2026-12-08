//! Version HTML on disk (D15): `<root>/<document-id>/<number>.html`.
//!
//! A version is readable only through its row, and the row is inserted in
//! the same transaction that renames the file into place, under the
//! database write lock. So a file without a row (a crash between rename and
//! commit) is never served. It is overwritten by the next write of that
//! number, which reuses the number because the row never committed, or
//! removed by [`super::store::DocumentStore::sweep_orphans`].

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::error::DocumentError;

#[derive(Debug, Clone)]
pub(crate) struct BlobDir {
    root: PathBuf,
}

/// A file written beside its final name, not yet in place. Dropping it
/// removes the temp file.
pub(crate) struct StagedBlob {
    temp: tempfile::NamedTempFile,
    pub sha256: String,
}

impl BlobDir {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The document's folder. Ids are UUIDs the store generated; anything
    /// else (a path separator, `..`) is refused before it reaches the disk.
    pub fn document_dir(&self, document_id: &str) -> Result<PathBuf, DocumentError> {
        if document_id.is_empty()
            || !document_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(DocumentError::Corrupt(format!(
                "invalid document id {document_id:?}"
            )));
        }
        Ok(self.root.join(document_id))
    }

    pub fn path(&self, document_id: &str, number: u32) -> Result<PathBuf, DocumentError> {
        Ok(self
            .document_dir(document_id)?
            .join(format!("{number}.html")))
    }

    /// Write `html` to a uniquely named temp file in the document's folder
    /// and flush it to disk.
    pub fn stage(&self, document_id: &str, html: &str) -> Result<StagedBlob, DocumentError> {
        let dir = self.document_dir(document_id)?;
        fs::create_dir_all(&dir)?;
        let mut temp = tempfile::Builder::new()
            .prefix(".staging-")
            .suffix(".tmp")
            .tempfile_in(&dir)?;
        temp.write_all(html.as_bytes())?;
        temp.as_file().sync_all()?;
        Ok(StagedBlob {
            temp,
            sha256: sha256_hex(html.as_bytes()),
        })
    }

    /// Move a staged file to its final name, replacing any orphan there.
    /// Call only while holding the database write lock for this document.
    pub fn commit(
        &self,
        staged: StagedBlob,
        document_id: &str,
        number: u32,
    ) -> Result<PathBuf, DocumentError> {
        let path = self.path(document_id, number)?;
        staged
            .temp
            .persist(&path)
            .map_err(|e| DocumentError::Io(e.error))?;
        Ok(path)
    }

    /// Read a version's HTML and check it against its row.
    pub fn read(
        &self,
        document_id: &str,
        number: u32,
        byte_size: u64,
        sha256: &str,
    ) -> Result<String, DocumentError> {
        let path = self.path(document_id, number)?;
        let bytes = fs::read(&path).map_err(|e| {
            DocumentError::Corrupt(format!("version {number} file {}: {e}", path.display()))
        })?;
        if bytes.len() as u64 != byte_size || sha256_hex(&bytes) != sha256 {
            return Err(DocumentError::Corrupt(format!(
                "version {number} file {} does not match its record",
                path.display()
            )));
        }
        String::from_utf8(bytes)
            .map_err(|_| DocumentError::Corrupt(format!("version {number} is not UTF-8")))
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_that_could_leave_the_root_are_refused() {
        let blobs = BlobDir::new(PathBuf::from("/docs"));
        for bad in ["", "..", "../x", "a/b", "a\\b", "x.html"] {
            assert!(blobs.document_dir(bad).is_err(), "{bad:?}");
        }
        let id = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            blobs.path(&id, 3).unwrap(),
            PathBuf::from("/docs").join(&id).join("3.html")
        );
    }
}
