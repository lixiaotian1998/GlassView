use std::cmp::Ordering;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::UI::Shell::StrCmpLogicalW;

const SUPPORTED_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "jfif", "webp", "bmp", "gif", "tif", "tiff", "ico", "heic", "heif",
    "avif", "wdp", "jxr", "dng", "cr2", "cr3", "nef", "arw", "rw2", "svg", "svgz", "psd", "tga",
    "qoi", "ppm", "pgm",
];

pub struct FolderNav {
    pub files: Vec<PathBuf>,
    pub index: usize,
}

impl FolderNav {
    pub fn empty() -> Self {
        Self {
            files: Vec::new(),
            index: 0,
        }
    }

    pub fn scan_for(current: &Path) -> Self {
        let Some(parent) = current.parent() else {
            return Self {
                files: vec![current.to_path_buf()],
                index: 0,
            };
        };

        let mut files: Vec<PathBuf> = match std::fs::read_dir(parent) {
            Ok(entries) => entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_file() && is_supported_image(p))
                .collect(),
            Err(_) => vec![current.to_path_buf()],
        };

        // Windows Explorer natural sorting (e.g., img2.png before img10.png)
        files.sort_by(|a, b| compare_logical(a, b));

        let canon_cur = current.file_name().map(|n| n.to_ascii_lowercase());
        let index = files
            .iter()
            .position(|p| p.file_name().map(|n| n.to_ascii_lowercase()) == canon_cur)
            .unwrap_or(0);

        Self { files, index }
    }

    pub fn step(&mut self, delta: isize) -> Option<PathBuf> {
        if self.files.len() <= 1 {
            return None;
        }
        let len = self.files.len() as isize;
        self.index = (self.index as isize + delta).rem_euclid(len) as usize;
        self.files.get(self.index).cloned()
    }

    /// Returns up to 2 adjacent file paths (next, prev) for silent background preloading.
    pub fn adjacent_paths(&self) -> Vec<PathBuf> {
        if self.files.len() <= 1 {
            return Vec::new();
        }
        let len = self.files.len() as isize;
        let next_idx = (self.index as isize + 1).rem_euclid(len) as usize;
        let prev_idx = (self.index as isize - 1).rem_euclid(len) as usize;
        let mut out = vec![self.files[next_idx].clone()];
        if prev_idx != next_idx {
            out.push(self.files[prev_idx].clone());
        }
        out
    }
}

/// P2-1: removes `deleted` from the folder list (case-insensitive file-name match, like
/// `one_based_index`) and returns the index of the image that should be shown next: the
/// neighbour that slid into the deleted slot, or the new last item when the deleted one was
/// last. Returns `None` when the folder ran empty (caller returns to the welcome screen).
/// When `deleted` is not in the list, the list is left untouched and `None` is returned.
pub fn next_after_delete(files: &mut Vec<PathBuf>, deleted: &Path) -> Option<usize> {
    let Some(cur) = deleted.file_name().map(|n| n.to_ascii_lowercase()) else {
        return None;
    };
    let Some(pos) = files.iter().position(|p| {
        p.file_name()
            .map(|n| n.to_ascii_lowercase() == cur)
            .unwrap_or(false)
    }) else {
        return None;
    };
    files.remove(pos);
    if files.is_empty() {
        None
    } else {
        Some(pos.min(files.len() - 1))
    }
}

/// 0-based position of `current`'s file name inside `files` (case-insensitive), if present.
pub fn index_of(files: &[PathBuf], current: &Path) -> Option<usize> {
    one_based_index(files, current).checked_sub(1)
}

/// 1-based position of `current`'s file name inside `files` (Windows-style case-insensitive
/// match), or 0 when `files` is empty or does not contain the current file.
pub fn one_based_index(files: &[PathBuf], current: &Path) -> usize {
    if files.is_empty() {
        return 0;
    }
    let Some(cur) = current.file_name().map(|n| n.to_ascii_lowercase()) else {
        return 0;
    };
    files
        .iter()
        .position(|p| {
            p.file_name()
                .map(|n| n.to_ascii_lowercase() == cur)
                .unwrap_or(false)
        })
        .map(|i| i + 1)
        .unwrap_or(0)
}

pub fn is_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            let lower = ext.to_ascii_lowercase();
            SUPPORTED_EXTS.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

fn compare_logical(a: &Path, b: &Path) -> Ordering {
    let aw: Vec<u16> = a
        .file_name()
        .unwrap_or_default()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let bw: Vec<u16> = b
        .file_name()
        .unwrap_or_default()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let cmp = unsafe { StrCmpLogicalW(PCWSTR(aw.as_ptr()), PCWSTR(bw.as_ptr())) };
    cmp.cmp(&0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_based_index_is_1_based_case_insensitive_and_zero_when_absent() {
        let files: Vec<PathBuf> = ["C:\\pics\\a.png", "C:\\pics\\B.PNG", "C:\\pics\\c.jpg"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(one_based_index(&files, Path::new("C:\\pics\\a.png")), 1);
        assert_eq!(one_based_index(&files, Path::new("C:\\pics\\b.png")), 2);
        assert_eq!(one_based_index(&files, Path::new("C:\\pics\\c.jpg")), 3);
        assert_eq!(one_based_index(&files, Path::new("C:\\pics\\missing.png")), 0);
        assert_eq!(one_based_index(&[], Path::new("C:\\pics\\a.png")), 0);
        assert_eq!(
            index_of(&files, Path::new("C:\\pics\\c.jpg")),
            Some(2)
        );
        assert_eq!(index_of(&files, Path::new("C:\\pics\\missing.png")), None);
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn next_after_delete_picks_the_neighbour_that_slid_into_the_slot() {
        // Middle item deleted → the next image takes its index.
        let mut files = paths(&["C:\\p\\a.png", "C:\\p\\b.png", "C:\\p\\c.png"]);
        assert_eq!(next_after_delete(&mut files, Path::new("C:\\p\\b.png")), Some(1));
        assert_eq!(files, paths(&["C:\\p\\a.png", "C:\\p\\c.png"]));
        // Last item deleted → fall back to the new last (previous) image.
        let mut files = paths(&["C:\\p\\a.png", "C:\\p\\c.png"]);
        assert_eq!(next_after_delete(&mut files, Path::new("C:\\p\\c.png")), Some(0));
        assert_eq!(files, paths(&["C:\\p\\a.png"]));
        // Only item deleted → folder is empty, caller shows the welcome screen.
        let mut files = paths(&["C:\\p\\a.png"]);
        assert_eq!(next_after_delete(&mut files, Path::new("C:\\P\\A.PNG")), None);
        assert!(files.is_empty());
        // Unknown path → list untouched.
        let mut files = paths(&["C:\\p\\a.png"]);
        assert_eq!(next_after_delete(&mut files, Path::new("C:\\p\\zzz.png")), None);
        assert_eq!(files.len(), 1);
    }
}
