//! P3-2: background pre-decode cache for the folder neighbours (±1) of the open picture.
//!
//! The cache is a small, strictly bounded LRU: at most [`MAX_CACHE_ITEMS`] decoded images
//! and [`MAX_CACHE_BYTES`] of pixel memory, with a single-image guard of
//! [`MAX_SINGLE_BYTES`] so one giant picture can never flush the whole cache or balloon
//! memory — it is simply skipped and decoded on demand. A cache hit is promoted to
//! most-recently-used, so stepping back and forth along the folder keeps hitting.
//!
//! Everything that can make a cached copy stale goes through this module: overwriting a
//! save or moving a file to the Recycle Bin calls [`PreloadCache::invalidate`]; changing
//! the folder or the sort order calls [`PreloadCache::clear`], which bumps the epoch so
//! results still in flight from a worker thread are recognised as stale and dropped.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::decode::DecodedAsset;

/// At most this many decoded pictures are kept around.
pub const MAX_CACHE_ITEMS: usize = 5;
/// Hard budget for the cached pixel buffers (premultiplied BGRA, 4 bytes per pixel).
pub const MAX_CACHE_BYTES: usize = 160 * 1024 * 1024;
/// A single picture bigger than this is never cached (it would take half the budget and
/// evict every neighbour); it still opens on demand through the normal decode path.
pub const MAX_SINGLE_BYTES: usize = MAX_CACHE_BYTES / 2;

struct CacheEntry {
    asset: DecodedAsset,
    bytes: usize,
}

/// LRU cache of decoded neighbour pictures plus the set of paths whose background decode
/// is currently in flight.
pub struct PreloadCache {
    entries: HashMap<PathBuf, CacheEntry>,
    /// LRU order: front = least recently used, back = most recently used.
    order: VecDeque<PathBuf>,
    /// Paths whose background decode is in flight (dedupes repeated triggers).
    pending: HashSet<PathBuf>,
    bytes: usize,
    /// Bumped by `clear()`; every in-flight job is stamped with the epoch it was planned
    /// under and its result is dropped when the epoch no longer matches.
    epoch: u64,
    max_items: usize,
    max_bytes: usize,
    max_single: usize,
}

impl Default for PreloadCache {
    fn default() -> Self {
        Self::with_limits(MAX_CACHE_ITEMS, MAX_CACHE_BYTES, MAX_SINGLE_BYTES)
    }
}

impl PreloadCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Explicit limits (unit tests use tiny budgets so eviction is exercised with a few
    /// bytes instead of hundreds of megabytes).
    pub fn with_limits(max_items: usize, max_bytes: usize, max_single: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            pending: HashSet::new(),
            bytes: 0,
            epoch: 0,
            max_items: max_items.max(1),
            max_bytes,
            max_single,
        }
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    // Inspection helpers — exercised by the unit tests below (budget / LRU / pending
    // invariants); the app itself only calls the mutating API above.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[cfg(test)]
    pub fn total_bytes(&self) -> usize {
        self.bytes
    }

    #[cfg(test)]
    pub fn contains(&self, path: &Path) -> bool {
        self.entries.contains_key(path)
    }

    #[cfg(test)]
    pub fn is_pending(&self, path: &Path) -> bool {
        self.pending.contains(path)
    }

    fn touch(&mut self, path: &Path) {
        if let Some(pos) = self.order.iter().position(|p| p == path) {
            if let Some(p) = self.order.remove(pos) {
                self.order.push_back(p);
            }
        }
    }

    /// Cache hit: returns a clone of the decoded asset and promotes the path to
    /// most-recently-used (so the neighbour we just stepped away from survives longest).
    pub fn get(&mut self, path: &Path) -> Option<DecodedAsset> {
        let asset = self.entries.get(path).map(|e| e.asset.clone())?;
        self.touch(path);
        Some(asset)
    }

    /// Marks `path` as being decoded in the background. Returns `false` when it is already
    /// cached or already in flight, i.e. nothing new should be scheduled for it.
    pub fn begin_pending(&mut self, path: &Path) -> bool {
        if self.entries.contains_key(path) || self.pending.contains(path) {
            return false;
        }
        self.pending.insert(path.to_path_buf());
        true
    }

    /// A background decode for `path` finished (success or failure). Returns `true` when
    /// the path was really pending — a result that arrives after `invalidate` / `clear`
    /// is stale and must not be inserted.
    pub fn finish_pending(&mut self, path: &Path) -> bool {
        self.pending.remove(path)
    }

    /// Inserts a decoded asset, evicting least-recently-used entries until both the item
    /// count and the byte budget hold again. `keep` (the picture on screen) is never
    /// evicted. Images above the single-image guard are refused outright. Returns `true`
    /// when the asset was cached.
    pub fn insert(&mut self, path: PathBuf, asset: DecodedAsset, keep: Option<&Path>) -> bool {
        let bytes = asset.approx_bytes();
        if bytes > self.max_single || bytes > self.max_bytes {
            return false;
        }
        if let Some(old) = self.entries.remove(&path) {
            self.bytes = self.bytes.saturating_sub(old.bytes);
            self.order.retain(|p| p != &path);
        }
        self.entries
            .insert(path.clone(), CacheEntry { asset, bytes });
        self.bytes += bytes;
        self.order.push_back(path);
        self.evict(keep);
        true
    }

    fn evict(&mut self, keep: Option<&Path>) {
        while self.entries.len() > self.max_items || self.bytes > self.max_bytes {
            // Least-recently-used entry that is not the picture on screen.
            let Some(pos) = self.order.iter().position(|p| Some(p.as_path()) != keep) else {
                break;
            };
            let Some(victim) = self.order.remove(pos) else {
                break;
            };
            if let Some(e) = self.entries.remove(&victim) {
                self.bytes = self.bytes.saturating_sub(e.bytes);
            }
        }
    }

    /// Drops one path from the cache and any in-flight decode for it: overwrite save,
    /// Recycle Bin delete. Returns `true` when a cached entry was removed.
    pub fn invalidate(&mut self, path: &Path) -> bool {
        self.pending.remove(path);
        if let Some(e) = self.entries.remove(path) {
            self.bytes = self.bytes.saturating_sub(e.bytes);
            self.order.retain(|p| p != path);
            true
        } else {
            false
        }
    }

    /// Drops every entry and every pending job, and bumps the epoch: folder switch, sort
    /// change, welcome screen. Worker results from before the call are dropped.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.pending.clear();
        self.bytes = 0;
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// Picks the neighbours to pre-decode, in the given order (the caller passes them
    /// direction-first), skipping the open picture, anything already cached or in flight,
    /// and files already known to be too big to cache. The returned paths are marked
    /// pending until `finish_pending` (or `invalidate` / `clear`) is called for them.
    pub fn plan(&mut self, neighbours: &[PathBuf], current: Option<&Path>) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for p in neighbours {
            if Some(p.as_path()) == current {
                continue;
            }
            if !self.begin_pending(p) {
                continue;
            }
            let too_big = std::fs::metadata(p)
                .map(|m| m.len() as usize > self.max_single)
                .unwrap_or(true);
            if too_big {
                self.pending.remove(p);
                continue;
            }
            out.push(p.clone());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::DecodedFrame;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn asset(bytes: usize) -> DecodedAsset {
        DecodedAsset {
            width: 1,
            height: 1,
            frames: vec![DecodedFrame {
                width: 1,
                height: 1,
                pixels_pbgra: vec![0u8; bytes],
                delay_ms: 0,
            }],
            format_label: "PNG".to_string(),
            decode_ms: 0,
            svg_tree: None,
            svg_raster_scale: 1.0,
        }
    }

    fn p(name: &str) -> PathBuf {
        PathBuf::from("C:\\pics").join(name)
    }

    #[test]
    fn cache_hit_promotes_to_most_recently_used_and_lru_evicts_the_oldest() {
        let mut cache = PreloadCache::with_limits(3, 10_000, 10_000);
        assert!(cache.insert(p("a.png"), asset(10), None));
        assert!(cache.insert(p("b.png"), asset(10), None));
        assert!(cache.insert(p("c.png"), asset(10), None));
        assert_eq!(cache.len(), 3);
        // Hit on the OLDEST entry promotes it: b.png becomes the LRU one now.
        assert!(cache.get(Path::new("C:\\pics\\a.png")).is_some());
        // Inserting d.png evicts b.png (least recently used), never a.png or c.png.
        assert!(cache.insert(p("d.png"), asset(10), None));
        assert_eq!(cache.len(), 3);
        assert!(cache.contains(Path::new("C:\\pics\\a.png")));
        assert!(!cache.contains(Path::new("C:\\pics\\b.png")));
        assert!(cache.contains(Path::new("C:\\pics\\c.png")));
        assert!(cache.contains(Path::new("C:\\pics\\d.png")));
        // Re-inserting an existing path replaces it instead of growing the cache or
        // double-counting its bytes.
        let before = cache.total_bytes();
        assert!(cache.insert(p("d.png"), asset(12), None));
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.total_bytes(), before - 10 + 12);
        // A miss returns nothing and leaves the order untouched.
        assert!(cache.get(Path::new("C:\\pics\\missing.png")).is_none());
    }

    #[test]
    fn byte_budget_and_single_image_guard_skip_giant_pictures() {
        let mut cache = PreloadCache::with_limits(10, 100, 60);
        // 50 bytes: cached. 50 more: cached (total 100 == budget).
        assert!(cache.insert(p("a.png"), asset(50), None));
        assert!(cache.insert(p("b.png"), asset(50), None));
        assert_eq!(cache.total_bytes(), 100);
        // 51 bytes more would exceed the budget (151 > 100): the LRU entries are evicted
        // until it holds again — a.png goes first, then b.png (50 + 51 = 101 still > 100).
        assert!(cache.insert(p("c.png"), asset(51), None));
        assert_eq!(cache.len(), 1);
        assert!(!cache.contains(Path::new("C:\\pics\\a.png")));
        assert!(!cache.contains(Path::new("C:\\pics\\b.png")));
        assert!(cache.contains(Path::new("C:\\pics\\c.png")));
        assert_eq!(cache.total_bytes(), 51);
        // 49 bytes fit exactly into the remaining budget (51 + 49 == 100).
        assert!(cache.insert(p("d.png"), asset(49), None));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 100);
        // Over the single-image guard (60 bytes): refused, nothing cached, nothing evicted.
        assert!(!cache.insert(p("huge.png"), asset(61), None));
        assert!(!cache.contains(Path::new("C:\\pics\\huge.png")));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 100);
        // A single picture larger than the whole budget is refused too.
        assert!(!cache.insert(p("giant.png"), asset(500), None));
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn insert_never_evicts_the_open_picture() {
        let mut cache = PreloadCache::with_limits(2, 100, 100);
        let current = p("open.png");
        assert!(cache.insert(current.clone(), asset(10), Some(&current)));
        // b is inserted first, so a (the open picture) is the LRU entry.
        assert!(cache.insert(p("a.png"), asset(10), Some(&current)));
        assert!(cache.insert(p("b.png"), asset(10), Some(&current)));
        // Count is 3 > 2: the LRU entry is open.png, but `keep` protects it — a.png goes.
        assert_eq!(cache.len(), 2);
        assert!(cache.contains(&current));
        assert!(!cache.contains(Path::new("C:\\pics\\a.png")));
        assert!(cache.contains(Path::new("C:\\pics\\b.png")));
        // Without the keep hint the same sequence evicts open.png.
        let mut cache = PreloadCache::with_limits(2, 100, 100);
        assert!(cache.insert(p("open.png"), asset(10), None));
        assert!(cache.insert(p("a.png"), asset(10), None));
        assert!(cache.insert(p("b.png"), asset(10), None));
        assert!(!cache.contains(Path::new("C:\\pics\\open.png")));
    }

    #[test]
    fn invalidate_and_clear_drop_entries_pending_jobs_and_stale_epochs() {
        let mut cache = PreloadCache::with_limits(5, 1000, 1000);
        let epoch0 = cache.epoch();
        // Overwrite save / delete of one path: entry + in-flight job both go.
        assert!(cache.begin_pending(Path::new("C:\\pics\\a.png")));
        assert!(cache.insert(p("a.png"), asset(10), None));
        assert!(cache.invalidate(Path::new("C:\\pics\\a.png")));
        assert!(!cache.contains(Path::new("C:\\pics\\a.png")));
        assert!(!cache.is_pending(Path::new("C:\\pics\\a.png")));
        // The worker result that was already on its way is recognised as stale.
        assert!(!cache.finish_pending(Path::new("C:\\pics\\a.png")));
        assert_eq!(cache.total_bytes(), 0);
        // Invalidating an unknown path is a harmless no-op.
        assert!(!cache.invalidate(Path::new("C:\\pics\\nope.png")));

        // Normal in-flight job: finish_pending reports it was pending exactly once.
        assert!(cache.begin_pending(Path::new("C:\\pics\\b.png")));
        assert!(
            !cache.begin_pending(Path::new("C:\\pics\\b.png")),
            "already in flight"
        );
        assert!(cache.insert(p("b.png"), asset(10), None));
        assert!(
            !cache.begin_pending(Path::new("C:\\pics\\b.png")),
            "already cached"
        );
        assert!(cache.finish_pending(Path::new("C:\\pics\\b.png")));
        assert!(!cache.finish_pending(Path::new("C:\\pics\\b.png")));

        // Sort change / folder switch: everything goes and the epoch advances.
        assert!(cache.begin_pending(Path::new("C:\\pics\\c.png")));
        cache.clear();
        assert!(cache.is_empty());
        assert_eq!(cache.total_bytes(), 0);
        assert!(!cache.is_pending(Path::new("C:\\pics\\c.png")));
        assert_eq!(cache.epoch(), epoch0 + 1);
        // An old-epoch result (finish_pending false) must not be inserted by the caller.
        assert!(!cache.finish_pending(Path::new("C:\\pics\\c.png")));
        // Planning after the clear works again under the new epoch.
        assert!(cache.begin_pending(Path::new("C:\\pics\\c.png")));
        assert_eq!(cache.epoch(), epoch0 + 1);
    }

    #[test]
    fn plan_skips_current_cached_pending_and_oversize_files() {
        let dir = std::env::temp_dir().join(format!(
            "glassview-preload-plan-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.png");
        let big = dir.join("big.png");
        let missing = dir.join("missing.png");
        let x = dir.join("x.png");
        let second = dir.join("second.png");
        std::fs::write(&small, vec![0u8; 10]).unwrap();
        std::fs::write(&big, vec![0u8; 200]).unwrap();
        std::fs::write(&x, vec![0u8; 10]).unwrap();
        std::fs::write(&second, vec![0u8; 10]).unwrap();

        let mut cache = PreloadCache::with_limits(5, 1000, 100);
        // Current picture is skipped even if it is listed as a neighbour.
        let jobs = cache.plan(&[small.clone(), x.clone()], Some(&small));
        assert_eq!(jobs, vec![x.clone()]);
        // small.png was not scheduled and is not pending; x.png is pending now.
        assert!(!cache.is_pending(&small));
        assert!(cache.is_pending(&x));

        // Oversize file (200 B > 100 B single guard) is skipped, and not left pending.
        let jobs = cache.plan(std::slice::from_ref(&big), None);
        assert!(jobs.is_empty());
        assert!(!cache.is_pending(&big));
        // Missing file is skipped as well.
        let jobs = cache.plan(std::slice::from_ref(&missing), None);
        assert!(jobs.is_empty());
        assert!(!cache.is_pending(&missing));

        // Already in flight → not planned twice.
        let jobs = cache.plan(std::slice::from_ref(&x), None);
        assert!(jobs.is_empty());
        // Already cached → not planned again.
        assert!(cache.finish_pending(&x));
        assert!(cache.insert(x.clone(), asset(4), None));
        let jobs = cache.plan(std::slice::from_ref(&x), None);
        assert!(jobs.is_empty());

        // Direction-first order is preserved in the returned plan.
        let jobs = cache.plan(&[second.clone(), small.clone()], None);
        assert_eq!(jobs, vec![second.clone(), small.clone()]);
        assert!(cache.is_pending(&second));
        assert!(cache.is_pending(&small));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
