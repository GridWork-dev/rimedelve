//! Bounded file reads.
//!
//! A tool that reads a file named by an argument or by another file can do it through here. A
//! huge or endless file (a device, a file that keeps growing, a wrong path) is then an error and
//! never an unbounded allocation.

use std::io::Read;
use std::path::Path;

/// The most one text file may hold.
pub const MAX_TEXT_BYTES: u64 = 1024 * 1024;

/// Reads `path` whole, or fails when it holds more than `limit` bytes. The size is checked
/// from the file's metadata first, and the read itself stops one byte past the limit, so a
/// file that lies about its size (or never ends) cannot get past either.
pub fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let shown = path.display();
    let file = std::fs::File::open(path).map_err(|e| format!("cannot read {shown}: {e}"))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot look at {shown}: {e}"))?;
    if meta.len() > limit {
        return Err(format!(
            "{shown} is {} bytes, over the {limit} byte limit",
            meta.len()
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {shown}: {e}"))?;
    if u64::try_from(bytes.len()).is_ok_and(|n| n > limit) {
        return Err(format!("{shown} is over the {limit} byte limit"));
    }
    Ok(bytes)
}

/// [`read_bounded`] as UTF-8 text.
pub fn read_text_bounded(path: &Path, limit: u64) -> Result<String, String> {
    let bytes = read_bounded(path, limit)?;
    String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8 text", path.display()))
}

/// Reads an explicit path, which may be a link to a regular file. A missing file returns `None`.
pub(crate) fn read_optional_text(path: &Path, limit: u64) -> Result<Option<String>, String> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => read_text_bounded(path, limit).map(Some),
        Ok(_) => Err(format!("{} is not a regular file", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

pub(crate) fn read_explicit_text(path: &Path, limit: u64) -> Result<String, String> {
    read_optional_text(path, limit)?
        .ok_or_else(|| format!("cannot read {}: file not found", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rimedelve_bounded_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn a_file_at_the_limit_reads_and_one_byte_over_is_an_error() {
        let dir = scratch("limit");
        let at = dir.join("at.bin");
        let over = dir.join("over.bin");
        std::fs::write(&at, vec![7u8; 100]).expect("write");
        std::fs::write(&over, vec![7u8; 101]).expect("write");
        assert_eq!(read_bounded(&at, 100).expect("at the limit").len(), 100);
        let err = read_bounded(&over, 100).expect_err("over the limit");
        assert!(err.contains("over the 100 byte limit"), "{err}");
        assert!(read_bounded(&dir.join("missing"), 100).is_err());
        assert!(read_text_bounded(&over, 100).is_err());
        std::fs::write(&at, [0xff, 0xfe]).expect("write");
        assert!(
            read_text_bounded(&at, 100)
                .expect_err("not text")
                .contains("UTF-8")
        );
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[cfg(unix)]
    #[test]
    fn a_device_that_never_ends_is_stopped_at_the_limit() {
        // /dev/zero reports size 0 and never ends: only the bounded read stops it.
        let err = read_bounded(Path::new("/dev/zero"), 4096).expect_err("endless");
        assert!(err.contains("limit"), "{err}");
    }
}
