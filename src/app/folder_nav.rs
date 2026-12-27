use std::cmp::Ordering;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use windows::core::PCWSTR;
use windows::Win32::UI::Shell::StrCmpLogicalW;

const SUPPORTED_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "jfif", "webp", "bmp", "gif", "tif", "tiff", "ico", "heic", "heif",
    "avif", "wdp", "jxr", "dng", "cr2", "cr3", "nef", "arw", "rw2", "svg", "svgz", "psd", "tga",
    "qoi", "ppm", "pgm",
];

/// P3-2: folder sort key. `Name` is Windows Explorer's natural order (`StrCmpLogicalW`),
/// so `img2.png` sorts before `img10.png`. `Modified` and `Size` read the file metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortMode {
    Name,
    Modified,
    Size,
}

impl SortMode {
    pub fn as_str(self) -> &'static str {
        match self {
            SortMode::Name => "name",
            SortMode::Modified => "modified",
            SortMode::Size => "size",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "modified" => SortMode::Modified,
            "size" => SortMode::Size,
            _ => SortMode::Name,
        }
    }

    /// Label shown in the UI / toast ("名称自然序" / "修改时间" / "文件大小").
    pub fn label(self) -> &'static str {
        match self {
            SortMode::Name => "名称自然序",
            SortMode::Modified => "修改时间",
            SortMode::Size => "文件大小",
        }
    }
}

/// P3-2: a complete folder order — sort key plus direction. `Default` is the historic
/// behaviour: natural name order, ascending.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortSpec {
    pub mode: SortMode,
    pub ascending: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self {
            mode: SortMode::Name,
            ascending: true,
        }
    }
}

/// One directory entry with the metadata the non-name sort keys need. Kept separate from
/// the path so the comparator can be unit tested without touching the disk.
#[derive(Clone, Debug)]
pub struct FileEntry {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
    pub size: u64,
}

/// Reads the metadata a sort key needs for one file (missing metadata → `None` / 0, so a
/// file that vanished mid-scan never panics and simply sorts first among its peers).
pub fn read_entry(path: PathBuf) -> FileEntry {
    let meta = std::fs::metadata(&path).ok();
    FileEntry {
        modified: meta.as_ref().and_then(|m| m.modified().ok()),
        size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
        path,
    }
}

/// Orders two entries under `spec`. The primary key follows the direction; ties (the same
/// modification time or the same byte size) always fall back to the natural name order,
/// ascending, so the list is deterministic and matches Explorer's tie-break.
pub fn compare_entries(a: &FileEntry, b: &FileEntry, spec: SortSpec) -> Ordering {
    let dir = |o: Ordering| if spec.ascending { o } else { o.reverse() };
    match spec.mode {
        SortMode::Name => dir(compare_logical(&a.path, &b.path)),
        SortMode::Modified => {
            dir(a.modified.cmp(&b.modified)).then_with(|| compare_logical(&a.path, &b.path))
        }
        SortMode::Size => dir(a.size.cmp(&b.size)).then_with(|| compare_logical(&a.path, &b.path)),
    }
}

pub fn sort_entries(entries: &mut [FileEntry], spec: SortSpec) {
    entries.sort_by(|a, b| compare_entries(a, b, spec));
}

/// Sorts `files` in place under `spec` (metadata is read fresh for every file, so size /
/// modification time changes since the last scan are picked up).
pub fn sort_files(files: &mut Vec<PathBuf>, spec: SortSpec) {
    let mut entries: Vec<FileEntry> = files.drain(..).map(read_entry).collect();
    sort_entries(&mut entries, spec);
    *files = entries.into_iter().map(|e| e.path).collect();
}

/// Re-sorts an existing folder list (sort key changed) and returns the new index of
/// `current` (case-insensitive file-name match), so the open picture stays selected.
pub fn resort_files(
    files: &mut Vec<PathBuf>,
    current: Option<&Path>,
    spec: SortSpec,
) -> Option<usize> {
    sort_files(files, spec);
    current.and_then(|c| index_of(files, c))
}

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

    /// P3-2: scans `current`'s folder and sorts it under `sort` (the historic natural
    /// name order is `SortSpec::default()`).
    pub fn scan_for_with(current: &Path, sort: SortSpec) -> Self {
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

        // Windows Explorer natural sorting (e.g., img2.png before img10.png) is the default
        // key; time / size re-use the same comparator with a natural-name tie-break.
        sort_files(&mut files, sort);

        let canon_cur = current.file_name().map(|n| n.to_ascii_lowercase());
        let index = files
            .iter()
            .position(|p| p.file_name().map(|n| n.to_ascii_lowercase()) == canon_cur)
            .unwrap_or(0);

        Self { files, index }
    }

    /// P3-2: re-sorts the already-scanned list in place (sort key changed) and moves
    /// `index` onto `current` so the open picture stays selected. Returns its new index.
    pub fn resort(&mut self, current: Option<&Path>, sort: SortSpec) -> Option<usize> {
        let idx = resort_files(&mut self.files, current, sort);
        if let Some(i) = idx {
            self.index = i;
        }
        idx
    }

    pub fn step(&mut self, delta: isize) -> Option<PathBuf> {
        if self.files.len() <= 1 {
            return None;
        }
        let len = self.files.len() as isize;
        self.index = (self.index as isize + delta).rem_euclid(len) as usize;
        self.files.get(self.index).cloned()
    }

    /// P3-2: adjacent files (±1, wrapping) ordered direction-first: stepping forward (→,
    /// slideshow) puts next first, stepping back (←) puts prev first, so the neighbour the
    /// user is heading toward is decoded first.
    pub fn adjacent_paths_dir(&self, direction: isize) -> Vec<PathBuf> {
        if self.files.len() <= 1 {
            return Vec::new();
        }
        let len = self.files.len() as isize;
        let next_idx = (self.index as isize + 1).rem_euclid(len) as usize;
        let prev_idx = (self.index as isize - 1).rem_euclid(len) as usize;
        if prev_idx == next_idx {
            return vec![self.files[next_idx].clone()];
        }
        if direction < 0 {
            vec![self.files[prev_idx].clone(), self.files[next_idx].clone()]
        } else {
            vec![self.files[next_idx].clone(), self.files[prev_idx].clone()]
        }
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
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn one_based_index_is_1_based_case_insensitive_and_zero_when_absent() {
        let files: Vec<PathBuf> = ["C:\\pics\\a.png", "C:\\pics\\B.PNG", "C:\\pics\\c.jpg"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(one_based_index(&files, Path::new("C:\\pics\\a.png")), 1);
        assert_eq!(one_based_index(&files, Path::new("C:\\pics\\b.png")), 2);
        assert_eq!(one_based_index(&files, Path::new("C:\\pics\\c.jpg")), 3);
        assert_eq!(
            one_based_index(&files, Path::new("C:\\pics\\missing.png")),
            0
        );
        assert_eq!(one_based_index(&[], Path::new("C:\\pics\\a.png")), 0);
        assert_eq!(index_of(&files, Path::new("C:\\pics\\c.jpg")), Some(2));
        assert_eq!(index_of(&files, Path::new("C:\\pics\\missing.png")), None);
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn next_after_delete_picks_the_neighbour_that_slid_into_the_slot() {
        // Middle item deleted → the next image takes its index.
        let mut files = paths(&["C:\\p\\a.png", "C:\\p\\b.png", "C:\\p\\c.png"]);
        assert_eq!(
            next_after_delete(&mut files, Path::new("C:\\p\\b.png")),
            Some(1)
        );
        assert_eq!(files, paths(&["C:\\p\\a.png", "C:\\p\\c.png"]));
        // Last item deleted → fall back to the new last (previous) image.
        let mut files = paths(&["C:\\p\\a.png", "C:\\p\\c.png"]);
        assert_eq!(
            next_after_delete(&mut files, Path::new("C:\\p\\c.png")),
            Some(0)
        );
        assert_eq!(files, paths(&["C:\\p\\a.png"]));
        // Only item deleted → folder is empty, caller shows the welcome screen.
        let mut files = paths(&["C:\\p\\a.png"]);
        assert_eq!(
            next_after_delete(&mut files, Path::new("C:\\P\\A.PNG")),
            None
        );
        assert!(files.is_empty());
        // Unknown path → list untouched.
        let mut files = paths(&["C:\\p\\a.png"]);
        assert_eq!(
            next_after_delete(&mut files, Path::new("C:\\p\\zzz.png")),
            None
        );
        assert_eq!(files.len(), 1);
    }

    // ---------------------------------------------------------------------------------
    // P3-2: natural name order, modification-time / size sorting, resort keeping the
    // open picture selected, and direction-first neighbour order.
    // ---------------------------------------------------------------------------------

    fn names(files: &[PathBuf]) -> Vec<String> {
        files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect()
    }

    #[test]
    fn natural_name_sort_orders_img2_before_img10_in_both_directions() {
        // The classic Explorer case: img2 < img10 (lexicographic would say img10 < img2).
        let mut files = paths(&["img10.png", "img2.png", "IMG1.png", "img02.png"]);
        sort_files(
            &mut files,
            SortSpec {
                mode: SortMode::Name,
                ascending: true,
            },
        );
        assert_eq!(
            names(&files),
            vec!["IMG1.png", "img02.png", "img2.png", "img10.png"]
        );
        // Descending is the exact reverse of ascending.
        let mut files = paths(&["img10.png", "img2.png", "IMG1.png", "img02.png"]);
        sort_files(
            &mut files,
            SortSpec {
                mode: SortMode::Name,
                ascending: false,
            },
        );
        assert_eq!(
            names(&files),
            vec!["img10.png", "img2.png", "img02.png", "IMG1.png"]
        );
        // Default spec is natural name ascending.
        assert_eq!(
            SortSpec::default(),
            SortSpec {
                mode: SortMode::Name,
                ascending: true
            }
        );
    }

    fn entry(name: &str, mtime_secs: u64, size: u64) -> FileEntry {
        FileEntry {
            path: PathBuf::from("C:\\pics").join(name),
            modified: Some(UNIX_EPOCH + Duration::from_secs(mtime_secs)),
            size,
        }
    }

    #[test]
    fn size_sort_follows_direction_with_natural_name_tiebreak() {
        let mut entries = vec![
            entry("b10.png", 1, 500),
            entry("b2.png", 1, 500),
            entry("big.png", 1, 9000),
            entry("small.png", 1, 100),
        ];
        sort_entries(
            &mut entries,
            SortSpec {
                mode: SortMode::Size,
                ascending: true,
            },
        );
        let asc: Vec<String> = entries
            .iter()
            .map(|e| e.path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(asc, vec!["small.png", "b2.png", "b10.png", "big.png"]);
        // Descending: biggest first, but equal sizes still tie-break on natural name ASC.
        sort_entries(
            &mut entries,
            SortSpec {
                mode: SortMode::Size,
                ascending: false,
            },
        );
        let desc: Vec<String> = entries
            .iter()
            .map(|e| e.path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(desc, vec!["big.png", "b2.png", "b10.png", "small.png"]);
    }

    #[test]
    fn modified_sort_follows_direction_with_missing_time_first_ascending() {
        let mut entries = vec![
            entry("new.png", 300, 1),
            entry("old.png", 100, 1),
            entry("mid10.png", 200, 1),
            entry("mid2.png", 200, 1),
            FileEntry {
                path: PathBuf::from("C:\\pics\\unknown.png"),
                modified: None,
                size: 1,
            },
        ];
        sort_entries(
            &mut entries,
            SortSpec {
                mode: SortMode::Modified,
                ascending: true,
            },
        );
        let asc: Vec<String> = entries
            .iter()
            .map(|e| e.path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        // Unknown mtime (None) sorts before every real timestamp; equal times by natural name.
        assert_eq!(
            asc,
            vec!["unknown.png", "old.png", "mid2.png", "mid10.png", "new.png"]
        );
        sort_entries(
            &mut entries,
            SortSpec {
                mode: SortMode::Modified,
                ascending: false,
            },
        );
        let desc: Vec<String> = entries
            .iter()
            .map(|e| e.path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        // Newest first; the tie still breaks on natural name ascending (mid2 before mid10).
        assert_eq!(
            desc,
            vec!["new.png", "mid2.png", "mid10.png", "old.png", "unknown.png"]
        );
    }

    #[test]
    fn resort_keeps_the_current_picture_selected() {
        let mut nav = FolderNav {
            files: paths(&[
                "C:\\pics\\img2.png",
                "C:\\pics\\img10.png",
                "C:\\pics\\img1.png",
            ]),
            index: 0, // img2.png is open
        };
        // Name descending: img2 moves from index 0 to index 1 — the index follows it.
        let idx = nav.resort(
            Some(Path::new("C:\\pics\\img2.png")),
            SortSpec {
                mode: SortMode::Name,
                ascending: false,
            },
        );
        assert_eq!(idx, Some(1));
        assert_eq!(nav.index, 1);
        assert_eq!(names(&nav.files), vec!["img10.png", "img2.png", "img1.png"]);
        assert_eq!(nav.files[nav.index], PathBuf::from("C:\\pics\\img2.png"));
        // Case-insensitive match, like every other folder lookup.
        let idx = nav.resort(
            Some(Path::new("C:\\PICS\\IMG10.PNG")),
            SortSpec {
                mode: SortMode::Name,
                ascending: true,
            },
        );
        assert_eq!(idx, Some(2));
        assert_eq!(nav.index, 2);
        // A current path that is not in the list leaves the index untouched.
        let before = nav.index;
        assert_eq!(
            nav.resort(Some(Path::new("C:\\pics\\nope.png")), SortSpec::default()),
            None
        );
        assert_eq!(nav.index, before);
        assert_eq!(
            resort_files(&mut nav.files, None, SortSpec::default()),
            None
        );
    }

    #[test]
    fn adjacent_paths_put_the_step_direction_first() {
        let nav = FolderNav {
            files: paths(&["C:\\p\\a.png", "C:\\p\\b.png", "C:\\p\\c.png"]),
            index: 1, // b.png is open
        };
        // Forward: next (c) first, then prev (a).
        assert_eq!(
            nav.adjacent_paths_dir(1),
            paths(&["C:\\p\\c.png", "C:\\p\\a.png"])
        );
        // Backward: prev (a) first, then next (c).
        assert_eq!(
            nav.adjacent_paths_dir(-1),
            paths(&["C:\\p\\a.png", "C:\\p\\c.png"])
        );
        // A zero direction (no step recorded yet) uses the forward order.
        assert_eq!(
            nav.adjacent_paths_dir(0),
            paths(&["C:\\p\\c.png", "C:\\p\\a.png"])
        );
        // Two-image folder: next and prev are the same file — listed once.
        let two = FolderNav {
            files: paths(&["C:\\p\\a.png", "C:\\p\\b.png"]),
            index: 0,
        };
        assert_eq!(two.adjacent_paths_dir(1), paths(&["C:\\p\\b.png"]));
        assert_eq!(two.adjacent_paths_dir(-1), paths(&["C:\\p\\b.png"]));
        // Single image: nothing to preload.
        let one = FolderNav {
            files: paths(&["C:\\p\\a.png"]),
            index: 0,
        };
        assert!(one.adjacent_paths_dir(1).is_empty());
        // Wrapping at both ends.
        let first = FolderNav {
            files: paths(&["C:\\p\\a.png", "C:\\p\\b.png", "C:\\p\\c.png"]),
            index: 0,
        };
        assert_eq!(
            first.adjacent_paths_dir(1),
            paths(&["C:\\p\\b.png", "C:\\p\\c.png"])
        );
        let last = FolderNav {
            files: paths(&["C:\\p\\a.png", "C:\\p\\b.png", "C:\\p\\c.png"]),
            index: 2,
        };
        assert_eq!(
            last.adjacent_paths_dir(-1),
            paths(&["C:\\p\\b.png", "C:\\p\\a.png"])
        );
    }

    #[test]
    fn scan_for_with_sorts_real_files_by_size_time_and_name() {
        let dir = std::env::temp_dir().join(format!(
            "glassview-folder-nav-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // img2 (10 B), img10 (30 B), img1 (20 B); a non-image file must be ignored.
        std::fs::write(dir.join("img2.png"), vec![0u8; 10]).unwrap();
        std::fs::write(dir.join("img10.png"), vec![0u8; 30]).unwrap();
        std::fs::write(dir.join("img1.png"), vec![0u8; 20]).unwrap();
        std::fs::write(dir.join("notes.txt"), b"not an image").unwrap();
        let current = dir.join("img2.png");

        let name_asc = FolderNav::scan_for_with(&current, SortSpec::default());
        assert_eq!(
            names(&name_asc.files),
            vec!["img1.png", "img2.png", "img10.png"]
        );
        assert_eq!(
            name_asc.index, 1,
            "img2.png stays selected under name order"
        );

        let size_asc = FolderNav::scan_for_with(
            &current,
            SortSpec {
                mode: SortMode::Size,
                ascending: true,
            },
        );
        assert_eq!(
            names(&size_asc.files),
            vec!["img2.png", "img1.png", "img10.png"]
        );
        assert_eq!(size_asc.index, 0);

        let size_desc = FolderNav::scan_for_with(
            &current,
            SortSpec {
                mode: SortMode::Size,
                ascending: false,
            },
        );
        assert_eq!(
            names(&size_desc.files),
            vec!["img10.png", "img1.png", "img2.png"]
        );
        assert_eq!(
            size_desc.index, 2,
            "img2.png moved to the end but is still selected"
        );

        // Modified order with distinct mtimes: set img10 oldest, img2 middle, img1 newest.
        let t0 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let set_mtime = |name: &str, secs: u64| {
            let f = std::fs::OpenOptions::new()
                .write(true)
                .open(dir.join(name))
                .unwrap();
            f.set_modified(t0 + Duration::from_secs(secs)).unwrap();
        };
        set_mtime("img10.png", 10);
        set_mtime("img2.png", 20);
        set_mtime("img1.png", 30);
        let mod_desc = FolderNav::scan_for_with(
            &current,
            SortSpec {
                mode: SortMode::Modified,
                ascending: false,
            },
        );
        assert_eq!(
            names(&mod_desc.files),
            vec!["img1.png", "img2.png", "img10.png"]
        );
        assert_eq!(mod_desc.index, 1);
        let mod_asc = FolderNav::scan_for_with(
            &current,
            SortSpec {
                mode: SortMode::Modified,
                ascending: true,
            },
        );
        assert_eq!(
            names(&mod_asc.files),
            vec!["img10.png", "img2.png", "img1.png"]
        );
        assert_eq!(mod_asc.index, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sort_mode_strings_roundtrip_and_default_to_name() {
        assert_eq!(SortMode::Name.as_str(), "name");
        assert_eq!(SortMode::Modified.as_str(), "modified");
        assert_eq!(SortMode::Size.as_str(), "size");
        assert_eq!(SortMode::from_str("modified"), SortMode::Modified);
        assert_eq!(SortMode::from_str("size"), SortMode::Size);
        assert_eq!(SortMode::from_str("name"), SortMode::Name);
        assert_eq!(SortMode::from_str("bogus"), SortMode::Name);
        assert_eq!(SortMode::from_str(""), SortMode::Name);
    }
}
