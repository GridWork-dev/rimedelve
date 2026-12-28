//! Safe file writes: whole or not at all, and never through a link.
//!
//! Replays, traces and the ids file of a ruin are written with [`write_file`]: the bytes go to a
//! temporary file in the same directory, opened with `create_new` (so a planted link cannot be
//! followed), and are then moved into place. [`Mode::CreateNew`] moves with a hard link, which
//! fails if anything exists at the destination, so a file that appeared in the meantime is never
//! replaced. [`Mode::Replace`] renames over a regular file. A destination that is a link, a
//! directory or anything but a regular file is refused in both modes.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// What to do when the destination already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Refuse: the file is only ever created.
    CreateNew,
    /// Replace a regular file atomically.
    Replace,
}

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn parent_of(path: &Path) -> PathBuf {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Whether [`write_file`] would accept `path` now: it is absent, or a regular
/// file that `mode` may replace. A caller that writes several files checks them
/// all first, so a refusal on the second does not follow a write of the first.
pub fn check_target(path: &Path, mode: Mode) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(format!("{} is a link; not following it", path.display()))
        }
        Ok(meta) if !meta.is_file() => Err(format!("{} is not a regular file", path.display())),
        Ok(_) if mode == Mode::CreateNew => Err(format!("{} exists", path.display())),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot look at {}: {e}", path.display())),
    }
}

/// Writes `contents` to `path` as described in the module comment.
pub fn write_file(path: &Path, contents: &str, mode: Mode) -> Result<(), String> {
    write_file_bytes(path, contents.as_bytes(), mode)
}

/// As [`write_file`], for bytes that need not be text.
pub fn write_file_bytes(path: &Path, contents: &[u8], mode: Mode) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no file name", path.display()))?;
    check_target(path, mode)?;
    let tmp = parent_of(path).join(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(contents)?;
        file.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {e}", tmp.display()));
    }
    let moved = match mode {
        Mode::CreateNew => std::fs::hard_link(&tmp, path),
        Mode::Replace => std::fs::rename(&tmp, path),
    };
    // After a rename the temporary name is gone; after a link it still stands.
    let _ = std::fs::remove_file(&tmp);
    moved.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            format!("{} exists", path.display())
        } else {
            format!("cannot write {}: {e}", path.display())
        }
    })
}

/// Creates `dir` and its parents, but refuses a final component that is a
/// link or not a directory.
pub fn create_dir(dir: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(format!("{} is a link; not following it", dir.display()));
        }
        Ok(meta) if !meta.is_dir() => {
            return Err(format!("{} is not a directory", dir.display()));
        }
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("cannot look at {}: {e}", dir.display())),
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))
}

/// Whether `a` and `b` are the same file: the same device and inode when both
/// exist (a hard link or a link in the path included), otherwise the same
/// canonical directory and name.
pub fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(x), Ok(y)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            return x.dev() == y.dev() && x.ino() == y.ino();
        }
    }
    let canonical = |p: &Path| {
        std::fs::canonicalize(parent_of(p))
            .ok()
            .zip(p.file_name().map(std::ffi::OsStr::to_os_string))
            .map(|(dir, name)| dir.join(name))
    };
    matches!((canonical(a), canonical(b)), (Some(x), Some(y)) if x == y)
}

/// An error when the two paths are the same file: a replay and its trace must
/// never overwrite each other.
pub fn ensure_distinct(replay: &Path, trace: &Path) -> Result<(), String> {
    if same_file(replay, trace) {
        return Err(format!(
            "{} and {} are the same file",
            replay.display(),
            trace.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rimedelve_tools_fsutil_{}_{test}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("read dir")
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp-"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn create_new_writes_once_and_never_replaces() {
        let dir = scratch("create_new");
        let file = dir.join("a.txt");
        write_file(&file, "one", Mode::CreateNew).expect("first write");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), "one");
        let err = write_file(&file, "two", Mode::CreateNew).expect_err("second write");
        assert!(err.contains("exists"), "{err}");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), "one");
        assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
    }

    #[test]
    fn replace_swaps_a_regular_file_whole() {
        let dir = scratch("replace");
        let file = dir.join("a.txt");
        write_file(&file, "one", Mode::Replace).expect("creates when absent");
        write_file(&file, "two", Mode::Replace).expect("replaces");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), "two");
        assert!(leftovers(&dir).is_empty());
    }

    #[test]
    fn a_directory_or_a_missing_parent_is_refused() {
        let dir = scratch("odd");
        assert!(write_file(&dir, "x", Mode::Replace).is_err(), "a directory");
        let err =
            write_file(&dir.join("no/such/a.txt"), "x", Mode::Replace).expect_err("no parent");
        assert!(err.contains("cannot write"), "{err}");
        assert!(leftovers(&dir).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_never_followed_in_either_mode() {
        let dir = scratch("links");
        let target = dir.join("target.txt");
        std::fs::write(&target, "keep").expect("target");
        let link = dir.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        for mode in [Mode::CreateNew, Mode::Replace] {
            let err = write_file(&link, "overwritten", mode).expect_err("through a link");
            assert!(err.contains("is a link"), "{err}");
        }
        assert_eq!(std::fs::read_to_string(&target).expect("read"), "keep");
        // A dangling link counts too.
        let dangling = dir.join("dangling.txt");
        std::os::unix::fs::symlink(dir.join("nowhere"), &dangling).expect("symlink");
        assert!(write_file(&dangling, "x", Mode::CreateNew).is_err());
        assert!(!dir.join("nowhere").exists());
        assert!(leftovers(&dir).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn create_dir_refuses_a_linked_directory() {
        let dir = scratch("dirlink");
        let real = dir.join("real");
        std::fs::create_dir(&real).expect("real dir");
        let link = dir.join("link");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        assert!(
            create_dir(&link)
                .expect_err("linked dir")
                .contains("is a link")
        );
        create_dir(&dir.join("a/b")).expect("new nested dir");
        create_dir(&real).expect("an existing real dir is fine");
    }

    #[cfg(unix)]
    #[test]
    fn the_same_file_is_found_through_links_and_hard_links() {
        let dir = scratch("same");
        let a = dir.join("a.replay");
        std::fs::write(&a, "x").expect("a");
        let hard = dir.join("a.trace");
        std::fs::hard_link(&a, &hard).expect("hard link");
        assert!(same_file(&a, &hard));
        assert!(ensure_distinct(&a, &hard).is_err());
        let soft = dir.join("soft.trace");
        std::os::unix::fs::symlink(&a, &soft).expect("symlink");
        assert!(same_file(&a, &soft));
        let other = dir.join("other.trace");
        std::fs::write(&other, "y").expect("other");
        assert!(!same_file(&a, &other));
        assert!(ensure_distinct(&a, &other).is_ok());
    }

    #[test]
    fn two_paths_that_do_not_exist_yet_compare_by_name() {
        let dir = scratch("names");
        assert!(same_file(&dir.join("x"), &dir.join("./x")));
        assert!(!same_file(&dir.join("x"), &dir.join("y")));
    }
}
