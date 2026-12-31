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

use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, RwLock};

use crate::{estimate_obj_bytes, Entry, HeapObj, SharedContract, Store, StructMeta, ValKind};

pub const NUM_SHARDS: usize = 16;
const SHARD_SHIFT: usize = 4;
const SHARD_MASK: usize = NUM_SHARDS - 1;

static NEXT_THREAD_SHARD: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static THREAD_SHARD: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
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
        let mut shard = self.lock_shard(sidx);
        shard.live += 1;
        self.live_total.fetch_add(1, Ordering::Relaxed);
        if let Some(local_idx) = shard.free.pop() {
            if let Some(slot) = shard.objects.get_mut(local_idx) {
                *slot = Some(entry);
                return encode_handle(sidx, local_idx);
            }
        }
        let local_idx = shard.objects.len();
        shard.objects.push(Some(entry));
        encode_handle(sidx, local_idx)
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
    /// cross-shard cycles). Acquires shard locks in strict ascending order
    /// (`0..NUM_SHARDS`) so concurrent cycle collection is deadlock-free.
    pub fn collect_cycles(&self) -> i64 {
        let mut guards: Vec<MutexGuard<'_, SlabShard>> = Vec::with_capacity(NUM_SHARDS);
        for s in &self.shards {
            guards.push(s.lock().unwrap_or_else(|e| e.into_inner()));
        }
        let metas = self.struct_metas.read().unwrap_or_else(|e| e.into_inner());

        // 1. Copy refcounts into per-shard `ext_refs`.
        let mut ext_refs: Vec<Vec<i64>> = Vec::with_capacity(NUM_SHARDS);
        let mut live_coords: Vec<(usize, usize)> = Vec::new();
        for (sidx, g) in guards.iter().enumerate() {
            let mut er = vec![0i64; g.objects.len()];
            for (lidx, slot) in g.objects.iter().enumerate().skip(1) {
                if let Some(entry) = slot {
                    er[lidx] = entry.refs;
                    live_coords.push((sidx, lidx));
                }
            }
            ext_refs.push(er);
        }
        if live_coords.is_empty() {
            return 0;
        }

        // 2. Subtract all internal edges (including cross-shard edges).
        let mut children = Vec::new();
        for &(sidx, lidx) in &live_coords {
            if let Some(Some(entry)) = guards[sidx].objects.get(lidx) {
                children.clear();
                Self::push_children_ref(&metas, &entry.obj, &mut children);
                for &c in &children {
                    if let Some((cs, cl)) = decode_handle(c) {
                        if let Some(rc) = ext_refs[cs].get_mut(cl) {
                            *rc -= 1;
                        }
                    }
                }
            }
        }

        // 3. Seed work stack with externally rooted objects (`ext_refs > 0`).
        let mut alive: Vec<Vec<bool>> = guards
            .iter()
            .map(|g| vec![false; g.objects.len()])
            .collect();
        let mut stack: Vec<(usize, usize)> = Vec::new();
        for &(sidx, lidx) in &live_coords {
            if ext_refs[sidx][lidx] > 0 {
                alive[sidx][lidx] = true;
                stack.push((sidx, lidx));
            }
        }

        // 4. Iteratively mark everything reachable from external roots.
        while let Some((sidx, lidx)) = stack.pop() {
            if let Some(Some(entry)) = guards[sidx].objects.get(lidx) {
                children.clear();
                Self::push_children_ref(&metas, &entry.obj, &mut children);
                for &c in &children {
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
        for &(sidx, lidx) in &live_coords {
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
        freed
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
}
