//! WKDownload requires a destination that doesn't exist yet. Reserve names
//! until each individual transfer ends, including before the first disk write.

use std::{collections::{HashMap, HashSet}, io, path::{Path, PathBuf}};

#[derive(Default)]
pub(super) struct Destinations {
    paths: HashMap<u64, PathBuf>,
    reserved: HashSet<String>,
}

impl Destinations {
    pub fn reserve(&mut self, id: u64, dir: &Path, suggested: &str) -> io::Result<PathBuf> {
        if !dir.is_absolute() || self.paths.contains_key(&id) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Treat the suggestion only as a file name. Keep the final extension
        // when shortening long UTF-8 names and adding the collision suffix.
        let name = suggested.rsplit(['/', '\\', ':']).next().unwrap_or_default().trim().trim_start_matches('.');
        let name = if name.is_empty() || name.chars().any(char::is_control) { "download" } else { name };
        let (base, ext) = name.rfind('.').filter(|i| name.len() - i <= 64)
            .map_or((name, ""), |i| name.split_at(i));
        // Cap synchronous probes on a directory full of identical names.
        for n in 0..=100 {
            let suffix = match n {
                0 => String::new(),
                100 => format!(" ({id}-{})", std::process::id()),
                _ => format!(" ({n})"),
            };
            let base = &base[..base.floor_char_boundary(255 - suffix.len() - ext.len())];
            let path = dir.join(format!("{base}{suffix}{ext}"));
            let folded = path.to_string_lossy().to_lowercase();
            if self.reserved.contains(&folded) {
                continue;
            }
            match path.symlink_metadata() {
                Ok(_) => continue, // includes dangling symlinks
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            self.reserved.insert(folded);
            self.paths.insert(id, path.clone());
            return Ok(path);
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    pub fn release(&mut self, id: u64) -> Option<PathBuf> {
        let path = self.paths.remove(&id)?;
        self.reserved.remove(&path.to_string_lossy().to_lowercase());
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_identical_names_complete_independently_in_reverse_order() {
        let dir = std::env::temp_dir().join(format!("mac-download-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let existing = dir.join("photo.jpg");
        std::fs::write(&existing, b"existing").unwrap();
        let mut paths = Destinations::default();
        let first = paths.reserve(1, &dir, "photo.jpg").unwrap();
        let second = paths.reserve(2, &dir, "photo.jpg").unwrap();
        assert_eq!(first, dir.join("photo (1).jpg"));
        assert_eq!(second, dir.join("photo (2).jpg"));
        assert_eq!(paths.release(2), Some(second.clone()));
        assert_eq!(paths.release(2), None);
        assert_eq!(paths.reserve(3, &dir, "photo.jpg").unwrap(), second);
        assert_eq!(paths.release(1), Some(first));
        assert_eq!(paths.release(3), Some(second));
        assert_eq!(std::fs::read(&existing).unwrap(), b"existing");
        std::fs::remove_file(existing).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn suggestions_are_safe_single_components_and_preserve_unicode() {
        let dir = std::env::temp_dir().join(format!("mac-download-names-{}", std::process::id()));
        let mut paths = Destinations::default();
        assert_eq!(paths.reserve(1, &dir, "../../dir/Report.txt").unwrap(), dir.join("Report.txt"));
        assert_eq!(paths.reserve(2, &dir, r"C:\report.txt").unwrap(), dir.join("report (1).txt"));
        assert_eq!(paths.reserve(3, &dir, "..").unwrap(), dir.join("download"));
        assert_eq!(paths.reserve(4, &dir, "\0").unwrap(), dir.join("download (1)"));
        let long = format!("{}.pdf", "猫".repeat(120));
        for id in 5..=6 {
            let path = paths.reserve(id, &dir, &long).unwrap();
            let name = path.file_name().unwrap().to_str().unwrap();
            assert_eq!(path.parent(), Some(dir.as_path()));
            assert!(name.len() <= 255 && name.starts_with('猫') && name.ends_with(".pdf"));
        }
        assert!(paths.reserve(5, &dir, "duplicate").is_err());
        assert!(paths.reserve(7, Path::new(""), "bad").is_err());
    }
}
