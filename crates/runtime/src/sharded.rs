//! 16-shard deadlock-free slab allocator for Krell's heap `Store`.
//!
//! Each shard is protected by its own `Mutex<SlabShard>`. Handles encode
//! `(shard, local_idx)` with handle `0` permanently reserved as null/empty:
//!   `handle = (local_idx << SHARD_SHIFT) | shard`   (`local_idx >= 1`).
//!
//! - Threads receive a round-robin preferred shard on first use so concurrent
//!   allocations naturally spread across all 16 shards with minimal contention.
//! - `retain(h)` and single-object reads lock only `shards[h & SHARD_MASK]`.
//! - `release(root)` is iterative (explicit work stack) and locks only one
//!   shard per handle, releasing the lock before moving to child handles —
//!   deadlock-free across shards and safe for arbitrarily deep chains.
//! - `live_count()` is an O(1) lock-free `AtomicI64` load.
//! - `collect_cycles()` locks all 16 shards in strict ascending order
//!   (`0..NUM_SHARDS`), guaranteeing zero deadlocks and exact handling of
//!   cross-shard reference cycles and `@limit(memory)` refunds.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, Weak};
use std::time::Instant;

use crate::{estimate_obj_bytes, Entry, HeapObj, SharedContract, Store, StructMeta, ValKind};

pub const NUM_SHARDS: usize = 16;
const SHARD_SHIFT: usize = 4;
const SHARD_MASK: usize = NUM_SHARDS - 1;

pub const DEFAULT_GC_THRESHOLD: u64 = 4_096;
pub const DEFAULT_GC_MAX_THRESHOLD: u64 = 1_048_576;
const GC_ALLOC_BATCH: u64 = 64;

static NEXT_THREAD_SHARD: AtomicUsize = AtomicUsize::new(0);

struct TlsAllocBatch {
    count: u64,
    target: Option<Weak<AtomicU64>>,
}

impl TlsAllocBatch {
    const fn new() -> Self {
        Self {
            count: 0,
            target: None,
        }
    }

    /// Flush any pending container allocation count to the owning store
    /// without invoking GC or acquiring any mutex (safe in TLS `Drop`).
    fn flush(&mut self) {
        if self.count == 0 {
            return;
        }
        let pending = self.count;
        self.count = 0;
        if let Some(target) = self.target.as_ref().and_then(Weak::upgrade) {
            target.fetch_add(pending, Ordering::Relaxed);
        }
    }

    #[cfg(test)]
    fn reset(&mut self) {
        self.count = 0;
        self.target = None;
    }
}

impl Drop for TlsAllocBatch {
    fn drop(&mut self) {
        // Never trigger GC or access destroyed stores during TLS teardown:
        // Weak::upgrade() returns None if the store was already dropped.
        self.flush();
    }
}

thread_local! {
    static THREAD_SHARD: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    static TLS_CONTAINER_ALLOCS: std::cell::RefCell<TlsAllocBatch> = const { std::cell::RefCell::new(TlsAllocBatch::new()) };
    static IN_GC_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct GcTelemetry {
    pub enabled: bool,
    pub runs: u64,
    pub examined_total: u64,
    pub freed_total: u64,
    pub last_examined: u64,
    pub last_freed: u64,
    pub skipped_single_flight: u64,
    pub threshold: u64,
    pub allocs_since_gc: u64,
    pub last_pause_ns: u64,
}

#[derive(Default)]
struct GcScratch {
    ext_refs: Vec<Vec<i64>>,
    alive: Vec<Vec<bool>>,
    live_coords: Vec<(usize, usize)>,
    children: Vec<i64>,
    stack: Vec<(usize, usize)>,
}

struct GcState {
    enabled: AtomicBool,
    in_progress: AtomicBool,
    allocs_since_gc: Arc<AtomicU64>,
    threshold: AtomicU64,
    min_threshold: AtomicU64,
    max_threshold: AtomicU64,
    runs: AtomicU64,
    examined_total: AtomicU64,
    freed_total: AtomicU64,
    last_examined: AtomicU64,
    last_freed: AtomicU64,
    skipped_single_flight: AtomicU64,
    last_pause_ns: AtomicU64,
    scratch: Mutex<GcScratch>,
}

impl GcState {
    fn from_env() -> Self {
        let enabled = std::env::var("KRELL_AUTO_GC")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        let min_threshold = std::env::var("KRELL_GC_THRESHOLD")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(DEFAULT_GC_THRESHOLD);
        let max_threshold = std::env::var("KRELL_GC_MAX_THRESHOLD")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map(|n| n.max(min_threshold))
            .unwrap_or_else(|| DEFAULT_GC_MAX_THRESHOLD.max(min_threshold));
        Self::new(enabled, min_threshold, max_threshold)
    }

    fn new(enabled: bool, min_threshold: u64, max_threshold: u64) -> Self {
        let min_t = min_threshold.max(1);
        let max_t = max_threshold.max(min_t);
        Self {
            enabled: AtomicBool::new(enabled),
            in_progress: AtomicBool::new(false),
            allocs_since_gc: Arc::new(AtomicU64::new(0)),
            threshold: AtomicU64::new(min_t),
            min_threshold: AtomicU64::new(min_t),
            max_threshold: AtomicU64::new(max_t),
            runs: AtomicU64::new(0),
            examined_total: AtomicU64::new(0),
            freed_total: AtomicU64::new(0),
            last_examined: AtomicU64::new(0),
            last_freed: AtomicU64::new(0),
            skipped_single_flight: AtomicU64::new(0),
            last_pause_ns: AtomicU64::new(0),
            scratch: Mutex::new(GcScratch::default()),
        }
    }
}

struct GcInProgressGuard<'a>(&'a AtomicBool);

impl Drop for GcInProgressGuard<'_> {
    fn drop(&mut self) {
        IN_GC_THREAD.with(|c| c.set(false));
        self.0.store(false, Ordering::Release);
    }
}

#[inline]
pub fn current_thread_shard() -> usize {
    THREAD_SHARD.with(|cell| match cell.get() {
        Some(s) => s,
        None => {
            let s = NEXT_THREAD_SHARD.fetch_add(1, Ordering::Relaxed) & SHARD_MASK;
            cell.set(Some(s));
            s
        }
    })
}

#[inline]
pub fn encode_handle(shard: usize, local_idx: usize) -> i64 {
    ((local_idx << SHARD_SHIFT) | (shard & SHARD_MASK)) as i64
}

#[inline]
pub fn decode_handle(id: i64) -> Option<(usize, usize)> {
    if id <= 0 {
        return None;
    }
    let u = id as usize;
    let shard = u & SHARD_MASK;
    let local_idx = u >> SHARD_SHIFT;
    if local_idx == 0 {
        return None;
    }
    Some((shard, local_idx))
}

struct SlabShard {
    /// 1-indexed slab: slot `0` is permanently `None`.
    objects: Vec<Option<Entry>>,
    free: Vec<usize>,
    live: i64,
}

impl SlabShard {
    fn new() -> Self {
        Self {
            objects: vec![None],
            free: Vec::new(),
            live: 0,
        }
    }
}

/// Sharded heap store preserving exact refcounting, cross-shard cycle
/// collection, iterative release, and `@limit(memory)` byte accounting.
pub struct ShardedStore {
    shards: [Mutex<SlabShard>; NUM_SHARDS],
    struct_metas: RwLock<Vec<StructMeta>>,
    live_total: AtomicI64,
    gc: GcState,
}

impl Default for ShardedStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ShardedStore {
    pub fn new() -> Self {
        Self {
            shards: std::array::from_fn(|_| Mutex::new(SlabShard::new())),
            struct_metas: RwLock::new(Vec::new()),
            live_total: AtomicI64::new(0),
            gc: GcState::from_env(),
        }
    }

    #[cfg(test)]
    pub(crate) fn configure_auto_gc(&self, enabled: bool, min_threshold: u64, max_threshold: u64) {
        let min_t = min_threshold.max(1);
        let max_t = max_threshold.max(min_t);
        self.gc.min_threshold.store(min_t, Ordering::Relaxed);
        self.gc.max_threshold.store(max_t, Ordering::Relaxed);
        self.gc.threshold.store(min_t, Ordering::Relaxed);
        self.gc.allocs_since_gc.store(0, Ordering::Relaxed);
        TLS_CONTAINER_ALLOCS.with(|c| c.borrow_mut().reset());
        self.gc.enabled.store(enabled, Ordering::Release);
    }

    #[allow(dead_code)]
    pub(crate) fn gc_telemetry(&self) -> GcTelemetry {
        GcTelemetry {
            enabled: self.gc.enabled.load(Ordering::Relaxed),
            runs: self.gc.runs.load(Ordering::Relaxed),
            examined_total: self.gc.examined_total.load(Ordering::Relaxed),
            freed_total: self.gc.freed_total.load(Ordering::Relaxed),
            last_examined: self.gc.last_examined.load(Ordering::Relaxed),
            last_freed: self.gc.last_freed.load(Ordering::Relaxed),
            skipped_single_flight: self.gc.skipped_single_flight.load(Ordering::Relaxed),
            threshold: self.gc.threshold.load(Ordering::Relaxed),
            allocs_since_gc: self.gc.allocs_since_gc.load(Ordering::Relaxed),
            last_pause_ns: self.gc.last_pause_ns.load(Ordering::Relaxed),
        }
    }

    #[inline]
    fn lock_shard(&self, idx: usize) -> MutexGuard<'_, SlabShard> {
        self.shards[idx].lock().unwrap_or_else(|e| e.into_inner())
    }

    #[inline]
    pub fn live_count(&self) -> i64 {
        self.live_total.load(Ordering::Relaxed)
    }

    pub fn register_struct(&self, id: usize, name: String, nfields: usize) {
        let mut metas = self.struct_metas.write().unwrap_or_else(|e| e.into_inner());
        if metas.len() <= id {
            metas.resize_with(id + 1, || StructMeta {
                name: String::new(),
                field_names: Vec::new(),
                field_kinds: Vec::new(),
            });
        }
        metas[id] = StructMeta {
            name,
            field_names: vec![String::new(); nfields],
            field_kinds: vec![ValKind::Int; nfields],
        };
    }

    pub fn register_struct_field(&self, id: usize, idx: usize, name: String, kind: ValKind) {
        let mut metas = self.struct_metas.write().unwrap_or_else(|e| e.into_inner());
        if let Some(meta) = metas.get_mut(id) {
            if idx < meta.field_names.len() {
                meta.field_names[idx] = name;
                meta.field_kinds[idx] = kind;
            }
        }
    }

    #[inline]
    pub fn insert(&self, obj: HeapObj) -> i64 {
        if crate::active_contract_count() == 0 {
            return self.insert_with_contracts(obj, Vec::new());
        }
        let active = crate::THREAD_CONTRACTS.with(|cell| cell.borrow().clone());
        self.insert_with_contracts(obj, active)
    }

    #[inline]
    pub fn check_net_perm(&self, url: &str) -> Result<(), String> {
        crate::THREAD_PERMS.with(|cell| {
            let tperms = cell.borrow();
            for frame in tperms.iter() {
                if !frame.net {
                    return Err(format!(
                        "permission denied: net access to '{url}' is not allowed in '{}'",
                        frame.func_name
                    ));
                }
            }
            Ok(())
        })
    }

    #[inline]
    pub fn check_fs_perm(&self, path: &str, write: bool) -> Result<(), String> {
        let kind = if write { "fs.write" } else { "fs.read" };
        crate::THREAD_PERMS.with(|cell| {
            let tperms = cell.borrow();
            for frame in tperms.iter() {
                let rule = if write {
                    &frame.fs_write
                } else {
                    &frame.fs_read
                };
                let ok = match rule {
                    crate::FsPermRule::Deny => false,
                    crate::FsPermRule::AllowAll => true,
                    crate::FsPermRule::Prefix(pre) => crate::path_allowed_by_prefix(path, pre),
                };
                if !ok {
                    return Err(format!(
                        "permission denied: {kind} on '{path}' is not allowed in '{}'",
                        frame.func_name
                    ));
                }
            }
            Ok(())
        })
    }

    #[inline]
    pub fn has_active_contracts(&self) -> bool {
        crate::THREAD_CONTRACTS.with(|cell| !cell.borrow().is_empty())
    }

    pub fn make_map_key(&self, key_kind: ValKind, raw: i64) -> crate::MapKey {
        match key_kind {
            ValKind::Bool => crate::MapKey::Bool(raw != 0),
            ValKind::Heap => crate::MapKey::Str(self.get_str(raw).unwrap_or_default()),
            _ => crate::MapKey::Int(raw),
        }
    }

    pub fn map_set_inner(&self, h: i64, key: i64, val: i64, key_is_heap: bool, val_is_heap: bool) {
        let key_kind = self.with_entry(h, |e| match &e.obj {
            HeapObj::Map { key_kind, .. } => Some(*key_kind),
            _ => None,
        });
        let Some(Some(key_kind)) = key_kind else {
            if key_is_heap {
                self.release(key);
            }
            if val_is_heap {
                self.release(val);
            }
            return;
        };
        let mk = self.make_map_key(key_kind, key);
        let mut to_release_val = 0i64;
        let mut to_release_key = 0i64;
        let grew = self
            .with_entry_mut(h, |entry| {
                if let HeapObj::Map {
                    entries,
                    index,
                    live,
                    ..
                } = &mut entry.obj
                {
                    if let Some(&pos) = index.get(&mk) {
                        if let Some(pair) = entries[pos].as_mut() {
                            to_release_val = pair.1;
                            pair.1 = val;
                        }
                        to_release_key = key;
                        return 0u64;
                    }
                    let old_entries_cap = entries.capacity();
                    let old_index_cap = index.capacity();
                    let pos = entries.len();
                    entries.push(Some((key, val)));
                    index.insert(mk, pos);
                    *live += 1;
                    if !entry.alloc_contracts.is_empty() {
                        let entries_delta =
                            entries.capacity().saturating_sub(old_entries_cap) as u64 * 16;
                        let index_delta =
                            index.capacity().saturating_sub(old_index_cap) as u64 * 24;
                        return entries_delta.saturating_add(index_delta);
                    }
                }
                0u64
            })
            .unwrap_or(0);
        if grew > 0 {
            self.charge_extra_for_entry(h, grew);
        }
        if key_is_heap && to_release_key != 0 {
            self.release(to_release_key);
        }
        if val_is_heap && to_release_val != 0 {
            self.release(to_release_val);
        }
    }

    pub fn charge_extra_for_entry(&self, id: i64, extra: u64) {
        if extra == 0 {
            return;
        }
        let contracts_opt = self.with_entry_mut(id, |entry| {
            if entry.alloc_contracts.is_empty() {
                None
            } else {
                entry.tracked_bytes = entry.tracked_bytes.saturating_add(extra);
                Some(entry.alloc_contracts.clone())
            }
        });
        if let Some(Some(contracts)) = contracts_opt {
            if let Some(err) = Store::charge_contracts(&contracts, extra, "<runtime>", 0) {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
    }

    #[inline]
    pub fn charge_step(&self, file: &str, line: i64) -> Option<String> {
        self.charge_step_n(1, file, line)
    }

    #[inline]
    pub fn charge_step_n(&self, n: u64, file: &str, line: i64) -> Option<String> {
        crate::THREAD_CONTRACTS.with(|cell| {
            let tc = cell.borrow();
            if tc.is_empty() {
                return None;
            }
            for frame_arc in tc.iter() {
                let mut frame = frame_arc.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(ref mut rem) = frame.steps_remaining {
                    if *rem < n {
                        return Some(format!(
                            "runtime error at {file}:{line}\n  step limit exceeded in '{}' (limit: {} steps)",
                            frame.func_name,
                            frame.max_steps.unwrap_or(0)
                        ));
                    }
                    *rem -= n;
                    if *rem == 0 {
                        return Some(format!(
                            "runtime error at {file}:{line}\n  step limit exceeded in '{}' (limit: {} steps)",
                            frame.func_name,
                            frame.max_steps.unwrap_or(0)
                        ));
                    }
                }
            }
            None
        })
    }

    #[inline]
    pub fn insert_with_contracts(
        &self,
        obj: HeapObj,
        active_contracts: Vec<SharedContract>,
    ) -> i64 {
        let shard_idx = current_thread_shard();
        self.insert_in_shard(shard_idx, obj, active_contracts)
    }

    #[inline]
    pub fn insert_in_shard(
        &self,
        shard_idx: usize,
        obj: HeapObj,
        active_contracts: Vec<SharedContract>,
    ) -> i64 {
        let sidx = shard_idx & SHARD_MASK;
        let is_container = matches!(
            obj,
            HeapObj::Array { .. } | HeapObj::Struct { .. } | HeapObj::Map { .. }
        );
        let tracked_bytes = if active_contracts.is_empty() {
            0
        } else {
            let b = estimate_obj_bytes(&obj);
            if let Some(err) = Store::charge_contracts(&active_contracts, b, "<runtime>", 0) {
                eprintln!("{err}");
                std::process::exit(1);
            }
            b
        };
        let entry = Entry {
            obj,
            refs: 1,
            tracked_bytes,
            alloc_contracts: active_contracts,
        };
        let handle = {
            let mut shard = self.lock_shard(sidx);
            shard.live += 1;
            self.live_total.fetch_add(1, Ordering::Relaxed);
            if let Some(local_idx) = shard.free.pop() {
                if let Some(slot) = shard.objects.get_mut(local_idx) {
                    *slot = Some(entry);
                    encode_handle(sidx, local_idx)
                } else {
                    let local_idx = shard.objects.len();
                    shard.objects.push(Some(entry));
                    encode_handle(sidx, local_idx)
                }
            } else {
                let local_idx = shard.objects.len();
                shard.objects.push(Some(entry));
                encode_handle(sidx, local_idx)
            }
        };
        // Shard lock is now released. Newly allocated `handle` has `refs = 1`
        // and zero incoming container edges, so `ext_refs(handle) >= 1` holds.
        if is_container && self.gc.enabled.load(Ordering::Relaxed) {
            self.record_container_alloc();
        }
        handle
    }

    #[inline]
    fn record_container_alloc(&self) {
        let threshold = self.gc.threshold.load(Ordering::Relaxed).max(1);
        let batch = if threshold <= 256 {
            1
        } else {
            GC_ALLOC_BATCH.min((threshold / 4).max(1))
        };
        let my_ptr = Arc::as_ptr(&self.gc.allocs_since_gc);
        let pending = TLS_CONTAINER_ALLOCS.with(|cell| {
            let mut b = cell.borrow_mut();
            let same_store = b
                .target
                .as_ref()
                .is_some_and(|w| std::ptr::eq(w.as_ptr(), my_ptr));
            if !same_store {
                b.flush();
                b.target = Some(Arc::downgrade(&self.gc.allocs_since_gc));
            }
            b.count = b.count.saturating_add(1);
            if b.count >= batch {
                let n = b.count;
                b.count = 0;
                n
            } else {
                0
            }
        });
        if pending == 0 {
            return;
        }
        let total = self
            .gc
            .allocs_since_gc
            .fetch_add(pending, Ordering::Relaxed)
            .saturating_add(pending);
        if total >= threshold {
            self.try_auto_collect();
        }
    }

    /// Non-blocking single-flight automatic cycle collection trigger.
    /// Must never be called while holding any shard mutex.
    fn try_auto_collect(&self) {
        if IN_GC_THREAD.with(|c| c.get()) {
            return;
        }
        if self
            .gc
            .in_progress
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            self.gc
                .skipped_single_flight
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        IN_GC_THREAD.with(|c| c.set(true));
        let _guard = GcInProgressGuard(&self.gc.in_progress);
        let _ = self.collect_cycles_inner();
    }

    #[inline]
    pub fn retain(&self, id: i64) {
        let Some((sidx, local_idx)) = decode_handle(id) else {
            return;
        };
        let mut shard = self.lock_shard(sidx);
        if let Some(Some(e)) = shard.objects.get_mut(local_idx) {
            e.refs += 1;
        }
    }

    #[inline]
    pub fn with_entry<R>(&self, id: i64, f: impl FnOnce(&Entry) -> R) -> Option<R> {
        let (sidx, local_idx) = decode_handle(id)?;
        let shard = self.lock_shard(sidx);
        let entry = shard.objects.get(local_idx)?.as_ref()?;
        Some(f(entry))
    }

    #[inline]
    pub fn with_entry_mut<R>(&self, id: i64, f: impl FnOnce(&mut Entry) -> R) -> Option<R> {
        let (sidx, local_idx) = decode_handle(id)?;
        let mut shard = self.lock_shard(sidx);
        let entry = shard.objects.get_mut(local_idx)?.as_mut()?;
        Some(f(entry))
    }

    /// Read a child handle from `h` and (when `is_heap` is true) atomically
    /// retain that child while holding BOTH `h`'s and the child's shard locks
    /// in strict ascending shard order (`min(sh, sv) < max(sh, sv)`).
    ///
    /// Returns `None` if `h` itself is invalid/freed.
    ///
    /// Safety / deadlock-freedom:
    /// - Same shard (`sv == sh`): retains directly under the single shard lock.
    /// - Ascending (`sv > sh`): acquires `shards[sv]` while holding `shards[sh]`.
    /// - Reverse (`sv < sh`): drops `shards[sh]`, acquires `shards[sv]` then
    ///   `shards[sh]`, re-reads `h`, retains only if the slot still holds `val`,
    ///   otherwise retries.
    #[inline]
    pub fn get_and_retain<E>(
        &self,
        h: i64,
        is_heap: bool,
        mut read: impl FnMut(&Entry) -> Result<i64, E>,
    ) -> Option<Result<i64, E>> {
        let (sh, lh) = decode_handle(h)?;
        if !is_heap {
            let guard = self.lock_shard(sh);
            let entry = guard.objects.get(lh)?.as_ref()?;
            return Some(read(entry));
        }
        loop {
            let val = {
                let mut guard = self.lock_shard(sh);
                let entry = guard.objects.get(lh)?.as_ref()?;
                let v = match read(entry) {
                    Ok(v) => v,
                    Err(e) => return Some(Err(e)),
                };
                let Some((sv, lv)) = decode_handle(v) else {
                    return Some(Ok(v));
                };
                if sv == sh {
                    if let Some(Some(child)) = guard.objects.get_mut(lv) {
                        child.refs += 1;
                    }
                    return Some(Ok(v));
                }
                if sv > sh {
                    let mut gv = self.lock_shard(sv);
                    if let Some(Some(child)) = gv.objects.get_mut(lv) {
                        child.refs += 1;
                    }
                    return Some(Ok(v));
                }
                v
            };
            // Reverse order (`sv < sh`): acquire `sv` then `sh` strictly ascending.
            let (sv, lv) = decode_handle(val)?;
            let mut gv = self.lock_shard(sv);
            let gh = self.lock_shard(sh);
            let entry = gh.objects.get(lh)?.as_ref()?;
            let cur = match read(entry) {
                Ok(c) => c,
                Err(e) => return Some(Err(e)),
            };
            if cur == val {
                if let Some(Some(child)) = gv.objects.get_mut(lv) {
                    child.refs += 1;
                }
                return Some(Ok(val));
            }
            // Slot mutated while acquiring locks in ascending order; retry.
        }
    }

    /// Lock the shards owning `a` and `b` in strict ascending index order
    /// (deadlock-free) and pass their entries to `f`.
    pub fn with_two_entries<R>(
        &self,
        a: i64,
        b: i64,
        f: impl FnOnce(Option<&Entry>, Option<&Entry>) -> R,
    ) -> R {
        let da = decode_handle(a);
        let db = decode_handle(b);
        match (da, db) {
            (None, None) => f(None, None),
            (Some((sa, la)), None) => {
                let g = self.lock_shard(sa);
                let ea = g.objects.get(la).and_then(|s| s.as_ref());
                f(ea, None)
            }
            (None, Some((sb, lb))) => {
                let g = self.lock_shard(sb);
                let eb = g.objects.get(lb).and_then(|s| s.as_ref());
                f(None, eb)
            }
            (Some((sa, la)), Some((sb, lb))) if sa == sb => {
                let g = self.lock_shard(sa);
                let ea = g.objects.get(la).and_then(|s| s.as_ref());
                let eb = g.objects.get(lb).and_then(|s| s.as_ref());
                f(ea, eb)
            }
            (Some((sa, la)), Some((sb, lb))) if sa < sb => {
                let ga = self.lock_shard(sa);
                let gb = self.lock_shard(sb);
                let ea = ga.objects.get(la).and_then(|s| s.as_ref());
                let eb = gb.objects.get(lb).and_then(|s| s.as_ref());
                f(ea, eb)
            }
            (Some((sa, la)), Some((sb, lb))) => {
                let gb = self.lock_shard(sb);
                let ga = self.lock_shard(sa);
                let ea = ga.objects.get(la).and_then(|s| s.as_ref());
                let eb = gb.objects.get(lb).and_then(|s| s.as_ref());
                f(ea, eb)
            }
        }
    }

    #[inline]
    pub fn struct_meta(&self, struct_id: usize) -> Option<StructMeta> {
        self.struct_metas
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(struct_id)
            .cloned()
    }

    #[inline]
    pub fn get_str(&self, id: i64) -> Option<String> {
        let (sidx, local_idx) = decode_handle(id)?;
        let shard = self.lock_shard(sidx);
        match &shard.objects.get(local_idx)?.as_ref()?.obj {
            HeapObj::Str(s) => Some(s.clone()),
            _ => None,
        }
    }

    /// Snapshot string-to-string entries from a `map[string, string]` handle across shards.
    pub fn get_map_string_pairs(&self, id: i64) -> Vec<(String, String)> {
        let Some((sidx, local_idx)) = decode_handle(id) else {
            return Vec::new();
        };
        let raw_pairs: Vec<(i64, i64)> = {
            let shard = self.lock_shard(sidx);
            match shard.objects.get(local_idx).and_then(|o| o.as_ref()) {
                Some(entry) => match &entry.obj {
                    HeapObj::Map { entries, .. } => entries.iter().filter_map(|e| *e).collect(),
                    _ => Vec::new(),
                },
                None => Vec::new(),
            }
        };
        let mut out = Vec::with_capacity(raw_pairs.len());
        for (kh, vh) in raw_pairs {
            if let (Some(k), Some(v)) = (self.get_str(kh), self.get_str(vh)) {
                out.push((k, v));
            }
        }
        out
    }

    /// Cycle-safe formatter matching `Store::format_heap`, locking one shard per node.
    pub fn format_heap(&self, root_id: i64) -> String {
        use std::collections::HashSet;
        enum Frame {
            Value(i64, bool),
            Text(&'static str),
            Owned(String),
            Leave(i64),
        }
        let mut out = String::with_capacity(64);
        let mut active: HashSet<i64> = HashSet::new();
        let mut stack: Vec<Frame> = Vec::with_capacity(16);
        stack.push(Frame::Value(root_id, false));
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Text(t) => out.push_str(t),
                Frame::Owned(t) => out.push_str(&t),
                Frame::Leave(id) => {
                    active.remove(&id);
                }
                Frame::Value(id, quote_str) => {
                    if id == 0 {
                        out.push_str("<empty>");
                        continue;
                    }
                    let obj_snap = self.with_entry(id, |e| match &e.obj {
                        HeapObj::Str(s) => Ok(if quote_str {
                            format!("{s:?}")
                        } else {
                            s.clone()
                        }),
                        HeapObj::Json(v) => Ok(v.to_string()),
                        HeapObj::Array { elem_kind, items } => Err((
                            0u8,
                            *elem_kind,
                            items.clone(),
                            0usize,
                            Vec::<(i64, i64)>::new(),
                        )),
                        HeapObj::Struct { struct_id, fields } => Err((
                            1u8,
                            ValKind::Int,
                            fields.clone(),
                            *struct_id,
                            Vec::<(i64, i64)>::new(),
                        )),
                        HeapObj::Map {
                            key_kind,
                            val_kind,
                            entries,
                            ..
                        } => {
                            let pairs: Vec<(i64, i64)> =
                                entries.iter().flatten().copied().collect();
                            Err((
                                2u8,
                                *key_kind,
                                Vec::new(),
                                if *val_kind == ValKind::Float {
                                    1
                                } else if *val_kind == ValKind::Bool {
                                    2
                                } else if *val_kind == ValKind::Heap {
                                    3
                                } else {
                                    0
                                },
                                pairs,
                            ))
                        }
                    });
                    let Some(snap) = obj_snap else {
                        out.push_str("<freed>");
                        continue;
                    };
                    match snap {
                        Ok(s) => out.push_str(&s),
                        Err((kind, k1, items, extra, pairs)) => {
                            if !active.insert(id) {
                                out.push_str("<cycle>");
                                continue;
                            }
                            stack.push(Frame::Leave(id));
                            match kind {
                                0 => {
                                    out.push('[');
                                    stack.push(Frame::Text("]"));
                                    for i in (0..items.len()).rev() {
                                        let raw = items[i];
                                        match k1 {
                                            ValKind::Heap => stack.push(Frame::Value(raw, true)),
                                            ValKind::Float => stack.push(Frame::Owned(format!(
                                                "{}",
                                                f64::from_bits(raw as u64)
                                            ))),
                                            ValKind::Bool => stack.push(Frame::Text(if raw != 0 {
                                                "true"
                                            } else {
                                                "false"
                                            })),
                                            ValKind::Int => {
                                                stack.push(Frame::Owned(raw.to_string()))
                                            }
                                        }
                                        if i > 0 {
                                            stack.push(Frame::Text(", "));
                                        }
                                    }
                                }
                                1 => {
                                    if let Some(meta) = self.struct_meta(extra) {
                                        out.push_str(&meta.name);
                                        out.push_str(" { ");
                                        stack.push(Frame::Text(" }"));
                                        for i in (0..items.len()).rev() {
                                            let raw = items[i];
                                            let fk = meta
                                                .field_kinds
                                                .get(i)
                                                .copied()
                                                .unwrap_or(ValKind::Int);
                                            let fname = meta
                                                .field_names
                                                .get(i)
                                                .cloned()
                                                .unwrap_or_default();
                                            match fk {
                                                ValKind::Heap => {
                                                    stack.push(Frame::Value(raw, true))
                                                }
                                                ValKind::Float => stack.push(Frame::Owned(
                                                    format!("{}", f64::from_bits(raw as u64)),
                                                )),
                                                ValKind::Bool => {
                                                    stack.push(Frame::Text(if raw != 0 {
                                                        "true"
                                                    } else {
                                                        "false"
                                                    }))
                                                }
                                                ValKind::Int => {
                                                    stack.push(Frame::Owned(raw.to_string()))
                                                }
                                            }
                                            stack.push(Frame::Owned(format!("{fname}: ")));
                                            if i > 0 {
                                                stack.push(Frame::Text(", "));
                                            }
                                        }
                                    } else {
                                        out.push_str("<struct>");
                                    }
                                }
                                _ => {
                                    if pairs.is_empty() {
                                        out.push_str("{}");
                                        continue;
                                    }
                                    out.push('{');
                                    stack.push(Frame::Text("}"));
                                    let vk = match extra {
                                        1 => ValKind::Float,
                                        2 => ValKind::Bool,
                                        3 => ValKind::Heap,
                                        _ => ValKind::Int,
                                    };
                                    for i in (0..pairs.len()).rev() {
                                        let (k, v) = pairs[i];
                                        match vk {
                                            ValKind::Heap => stack.push(Frame::Value(v, true)),
                                            ValKind::Float => stack.push(Frame::Owned(format!(
                                                "{}",
                                                f64::from_bits(v as u64)
                                            ))),
                                            ValKind::Bool => stack.push(Frame::Text(if v != 0 {
                                                "true"
                                            } else {
                                                "false"
                                            })),
                                            ValKind::Int => stack.push(Frame::Owned(v.to_string())),
                                        }
                                        stack.push(Frame::Text(": "));
                                        match k1 {
                                            ValKind::Heap => stack.push(Frame::Value(k, true)),
                                            ValKind::Float => stack.push(Frame::Owned(format!(
                                                "{}",
                                                f64::from_bits(k as u64)
                                            ))),
                                            ValKind::Bool => stack.push(Frame::Text(if k != 0 {
                                                "true"
                                            } else {
                                                "false"
                                            })),
                                            ValKind::Int => stack.push(Frame::Owned(k.to_string())),
                                        }
                                        if i > 0 {
                                            stack.push(Frame::Text(", "));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// Iteratively decrement refcounts and free dead objects across shards
    /// using an explicit work stack. Only one shard mutex is held at a time,
    /// so cross-shard edges can never deadlock and deep chains never overflow
    /// the call stack.
    pub fn release(&self, root_id: i64) {
        if root_id <= 0 {
            return;
        }
        let mut stack = vec![root_id];
        while let Some(id) = stack.pop() {
            let Some((sidx, local_idx)) = decode_handle(id) else {
                continue;
            };
            let removed = {
                let mut shard = self.lock_shard(sidx);
                let should_remove = match shard.objects.get_mut(local_idx).and_then(|s| s.as_mut())
                {
                    Some(e) => {
                        e.refs -= 1;
                        e.refs <= 0
                    }
                    None => false,
                };
                if should_remove {
                    if let Some(entry) = shard.objects[local_idx].take() {
                        shard.live -= 1;
                        shard.free.push(local_idx);
                        Some(entry)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(entry) = removed {
                self.live_total.fetch_sub(1, Ordering::Relaxed);
                Store::release_mem(entry.tracked_bytes, &entry.alloc_contracts);
                self.push_children_owned(entry.obj, &mut stack);
            }
        }
    }

    fn push_children_owned(&self, obj: HeapObj, stack: &mut Vec<i64>) {
        match obj {
            HeapObj::Str(_) | HeapObj::Json(_) => {}
            HeapObj::Array { elem_kind, items } => {
                if elem_kind == ValKind::Heap {
                    for child in items {
                        if child > 0 {
                            stack.push(child);
                        }
                    }
                }
            }
            HeapObj::Struct { struct_id, fields } => {
                let metas = self.struct_metas.read().unwrap_or_else(|e| e.into_inner());
                if let Some(meta) = metas.get(struct_id) {
                    for (i, child) in fields.into_iter().enumerate() {
                        if meta.field_kinds.get(i) == Some(&ValKind::Heap) && child > 0 {
                            stack.push(child);
                        }
                    }
                }
            }
            HeapObj::Map {
                key_kind,
                val_kind,
                entries,
                ..
            } => {
                for (k, v) in entries.into_iter().flatten() {
                    if key_kind == ValKind::Heap && k > 0 {
                        stack.push(k);
                    }
                    if val_kind == ValKind::Heap && v > 0 {
                        stack.push(v);
                    }
                }
            }
        }
    }

    fn push_children_ref(metas: &[StructMeta], obj: &HeapObj, out: &mut Vec<i64>) {
        match obj {
            HeapObj::Str(_) | HeapObj::Json(_) => {}
            HeapObj::Array { elem_kind, items } => {
                if *elem_kind == ValKind::Heap {
                    for &child in items {
                        if child > 0 {
                            out.push(child);
                        }
                    }
                }
            }
            HeapObj::Struct { struct_id, fields } => {
                if let Some(meta) = metas.get(*struct_id) {
                    for (i, &child) in fields.iter().enumerate() {
                        if meta.field_kinds.get(i) == Some(&ValKind::Heap) && child > 0 {
                            out.push(child);
                        }
                    }
                }
            }
            HeapObj::Map {
                key_kind,
                val_kind,
                entries,
                ..
            } => {
                for (k, v) in entries.iter().flatten() {
                    if *key_kind == ValKind::Heap && *k > 0 {
                        out.push(*k);
                    }
                    if *val_kind == ValKind::Heap && *v > 0 {
                        out.push(*v);
                    }
                }
            }
        }
    }

    /// Reclaim unreachable reference cycles across ALL 16 shards (including
    /// cross-shard cycles). Acquires `in_progress` (waiting if an automatic
    /// scan is currently active), then locks all 16 shards in strict ascending
    /// order (`0..NUM_SHARDS`) so concurrent cycle collection is deadlock-free.
    pub fn collect_cycles(&self) -> i64 {
        if IN_GC_THREAD.with(|c| c.get()) {
            return 0;
        }
        while self
            .gc
            .in_progress
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            std::thread::yield_now();
        }
        IN_GC_THREAD.with(|c| c.set(true));
        let _guard = GcInProgressGuard(&self.gc.in_progress);
        self.collect_cycles_inner()
    }

    fn collect_cycles_inner(&self) -> i64 {
        let start = Instant::now();
        // Reset counter up front so allocations completed while/after this scan
        // count cleanly toward the next threshold.
        self.gc.allocs_since_gc.store(0, Ordering::Relaxed);

        // Lock order: scratch -> shards[0..NUM_SHARDS] -> struct_metas.
        let mut scratch = self.gc.scratch.lock().unwrap_or_else(|e| e.into_inner());
        let mut guards: Vec<MutexGuard<'_, SlabShard>> = Vec::with_capacity(NUM_SHARDS);
        for s in &self.shards {
            guards.push(s.lock().unwrap_or_else(|e| e.into_inner()));
        }
        let metas = self.struct_metas.read().unwrap_or_else(|e| e.into_inner());

        // 1. Copy refcounts into reusable per-shard `ext_refs`.
        let GcScratch {
            ext_refs,
            alive,
            live_coords,
            children,
            stack,
        } = &mut *scratch;
        ext_refs.resize_with(NUM_SHARDS, Vec::new);
        alive.resize_with(NUM_SHARDS, Vec::new);
        live_coords.clear();
        for (sidx, g) in guards.iter().enumerate() {
            let slen = g.objects.len();
            let er = &mut ext_refs[sidx];
            er.clear();
            er.resize(slen, 0);
            let al = &mut alive[sidx];
            al.clear();
            al.resize(slen, false);
            for (lidx, slot) in g.objects.iter().enumerate().skip(1) {
                if let Some(entry) = slot {
                    er[lidx] = entry.refs;
                    live_coords.push((sidx, lidx));
                }
            }
        }
        let examined = live_coords.len() as u64;
        if examined == 0 {
            Self::compact_shards(&mut guards, &mut scratch);
            drop(metas);
            drop(guards);
            drop(scratch);
            self.record_gc_cycle(0, 0, 0, start.elapsed().as_nanos() as u64);
            return 0;
        }

        // 2. Subtract all internal edges (including cross-shard edges).
        for &(sidx, lidx) in live_coords.iter() {
            if let Some(Some(entry)) = guards[sidx].objects.get(lidx) {
                children.clear();
                Self::push_children_ref(&metas, &entry.obj, children);
                for &c in children.iter() {
                    if let Some((cs, cl)) = decode_handle(c) {
                        if let Some(rc) = ext_refs[cs].get_mut(cl) {
                            *rc -= 1;
                        }
                    }
                }
            }
        }

        // 3. Seed work stack with externally rooted objects (`ext_refs > 0`).
        stack.clear();
        for &(sidx, lidx) in live_coords.iter() {
            if ext_refs[sidx][lidx] > 0 {
                alive[sidx][lidx] = true;
                stack.push((sidx, lidx));
            }
        }

        // 4. Iteratively mark everything reachable from external roots.
        while let Some((sidx, lidx)) = stack.pop() {
            if let Some(Some(entry)) = guards[sidx].objects.get(lidx) {
                children.clear();
                Self::push_children_ref(&metas, &entry.obj, children);
                for &c in children.iter() {
                    if let Some((cs, cl)) = decode_handle(c) {
                        if cl > 0
                            && cl < guards[cs].objects.len()
                            && !alive[cs][cl]
                            && guards[cs].objects[cl].is_some()
                        {
                            alive[cs][cl] = true;
                            stack.push((cs, cl));
                        }
                    }
                }
            }
        }

        // 5. Free every unmarked object and refund `@limit(memory)` bytes exactly once.
        let mut freed = 0i64;
        for &(sidx, lidx) in live_coords.iter() {
            if !alive[sidx][lidx] {
                if let Some(entry) = guards[sidx].objects[lidx].take() {
                    guards[sidx].live -= 1;
                    guards[sidx].free.push(lidx);
                    Store::release_mem(entry.tracked_bytes, &entry.alloc_contracts);
                    freed += 1;
                }
            }
        }
        if freed > 0 {
            self.live_total.fetch_sub(freed, Ordering::Relaxed);
        }
        Self::compact_shards(&mut guards, &mut scratch);
        // Snapshot exact post-collection live count while holding all 16 shard locks.
        let cur_live = examined.saturating_sub(freed as u64);
        drop(metas);
        drop(guards);
        drop(scratch);

        self.record_gc_cycle(
            examined,
            freed as u64,
            cur_live,
            start.elapsed().as_nanos() as u64,
        );
        freed
    }

    /// Trim trailing empty slots and shrink oversized slab/free vectors without
    /// renumbering any live handle, keeping future full-heap scans fast.
    fn compact_shards(guards: &mut [MutexGuard<'_, SlabShard>], scratch: &mut GcScratch) {
        for (sidx, g) in guards.iter_mut().enumerate() {
            let old_len = g.objects.len();
            while g.objects.len() > 1 && g.objects.last().is_some_and(Option::is_none) {
                g.objects.pop();
            }
            let new_len = g.objects.len();
            if new_len < old_len {
                g.free.retain(|&idx| idx < new_len);
                if g.objects.capacity() > 64 && new_len.saturating_mul(4) < g.objects.capacity() {
                    g.objects.shrink_to(new_len.max(16).saturating_mul(2));
                }
                if g.free.capacity() > 64 && g.free.len().saturating_mul(4) < g.free.capacity() {
                    let free_target = g.free.len().max(16).saturating_mul(2);
                    g.free.shrink_to(free_target);
                }
                let er = &mut scratch.ext_refs[sidx];
                if er.capacity() > 64 && new_len.saturating_mul(4) < er.capacity() {
                    er.truncate(new_len);
                    er.shrink_to(new_len.max(16).saturating_mul(2));
                }
                let al = &mut scratch.alive[sidx];
                if al.capacity() > 64 && new_len.saturating_mul(4) < al.capacity() {
                    al.truncate(new_len);
                    al.shrink_to(new_len.max(16).saturating_mul(2));
                }
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn total_slab_slots(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).objects.len())
            .sum()
    }

    fn record_gc_cycle(&self, examined: u64, freed: u64, cur_live: u64, pause_ns: u64) {
        self.gc.runs.fetch_add(1, Ordering::Relaxed);
        self.gc
            .examined_total
            .fetch_add(examined, Ordering::Relaxed);
        self.gc.freed_total.fetch_add(freed, Ordering::Relaxed);
        self.gc.last_examined.store(examined, Ordering::Relaxed);
        self.gc.last_freed.store(freed, Ordering::Relaxed);
        self.gc.last_pause_ns.store(pause_ns, Ordering::Relaxed);

        let min_t = self.gc.min_threshold.load(Ordering::Relaxed).max(1);
        let max_t = self.gc.max_threshold.load(Ordering::Relaxed).max(min_t);
        let prev_t = self.gc.threshold.load(Ordering::Relaxed).max(min_t);

        let next_t = if examined == 0 {
            min_t
        } else if cur_live < prev_t / 2 {
            // Heap shrank significantly: decay toward min_t even if freed == 0.
            (prev_t / 2).clamp(min_t, max_t)
        } else if freed.saturating_mul(4) >= examined {
            // Productive (>= 25% reclaimed): keep responsive.
            (cur_live / 2).clamp(min_t, max_t)
        } else if freed == 0 || freed.saturating_mul(20) < examined {
            // Unproductive (< 5% reclaimed): exponential backoff bounded by max_t.
            prev_t.saturating_mul(2).clamp(min_t, max_t)
        } else {
            // Moderate reclaim (5%..25%): gentle 1.25x growth.
            prev_t.saturating_add(prev_t / 4).clamp(min_t, max_t)
        };
        self.gc.threshold.store(next_t, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ContractFrame;
    use std::sync::Arc;

    #[test]
    fn handle_encoding_preserves_zero_and_round_trips() {
        assert_eq!(decode_handle(0), None);
        assert_eq!(decode_handle(-5), None);
        for s in 0..NUM_SHARDS {
            for idx in [1usize, 2, 42, 100_000] {
                let h = encode_handle(s, idx);
                assert!(h > 0);
                assert_eq!(decode_handle(h), Some((s, idx)));
            }
        }
    }

    #[test]
    fn cross_shard_iterative_release_100k_chain_reaches_zero() {
        let store = ShardedStore::new();
        store.register_struct(0, "Node".to_string(), 2);
        store.register_struct_field(0, 0, "val".to_string(), ValKind::Int);
        store.register_struct_field(0, 1, "next".to_string(), ValKind::Heap);

        let depth = 100_000;
        let mut cur = 0i64;
        for i in 0..depth {
            cur = store.insert_in_shard(
                i % NUM_SHARDS,
                HeapObj::Struct {
                    struct_id: 0,
                    fields: vec![i as i64, cur],
                },
                Vec::new(),
            );
        }
        assert_eq!(store.live_count(), depth as i64);
        store.release(cur);
        assert_eq!(store.live_count(), 0);
    }

    #[test]
    fn cross_shard_collect_cycles_and_memory_refund_are_exact() {
        let store = ShardedStore::new();
        store.register_struct(0, "Node".to_string(), 1);
        store.register_struct_field(0, 0, "next".to_string(), ValKind::Heap);

        let contract = Arc::new(Mutex::new(ContractFrame {
            func_name: "shard_mem".to_string(),
            max_memory: Some(1_000_000),
            mem_used: 0,
            max_steps: None,
            steps_remaining: None,
        }));

        // Build a 3-node cycle across shards 1 -> 7 -> 13 -> 1.
        let a = store.insert_in_shard(
            1,
            HeapObj::Struct {
                struct_id: 0,
                fields: vec![0],
            },
            vec![Arc::clone(&contract)],
        );
        let b = store.insert_in_shard(
            7,
            HeapObj::Struct {
                struct_id: 0,
                fields: vec![a],
            },
            vec![Arc::clone(&contract)],
        );
        let c = store.insert_in_shard(
            13,
            HeapObj::Struct {
                struct_id: 0,
                fields: vec![b],
            },
            vec![Arc::clone(&contract)],
        );
        // Close cycle: a.next = c.
        {
            let (sa, la) = decode_handle(a).unwrap();
            let mut g = store.lock_shard(sa);
            if let Some(Some(entry)) = g.objects.get_mut(la) {
                if let HeapObj::Struct { fields, .. } = &mut entry.obj {
                    fields[0] = c;
                }
            }
        }
        // Keep one external ref on none of them (each has only its cycle edge).
        store.retain(a);
        store.retain(b);
        store.retain(c);
        store.release(a);
        store.release(b);
        store.release(c);

        assert_eq!(store.live_count(), 3);
        assert!(contract.lock().unwrap().mem_used > 0);
        assert_eq!(store.collect_cycles(), 3);
        assert_eq!(store.live_count(), 0);
        assert_eq!(contract.lock().unwrap().mem_used, 0);
    }

    #[test]
    fn multithreaded_sharded_alloc_retain_release_zero_leaks() {
        let threads = 8;
        let ops_per_thread = 20_000;

        // Baseline: single global Mutex<Store>
        let single = Arc::new(Mutex::new(Store::new()));
        let t0 = std::time::Instant::now();
        let mut h_single = Vec::new();
        for t in 0..threads {
            let s = Arc::clone(&single);
            h_single.push(std::thread::spawn(move || {
                for i in 0..ops_per_thread {
                    let msg = format!("t{t}-{i}");
                    let h = s.lock().unwrap().insert(HeapObj::Str(msg));
                    s.lock().unwrap().retain(h);
                    s.lock().unwrap().release(h);
                    s.lock().unwrap().release(h);
                }
            }));
        }
        for h in h_single {
            h.join().unwrap();
        }
        let single_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(single.lock().unwrap().live_count(), 0);

        // Sharded: 16-shard ShardedStore
        let store = Arc::new(ShardedStore::new());
        let t1 = std::time::Instant::now();
        let mut handles = Vec::new();
        for t in 0..threads {
            let s = Arc::clone(&store);
            handles.push(std::thread::spawn(move || {
                for i in 0..ops_per_thread {
                    let h = s.insert_with_contracts(HeapObj::Str(format!("t{t}-{i}")), Vec::new());
                    s.retain(h);
                    s.release(h);
                    s.release(h);
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let sharded_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(store.live_count(), 0);
        println!(
            "Contention ({threads} threads x {ops_per_thread} alloc/retain/release): single Mutex<Store> = {single_ms:.2} ms | ShardedStore ({NUM_SHARDS} shards) = {sharded_ms:.2} ms ({:.2}x)",
            single_ms / sharded_ms.max(0.001)
        );
    }

    #[test]
    fn getter_retain_same_ascending_and_reverse_shards_no_uaf() {
        use std::sync::Barrier;

        let store = Arc::new(ShardedStore::new());
        store.register_struct(0, "Box".to_string(), 1);
        store.register_struct_field(0, 0, "val".to_string(), ValKind::Heap);

        // Cover all three shard-ordering cases relative to parent shard 7:
        // same (7), ascending (13 > 7), reverse (1 < 7).
        for child_shard in [7usize, 13, 1] {
            let init_child =
                store.insert_in_shard(child_shard, HeapObj::Str("v0".to_string()), Vec::new());
            let parent = store.insert_in_shard(
                7,
                HeapObj::Struct {
                    struct_id: 0,
                    fields: vec![init_child],
                },
                Vec::new(),
            );

            let readers = 4;
            let iters = 5_000;
            let barrier = Arc::new(Barrier::new(readers + 1));
            let mut handles = Vec::new();

            for _ in 0..readers {
                let s = Arc::clone(&store);
                let b = Arc::clone(&barrier);
                handles.push(std::thread::spawn(move || {
                    b.wait();
                    for _ in 0..iters {
                        let got = s
                            .get_and_retain::<()>(parent, true, |e| match &e.obj {
                                HeapObj::Struct { fields, .. } => Ok(fields[0]),
                                _ => Err(()),
                            })
                            .and_then(Result::ok)
                            .expect("parent live");
                        assert!(got > 0, "expected live child handle");
                        let text = s.get_str(got).expect("retained child must not be freed");
                        assert!(text.starts_with('v'), "unexpected child content: {text}");
                        s.release(got);
                    }
                }));
            }

            {
                let s = Arc::clone(&store);
                let b = Arc::clone(&barrier);
                handles.push(std::thread::spawn(move || {
                    b.wait();
                    for i in 1..=iters {
                        let new_child = s.insert_in_shard(
                            child_shard,
                            HeapObj::Str(format!("v{i}")),
                            Vec::new(),
                        );
                        let old = s
                            .with_entry_mut(parent, |e| {
                                if let HeapObj::Struct { fields, .. } = &mut e.obj {
                                    let prev = fields[0];
                                    fields[0] = new_child;
                                    prev
                                } else {
                                    0
                                }
                            })
                            .unwrap_or(0);
                        s.release(old);
                    }
                }));
            }

            for h in handles {
                h.join().unwrap();
            }
            store.release(parent);
            assert_eq!(store.live_count(), 0, "leak for child_shard={child_shard}");
        }
    }

    #[test]
    fn map_growth_charges_and_refunds_memory_contract() {
        let store = ShardedStore::new();
        let contract = Arc::new(Mutex::new(ContractFrame {
            func_name: "map_mem".to_string(),
            max_memory: Some(1_000_000),
            mem_used: 0,
            max_steps: None,
            steps_remaining: None,
        }));

        let map_h = store.insert_in_shard(
            3,
            HeapObj::Map {
                key_kind: ValKind::Int,
                val_kind: ValKind::Int,
                entries: Vec::new(),
                index: std::collections::HashMap::new(),
                live: 0,
            },
            vec![Arc::clone(&contract)],
        );
        let initial_bytes = contract.lock().unwrap().mem_used;
        assert!(initial_bytes > 0);

        for i in 0..200i64 {
            store.map_set_inner(map_h, i, i * 10, false, false);
        }
        let grown_bytes = contract.lock().unwrap().mem_used;
        assert!(
            grown_bytes > initial_bytes,
            "expected map growth to charge extra memory: initial={initial_bytes}, grown={grown_bytes}"
        );

        // Overwriting an existing key must NOT charge extra capacity.
        store.map_set_inner(map_h, 42, 999, false, false);
        assert_eq!(contract.lock().unwrap().mem_used, grown_bytes);

        store.release(map_h);
        assert_eq!(store.live_count(), 0);
        assert_eq!(
            contract.lock().unwrap().mem_used,
            0,
            "expected exact full refund on release"
        );
    }

    #[test]
    fn concurrent_struct_array_map_getters_mutations_and_collect_cycles() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Barrier;

        let store = Arc::new(ShardedStore::new());
        store.register_struct(0, "Holder".to_string(), 1);
        store.register_struct_field(0, 0, "item".to_string(), ValKind::Heap);

        let s0 = store.insert_in_shard(0, HeapObj::Str("s0".to_string()), Vec::new());
        let st_h = store.insert_in_shard(
            12,
            HeapObj::Struct {
                struct_id: 0,
                fields: vec![s0],
            },
            Vec::new(),
        );
        let a0 = store.insert_in_shard(2, HeapObj::Str("a0".to_string()), Vec::new());
        let arr_h = store.insert_in_shard(
            10,
            HeapObj::Array {
                elem_kind: ValKind::Heap,
                items: vec![a0],
            },
            Vec::new(),
        );
        let m0 = store.insert_in_shard(1, HeapObj::Str("m0".to_string()), Vec::new());
        let map_h = store.insert_in_shard(
            14,
            HeapObj::Map {
                key_kind: ValKind::Int,
                val_kind: ValKind::Heap,
                entries: Vec::new(),
                index: std::collections::HashMap::new(),
                live: 0,
            },
            Vec::new(),
        );
        store.map_set_inner(map_h, 7, m0, false, true);

        let stop = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(Barrier::new(8));
        let mut threads = Vec::new();

        // 2 struct reader/writer pairs
        for tid in 0..2 {
            let s = Arc::clone(&store);
            let b = Arc::clone(&barrier);
            threads.push(std::thread::spawn(move || {
                b.wait();
                for i in 0..2_000 {
                    if tid == 0 {
                        let got = s
                            .get_and_retain::<()>(st_h, true, |e| match &e.obj {
                                HeapObj::Struct { fields, .. } => Ok(fields[0]),
                                _ => Err(()),
                            })
                            .and_then(Result::ok)
                            .unwrap();
                        assert!(s.get_str(got).is_some());
                        s.release(got);
                    } else {
                        let nv = s.insert_in_shard(
                            i % NUM_SHARDS,
                            HeapObj::Str(format!("s{i}")),
                            Vec::new(),
                        );
                        let old = s
                            .with_entry_mut(st_h, |e| match &mut e.obj {
                                HeapObj::Struct { fields, .. } => {
                                    let p = fields[0];
                                    fields[0] = nv;
                                    p
                                }
                                _ => 0,
                            })
                            .unwrap_or(0);
                        s.release(old);
                    }
                }
            }));
        }

        // 2 array reader/writer pairs
        for tid in 0..2 {
            let s = Arc::clone(&store);
            let b = Arc::clone(&barrier);
            threads.push(std::thread::spawn(move || {
                b.wait();
                for i in 0..2_000 {
                    if tid == 0 {
                        let got = s
                            .get_and_retain::<()>(arr_h, true, |e| match &e.obj {
                                HeapObj::Array { items, .. } => Ok(items[0]),
                                _ => Err(()),
                            })
                            .and_then(Result::ok)
                            .unwrap();
                        assert!(s.get_str(got).is_some());
                        s.release(got);
                    } else {
                        let nv = s.insert_in_shard(
                            i % NUM_SHARDS,
                            HeapObj::Str(format!("a{i}")),
                            Vec::new(),
                        );
                        let old = s
                            .with_entry_mut(arr_h, |e| match &mut e.obj {
                                HeapObj::Array { items, .. } => {
                                    let p = items[0];
                                    items[0] = nv;
                                    p
                                }
                                _ => 0,
                            })
                            .unwrap_or(0);
                        s.release(old);
                    }
                }
            }));
        }

        // 2 map reader/writer pairs
        for tid in 0..2 {
            let s = Arc::clone(&store);
            let b = Arc::clone(&barrier);
            let key = crate::MapKey::Int(7);
            threads.push(std::thread::spawn(move || {
                b.wait();
                for i in 0..2_000 {
                    if tid == 0 {
                        let got = s
                            .get_and_retain::<()>(map_h, true, |e| match &e.obj {
                                HeapObj::Map { entries, index, .. } => index
                                    .get(&key)
                                    .and_then(|&pos| entries[pos].map(|p| p.1))
                                    .ok_or(()),
                                _ => Err(()),
                            })
                            .and_then(Result::ok)
                            .unwrap();
                        assert!(s.get_str(got).is_some());
                        s.release(got);
                    } else {
                        let nv = s.insert_in_shard(
                            i % NUM_SHARDS,
                            HeapObj::Str(format!("m{i}")),
                            Vec::new(),
                        );
                        s.map_set_inner(map_h, 7, nv, false, true);
                    }
                }
            }));
        }

        // 1 thread creating real cross-shard unreachable cycles
        {
            let s = Arc::clone(&store);
            let b = Arc::clone(&barrier);
            threads.push(std::thread::spawn(move || {
                b.wait();
                for i in 0..500 {
                    let a = s.insert_in_shard(
                        i % NUM_SHARDS,
                        HeapObj::Struct {
                            struct_id: 0,
                            fields: vec![0],
                        },
                        Vec::new(),
                    );
                    let c = s.insert_in_shard(
                        (i + 5) % NUM_SHARDS,
                        HeapObj::Struct {
                            struct_id: 0,
                            fields: vec![a],
                        },
                        Vec::new(),
                    );
                    s.retain(c);
                    s.with_entry_mut(a, |e| {
                        if let HeapObj::Struct { fields, .. } = &mut e.obj {
                            fields[0] = c;
                        }
                    });
                    s.release(c);
                }
            }));
        }

        // 1 collector thread calling collect_cycles() concurrently
        {
            let s = Arc::clone(&store);
            let b = Arc::clone(&barrier);
            let stop_c = Arc::clone(&stop);
            threads.push(std::thread::spawn(move || {
                b.wait();
                while !stop_c.load(Ordering::Relaxed) {
                    let _ = s.collect_cycles();
                    std::thread::yield_now();
                }
            }));
        }

        for t in threads.drain(..7) {
            t.join().unwrap();
        }
        stop.store(true, Ordering::Relaxed);
        threads.pop().unwrap().join().unwrap();

        store.release(st_h);
        store.release(arr_h);
        store.release(map_h);
        let _ = store.collect_cycles();
        assert_eq!(store.live_count(), 0);
    }

    #[test]
    fn auto_gc_reclaims_struct_array_map_and_cross_shard_cycles() {
        let store = ShardedStore::new();
        store.register_struct(0, "Node".to_string(), 1);
        store.register_struct_field(0, 0, "next".to_string(), ValKind::Heap);
        store.configure_auto_gc(true, 16, 1024);

        // 1. Struct self-cycles across shards
        for i in 0..40usize {
            let a = store.insert_in_shard(
                i % NUM_SHARDS,
                HeapObj::Struct {
                    struct_id: 0,
                    fields: vec![0],
                },
                Vec::new(),
            );
            let b = store.insert_in_shard(
                (i + 7) % NUM_SHARDS,
                HeapObj::Struct {
                    struct_id: 0,
                    fields: vec![a],
                },
                Vec::new(),
            );
            store.retain(b);
            store.with_entry_mut(a, |e| {
                if let HeapObj::Struct { fields, .. } = &mut e.obj {
                    fields[0] = b;
                }
            });
            store.release(b);
        }

        // 2. Array self-cycles
        for i in 0..20usize {
            let arr = store.insert_in_shard(
                i % NUM_SHARDS,
                HeapObj::Array {
                    elem_kind: ValKind::Heap,
                    items: Vec::new(),
                },
                Vec::new(),
            );
            store.retain(arr);
            store.with_entry_mut(arr, |e| {
                if let HeapObj::Array { items, .. } = &mut e.obj {
                    items.push(arr);
                }
            });
            store.release(arr);
        }

        // 3. Map self-cycles
        for i in 0..20usize {
            let m = store.insert_in_shard(
                i % NUM_SHARDS,
                HeapObj::Map {
                    key_kind: ValKind::Int,
                    val_kind: ValKind::Heap,
                    entries: Vec::new(),
                    index: std::collections::HashMap::new(),
                    live: 0,
                },
                Vec::new(),
            );
            store.retain(m);
            store.map_set_inner(m, 1, m, false, true);
            store.release(m);
        }

        let tel = store.gc_telemetry();
        assert!(tel.runs > 0, "expected auto GC to run, tel={tel:?}");
        assert!(
            tel.freed_total > 0,
            "expected auto GC to reclaim cycles, tel={tel:?}"
        );
        // Any remaining cycle created after the last threshold trigger is freed by manual collect.
        let _ = store.collect_cycles();
        assert_eq!(store.live_count(), 0);
    }

    #[test]
    fn auto_gc_disabled_preserves_manual_only_behavior() {
        let store = ShardedStore::new();
        store.register_struct(0, "Node".to_string(), 1);
        store.register_struct_field(0, 0, "next".to_string(), ValKind::Heap);
        store.configure_auto_gc(false, 8, 64);

        for _ in 0..50 {
            let n = store.insert_in_shard(
                0,
                HeapObj::Struct {
                    struct_id: 0,
                    fields: vec![0],
                },
                Vec::new(),
            );
            store.retain(n);
            store.with_entry_mut(n, |e| {
                if let HeapObj::Struct { fields, .. } = &mut e.obj {
                    fields[0] = n;
                }
            });
            store.release(n);
        }
        assert_eq!(store.gc_telemetry().runs, 0);
        assert_eq!(store.live_count(), 50);
        assert_eq!(store.collect_cycles(), 50);
        assert_eq!(store.live_count(), 0);
    }

    #[test]
    fn auto_gc_ignores_pure_string_and_json_allocations() {
        let store = ShardedStore::new();
        store.configure_auto_gc(true, 8, 64);

        for i in 0..200 {
            let s =
                store.insert_in_shard(i % NUM_SHARDS, HeapObj::Str(format!("str-{i}")), Vec::new());
            let j = store.insert_in_shard(
                i % NUM_SHARDS,
                HeapObj::Json(serde_json::json!({ "i": i })),
                Vec::new(),
            );
            store.release(s);
            store.release(j);
        }
        let tel = store.gc_telemetry();
        assert_eq!(
            tel.runs, 0,
            "strings/json must not trigger cycle GC: {tel:?}"
        );
        assert_eq!(tel.allocs_since_gc, 0);
        assert_eq!(store.live_count(), 0);
    }

    #[test]
    fn auto_gc_adaptive_threshold_backoff_and_reachable_preservation() {
        let store = ShardedStore::new();
        store.register_struct(0, "Node".to_string(), 1);
        store.register_struct_field(0, 0, "next".to_string(), ValKind::Heap);
        store.configure_auto_gc(true, 8, 64);

        // Keep 32 live rooted objects so scans are unproductive (freed = 0).
        let mut roots = Vec::new();
        for i in 0..32usize {
            let h = store.insert_in_shard(
                i % NUM_SHARDS,
                HeapObj::Struct {
                    struct_id: 0,
                    fields: vec![0],
                },
                Vec::new(),
            );
            roots.push(h);
        }

        let tel_after = store.gc_telemetry();
        assert!(tel_after.runs >= 1, "expected at least one scan");
        assert!(
            tel_after.threshold > 8,
            "expected backoff to increase threshold: {tel_after:?}"
        );
        assert!(tel_after.threshold <= 64, "threshold exceeded max");
        assert_eq!(store.live_count(), 32, "no reachable object may be freed");

        // Release all roots and trigger empty scan -> threshold decays back to min_threshold.
        for r in roots {
            store.release(r);
        }
        assert_eq!(store.collect_cycles(), 0);
        assert_eq!(store.gc_telemetry().threshold, 8);
        assert_eq!(store.live_count(), 0);
    }

    #[test]
    fn auto_gc_single_flight_prevents_concurrent_redundant_scans() {
        let store = Arc::new(ShardedStore::new());
        store.configure_auto_gc(true, 8, 128);

        // Simulate an active collection in progress on another thread.
        store.gc.in_progress.store(true, Ordering::Release);
        store.try_auto_collect();
        let tel = store.gc_telemetry();
        assert_eq!(tel.runs, 0);
        assert_eq!(tel.skipped_single_flight, 1);

        // Reset and confirm guard clears properly and collection works again.
        store.gc.in_progress.store(false, Ordering::Release);
        let _ = store.collect_cycles();
        assert!(!store.gc.in_progress.load(Ordering::Acquire));
        assert_eq!(store.gc_telemetry().runs, 1);
    }

    #[test]
    fn auto_gc_benchmark_and_multithreaded_cycles() {
        use std::sync::Barrier;

        let threads = 4usize;
        let iters = 2_000usize;

        for enabled in [false, true] {
            let store = Arc::new(ShardedStore::new());
            store.register_struct(0, "Node".to_string(), 1);
            store.register_struct_field(0, 0, "next".to_string(), ValKind::Heap);
            store.configure_auto_gc(enabled, 1024, 65_536);

            let barrier = Arc::new(Barrier::new(threads));
            let t0 = Instant::now();
            let mut handles = Vec::new();
            for tid in 0..threads {
                let s = Arc::clone(&store);
                let b = Arc::clone(&barrier);
                handles.push(std::thread::spawn(move || {
                    b.wait();
                    for i in 0..iters {
                        let a = s.insert_in_shard(
                            (tid + i) % NUM_SHARDS,
                            HeapObj::Struct {
                                struct_id: 0,
                                fields: vec![0],
                            },
                            Vec::new(),
                        );
                        let c = s.insert_in_shard(
                            (tid + i + 5) % NUM_SHARDS,
                            HeapObj::Struct {
                                struct_id: 0,
                                fields: vec![a],
                            },
                            Vec::new(),
                        );
                        s.retain(c);
                        s.with_entry_mut(a, |e| {
                            if let HeapObj::Struct { fields, .. } = &mut e.obj {
                                fields[0] = c;
                            }
                        });
                        s.release(c);
                    }
                }));
            }
            for h in handles {
                h.join().unwrap();
            }
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let live_before_manual = store.live_count();
            let tel = store.gc_telemetry();
            let remaining = store.collect_cycles();
            assert_eq!(store.live_count(), 0);
            println!(
                "AutoGC={enabled}: elapsed={elapsed_ms:.2}ms live_before_final={live_before_manual} runs={} freed_auto={} skipped={} last_pause_us={:.1} threshold={} remaining_freed={remaining}",
                tel.runs,
                tel.freed_total,
                tel.skipped_single_flight,
                tel.last_pause_ns as f64 / 1000.0,
                tel.threshold
            );
            if !enabled {
                assert_eq!(tel.runs, 0);
                assert_eq!(live_before_manual, (threads * iters * 2) as i64);
            } else {
                assert!(tel.runs > 0);
                assert!(live_before_manual < (threads * iters * 2) as i64);
            }
        }
    }

    #[test]
    fn auto_gc_short_lived_threads_flush_tls_batches_on_exit() {
        let store = Arc::new(ShardedStore::new());
        store.register_struct(0, "Node".to_string(), 1);
        store.register_struct_field(0, 0, "next".to_string(), ValKind::Heap);
        // threshold=512 > 256 so TLS batch size is GC_ALLOC_BATCH (64).
        store.configure_auto_gc(true, 512, 8_192);

        // 40 short-lived threads x 20 self-cyclic structs (< 64 each) = 800 allocations.
        // Without TLS Drop flush, global allocs_since_gc would remain 0 forever!
        for t in 0..40usize {
            let s = Arc::clone(&store);
            std::thread::spawn(move || {
                for i in 0..20usize {
                    let n = s.insert_in_shard(
                        (t + i) % NUM_SHARDS,
                        HeapObj::Struct {
                            struct_id: 0,
                            fields: vec![0],
                        },
                        Vec::new(),
                    );
                    s.retain(n);
                    s.with_entry_mut(n, |e| {
                        if let HeapObj::Struct { fields, .. } = &mut e.obj {
                            fields[0] = n;
                        }
                    });
                    s.release(n);
                }
            })
            .join()
            .unwrap();
        }

        let tel_before = store.gc_telemetry();
        assert_eq!(
            tel_before.allocs_since_gc, 800,
            "expected all 40 short-lived threads to flush their 20-alloc TLS batches: {tel_before:?}"
        );

        // Next batch flush (64 allocs on a single thread) sees total >= 512 and triggers auto-GC.
        for i in 0..64usize {
            let h = store.insert_in_shard(
                i % NUM_SHARDS,
                HeapObj::Struct {
                    struct_id: 0,
                    fields: vec![0],
                },
                Vec::new(),
            );
            store.release(h);
        }
        let tel_after = store.gc_telemetry();
        assert!(
            tel_after.runs >= 1,
            "expected auto-GC to trigger from flushed short-lived-thread allocations: {tel_after:?}"
        );
        assert!(
            tel_after.freed_total >= 800,
            "expected flushed unreachable cycles to be reclaimed: {tel_after:?}"
        );
        assert_eq!(store.live_count(), 0);
    }

    #[test]
    fn auto_gc_threshold_decays_after_normal_releases_even_when_freed_zero() {
        let store = ShardedStore::new();
        store.register_struct(0, "Node".to_string(), 1);
        store.register_struct_field(0, 0, "next".to_string(), ValKind::Heap);
        store.configure_auto_gc(true, 64, 4_096);

        // Keep 1,024 live rooted objects so unproductive scans back threshold way up.
        let mut roots = Vec::with_capacity(1_024);
        for i in 0..1_024usize {
            roots.push(store.insert_in_shard(
                i % NUM_SHARDS,
                HeapObj::Struct {
                    struct_id: 0,
                    fields: vec![0],
                },
                Vec::new(),
            ));
        }
        // Trigger two unproductive scans (freed = 0) to back threshold up.
        assert_eq!(store.collect_cycles(), 0);
        assert_eq!(store.collect_cycles(), 0);
        let backed_off = store.gc_telemetry().threshold;
        assert!(
            backed_off > 64,
            "expected threshold to back off above min (64), got {backed_off}"
        );

        // Release almost everything normally (not via GC), leaving only 10 rooted objects.
        for r in roots.drain(10..) {
            store.release(r);
        }
        assert_eq!(store.live_count(), 10);

        // Collection frees 0 objects, yet cur_live (10) < prev_t / 2 -> MUST decay!
        assert_eq!(store.collect_cycles(), 0);
        let decayed = store.gc_telemetry().threshold;
        assert!(
            decayed < backed_off,
            "expected threshold decay when heap shrank (freed=0): backed_off={backed_off}, decayed={decayed}"
        );
        assert!(decayed >= 64, "threshold must not drop below min_threshold");

        for r in roots {
            store.release(r);
        }
        assert_eq!(store.live_count(), 0);
    }

    #[test]
    fn slab_compaction_trims_trailing_empty_slots_after_spike() {
        let store = ShardedStore::new();
        let mut handles = Vec::with_capacity(10_000);
        for i in 0..10_000usize {
            handles.push(store.insert_in_shard(
                i % NUM_SHARDS,
                HeapObj::Str(format!("s-{i}")),
                Vec::new(),
            ));
        }
        let peak_slots = store.total_slab_slots();
        assert!(peak_slots >= 10_000);
        for h in handles {
            store.release(h);
        }
        assert_eq!(store.live_count(), 0);
        assert_eq!(store.collect_cycles(), 0);
        let after_slots = store.total_slab_slots();
        assert_eq!(
            after_slots, NUM_SHARDS,
            "expected all 16 shards trimmed back to reserved slot 0 only, got {after_slots}"
        );
    }

    #[test]
    #[ignore]
    fn bench_auto_gc_suite() {
        use std::sync::Barrier;

        fn peak_rss_kb() -> Option<u64> {
            #[cfg(target_os = "linux")]
            {
                let status = std::fs::read_to_string("/proc/self/status").ok()?;
                for line in status.lines() {
                    if let Some(rest) = line.strip_prefix("VmHWM:") {
                        return rest.split_whitespace().next()?.parse::<u64>().ok();
                    }
                }
                None
            }
            #[cfg(not(target_os = "linux"))]
            {
                // Cross-platform peak working set reporting lives in CLI shim (`KRELL_REPORT_PEAK_MEM`).
                None
            }
        }

        fn stats(samples: &[f64]) -> (f64, f64, f64, f64) {
            let mut sorted = samples.to_vec();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let n = sorted.len() as f64;
            let median = if sorted.len() % 2 == 1 {
                sorted[sorted.len() / 2]
            } else {
                (sorted[sorted.len() / 2 - 1] + sorted[sorted.len() / 2]) / 2.0
            };
            let min = sorted[0];
            let max = sorted[sorted.len() - 1];
            let mean = sorted.iter().sum::<f64>() / n;
            let var = sorted.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>() / n;
            (median, min, max, var.sqrt())
        }

        let runs_per_mode = 5usize;
        for workload in [
            "acyclic_50k",
            "live_rooted_50k",
            "cyclic_25k_pairs",
            "mt_mixed_8t",
        ] {
            let mut off_ms = Vec::with_capacity(runs_per_mode);
            let mut on_ms = Vec::with_capacity(runs_per_mode);
            let mut last_on_tel = GcTelemetry::default();
            let mut last_on_live = 0i64;

            // 1 warmup (off, on) + 5 alternating measured pairs.
            for iter in 0..(runs_per_mode + 1) {
                for enabled in [false, true] {
                    let store = Arc::new(ShardedStore::new());
                    store.register_struct(0, "Node".to_string(), 1);
                    store.register_struct_field(0, 0, "next".to_string(), ValKind::Heap);
                    store.configure_auto_gc(enabled, 4_096, 1_048_576);

                    let t0 = Instant::now();
                    match workload {
                        "acyclic_50k" => {
                            for i in 0..50_000usize {
                                let h = store.insert_in_shard(
                                    i % NUM_SHARDS,
                                    HeapObj::Struct {
                                        struct_id: 0,
                                        fields: vec![0],
                                    },
                                    Vec::new(),
                                );
                                store.release(h);
                            }
                        }
                        "live_rooted_50k" => {
                            let mut roots = Vec::with_capacity(50_000);
                            for i in 0..50_000usize {
                                roots.push(store.insert_in_shard(
                                    i % NUM_SHARDS,
                                    HeapObj::Struct {
                                        struct_id: 0,
                                        fields: vec![0],
                                    },
                                    Vec::new(),
                                ));
                            }
                            for i in 0..50_000usize {
                                let h = store.insert_in_shard(
                                    i % NUM_SHARDS,
                                    HeapObj::Struct {
                                        struct_id: 0,
                                        fields: vec![0],
                                    },
                                    Vec::new(),
                                );
                                store.release(h);
                            }
                            for r in roots {
                                store.release(r);
                            }
                        }
                        "cyclic_25k_pairs" => {
                            for i in 0..25_000usize {
                                let a = store.insert_in_shard(
                                    i % NUM_SHARDS,
                                    HeapObj::Struct {
                                        struct_id: 0,
                                        fields: vec![0],
                                    },
                                    Vec::new(),
                                );
                                let b = store.insert_in_shard(
                                    (i + 7) % NUM_SHARDS,
                                    HeapObj::Struct {
                                        struct_id: 0,
                                        fields: vec![a],
                                    },
                                    Vec::new(),
                                );
                                store.retain(b);
                                store.with_entry_mut(a, |e| {
                                    if let HeapObj::Struct { fields, .. } = &mut e.obj {
                                        fields[0] = b;
                                    }
                                });
                                store.release(b);
                            }
                        }
                        _ => {
                            let barrier = Arc::new(Barrier::new(8));
                            let mut handles = Vec::new();
                            for tid in 0..8usize {
                                let s = Arc::clone(&store);
                                let b = Arc::clone(&barrier);
                                handles.push(std::thread::spawn(move || {
                                    b.wait();
                                    if tid < 4 {
                                        for i in 0..2_500usize {
                                            let a = s.insert_in_shard(
                                                (tid + i) % NUM_SHARDS,
                                                HeapObj::Struct {
                                                    struct_id: 0,
                                                    fields: vec![0],
                                                },
                                                Vec::new(),
                                            );
                                            let c = s.insert_in_shard(
                                                (tid + i + 5) % NUM_SHARDS,
                                                HeapObj::Struct {
                                                    struct_id: 0,
                                                    fields: vec![a],
                                                },
                                                Vec::new(),
                                            );
                                            s.retain(c);
                                            s.with_entry_mut(a, |e| {
                                                if let HeapObj::Struct { fields, .. } = &mut e.obj {
                                                    fields[0] = c;
                                                }
                                            });
                                            s.release(c);
                                        }
                                    } else {
                                        for i in 0..2_500usize {
                                            let h = s.insert_in_shard(
                                                (tid + i) % NUM_SHARDS,
                                                HeapObj::Struct {
                                                    struct_id: 0,
                                                    fields: vec![0],
                                                },
                                                Vec::new(),
                                            );
                                            s.release(h);
                                        }
                                    }
                                }));
                            }
                            for h in handles {
                                h.join().unwrap();
                            }
                        }
                    }
                    let ms = t0.elapsed().as_secs_f64() * 1000.0;
                    let live_before = store.live_count();
                    let tel = store.gc_telemetry();
                    let _ = store.collect_cycles();
                    assert_eq!(store.live_count(), 0);
                    if iter > 0 {
                        if enabled {
                            on_ms.push(ms);
                            last_on_tel = tel;
                            last_on_live = live_before;
                        } else {
                            off_ms.push(ms);
                        }
                    }
                }
            }
            let (off_med, off_min, off_max, off_sd) = stats(&off_ms);
            let (on_med, on_min, on_max, on_sd) = stats(&on_ms);
            let rss = peak_rss_kb()
                .map(|kb| format!("{:.1}MB", kb as f64 / 1024.0))
                .unwrap_or_else(|| "n/a".to_string());
            println!(
                "[{workload}] OFF: med={off_med:.2}ms min={off_min:.2} max={off_max:.2} sd={off_sd:.2} | ON: med={on_med:.2}ms min={on_min:.2} max={on_max:.2} sd={on_sd:.2} runs={} freed={} live_before={last_on_live} last_pause_us={:.1} threshold={} peak_rss={rss}",
                last_on_tel.runs,
                last_on_tel.freed_total,
                last_on_tel.last_pause_ns as f64 / 1000.0,
                last_on_tel.threshold
            );
        }
    }
}
