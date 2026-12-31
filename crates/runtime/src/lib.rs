//! Krell runtime.
//!
//! Runtime support for compiled Krell programs.
//! Int/float/bool are native Cranelift values (i64/f64/i64).
//! Strings, structs, and arrays live in a single reference-counted `Store`.
//! Handle `0` is permanently reserved as empty/null (`retain(0)` and
//! `release(0)` are no-ops). Nested objects are released **iteratively**
//! using an explicit work stack, never recursion.

mod crypto_util;
mod sharded;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

/// Kind codes passed across the C ABI (matches `ir::ValKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValKind {
    Int,
    Float,
    Bool,
    Heap,
}

impl ValKind {
    fn from_i64(v: i64) -> Self {
        match v {
            1 => ValKind::Float,
            2 => ValKind::Bool,
            3 => ValKind::Heap,
            _ => ValKind::Int,
        }
    }
}

#[derive(Clone)]
struct StructMeta {
    name: String,
    field_names: Vec<String>,
    field_kinds: Vec<ValKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum MapKey {
    Int(i64),
    Bool(bool),
    Str(String),
}

enum HeapObj {
    Str(String),
    Array {
        elem_kind: ValKind,
        items: Vec<i64>,
    },
    Struct {
        struct_id: usize,
        fields: Vec<i64>,
    },
    Map {
        key_kind: ValKind,
        val_kind: ValKind,
        /// Preserves insertion order; `None` marks a removed tombstone slot.
        entries: Vec<Option<(i64, i64)>>,
        index: HashMap<MapKey, usize>,
        live: usize,
    },
    Json(serde_json::Value),
}

type SharedContract = Arc<Mutex<ContractFrame>>;

struct ContractFrame {
    func_name: String,
    max_memory: Option<u64>,
    mem_used: u64,
    max_steps: Option<u64>,
    steps_remaining: Option<u64>,
}

struct Entry {
    obj: HeapObj,
    refs: i64,
    /// Tracked byte size of this object for `@limit(memory: ...)`.
    tracked_bytes: u64,
    /// Shared `@limit` contract frames that charged this object (`Vec::new()`
    /// when no `@limit` is active — zero heap allocation).
    alloc_contracts: Vec<SharedContract>,
}

fn estimate_json_bytes(v: &serde_json::Value) -> u64 {
    match v {
        serde_json::Value::Null => 8,
        serde_json::Value::Bool(_) => 8,
        serde_json::Value::Number(_) => 16,
        serde_json::Value::String(s) => 24 + s.len() as u64,
        serde_json::Value::Array(items) => 24 + items.iter().map(estimate_json_bytes).sum::<u64>(),
        serde_json::Value::Object(map) => {
            32 + map
                .iter()
                .map(|(k, val)| 24 + k.len() as u64 + estimate_json_bytes(val))
                .sum::<u64>()
        }
    }
}

fn estimate_obj_bytes(obj: &HeapObj) -> u64 {
    match obj {
        HeapObj::Str(s) => 32 + s.len() as u64,
        HeapObj::Array { items, .. } => 32 + (items.capacity().max(items.len()) as u64) * 8,
        HeapObj::Struct { fields, .. } => 32 + (fields.len() as u64) * 8,
        HeapObj::Map { entries, index, .. } => {
            48 + (entries.capacity().max(entries.len()) as u64) * 16
                + (index.capacity().max(index.len()) as u64) * 24
        }
        HeapObj::Json(v) => 32 + estimate_json_bytes(v),
    }
}

#[derive(Clone)]
enum FsPermRule {
    Deny,
    AllowAll,
    Prefix(String),
}

#[derive(Clone)]
struct PermFrame {
    func_name: String,
    fs_read: FsPermRule,
    fs_write: FsPermRule,
    net: bool,
}

fn is_unc_or_device_path(p: &str) -> bool {
    let s = p.replace('/', "\\");
    s.starts_with("\\\\")
}

/// Canonicalize `raw` by resolving symlinks, junctions, and Windows 8.3 short names
/// on the deepest existing ancestor, then appending remaining non-existent segments.
fn canonicalize_best_effort(raw: &str) -> String {
    let p = std::path::Path::new(raw);
    let mut tail: Vec<String> = Vec::new();
    let mut cur = p.to_path_buf();
    loop {
        if let Ok(canon) = std::fs::canonicalize(&cur) {
            let mut base = canon.to_string_lossy().to_string();
            // Strip Windows verbatim prefix `\\?\` so normal prefix comparisons work.
            if let Some(stripped) = base.strip_prefix(r"\\?\") {
                if !stripped.starts_with("UNC\\") {
                    base = stripped.to_string();
                }
            }
            for seg in tail.into_iter().rev() {
                if !base.ends_with(['/', '\\']) {
                    base.push('/');
                }
                base.push_str(&seg);
            }
            return base;
        }
        match (cur.file_name(), cur.parent()) {
            (Some(name), Some(parent)) if !parent.as_os_str().is_empty() => {
                tail.push(name.to_string_lossy().to_string());
                cur = parent.to_path_buf();
            }
            _ => break,
        }
    }
    raw.to_string()
}

fn normalize_path_str(p: &str) -> Vec<String> {
    let unified = p.replace('\\', "/");
    let mut parts: Vec<String> = Vec::new();
    for seg in unified.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            if let Some(last) = parts.last() {
                if last != ".." {
                    parts.pop();
                    continue;
                }
            }
            parts.push("..".to_string());
        } else {
            parts.push(if cfg!(windows) {
                seg.to_ascii_lowercase()
            } else {
                seg.to_string()
            });
        }
    }
    parts
}

fn path_allowed_by_prefix(path: &str, prefix: &str) -> bool {
    // Reject UNC/device paths (`\\server\share`, `\\?\...`, `//server/share`)
    // unless the allow prefix itself explicitly starts with one.
    if is_unc_or_device_path(path) && !is_unc_or_device_path(prefix) {
        return false;
    }
    // Reject raw traversal attempts (`..`) up front so symlinks/missing files
    // cannot sneak past a lexical prefix check.
    let raw_p = normalize_path_str(path);
    let raw_pre = normalize_path_str(prefix);
    if raw_pre.is_empty() {
        return false;
    }
    // Resolve symlinks, junctions, and Windows 8.3 short names when possible.
    let resolved_path = canonicalize_best_effort(path);
    let resolved_prefix = canonicalize_best_effort(prefix);
    let p_parts = normalize_path_str(&resolved_path);
    let pre_parts = normalize_path_str(&resolved_prefix);
    if !pre_parts.is_empty() && p_parts.len() >= pre_parts.len() {
        if p_parts.iter().zip(pre_parts.iter()).all(|(a, b)| a == b) {
            return true;
        }
        // If both resolved to real filesystem paths and did not match, deny
        // (catches symlinks/junctions pointing outside the allowed directory).
        if resolved_path != path || resolved_prefix != prefix {
            return false;
        }
    } else if resolved_path != path || resolved_prefix != prefix {
        return false;
    }
    if raw_p.len() < raw_pre.len() {
        return false;
    }
    raw_p.iter().zip(raw_pre.iter()).all(|(a, b)| a == b)
}

#[allow(dead_code)]
struct Store {
    /// 1-indexed slab: slot `0` is permanently `None` (reserved as null/empty handle).
    objects: Vec<Option<Entry>>,
    struct_metas: Vec<StructMeta>,
    free: Vec<i64>,
    live: i64,
    /// Used only by direct local-`Store` unit tests; live programs use `THREAD_CONTRACTS`.
    contracts: Vec<SharedContract>,
    perms: Vec<PermFrame>,
}

#[allow(dead_code)]
impl Store {
    fn new() -> Self {
        Self {
            objects: vec![None], // handle 0 is reserved as null/empty
            struct_metas: Vec::new(),
            free: Vec::new(),
            live: 0,
            contracts: Vec::new(),
            perms: Vec::new(),
        }
    }

    fn check_net_perm(&self, url: &str) -> Result<(), String> {
        THREAD_PERMS.with(|cell| {
            let tperms = cell.borrow();
            for frame in tperms.iter().chain(self.perms.iter()) {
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

    fn check_fs_perm(&self, path: &str, write: bool) -> Result<(), String> {
        let kind = if write { "fs.write" } else { "fs.read" };
        THREAD_PERMS.with(|cell| {
            let tperms = cell.borrow();
            for frame in tperms.iter().chain(self.perms.iter()) {
                let rule = if write {
                    &frame.fs_write
                } else {
                    &frame.fs_read
                };
                let ok = match rule {
                    FsPermRule::Deny => false,
                    FsPermRule::AllowAll => true,
                    FsPermRule::Prefix(pre) => path_allowed_by_prefix(path, pre),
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
    fn active_contracts(&self) -> Vec<SharedContract> {
        THREAD_CONTRACTS.with(|cell| {
            let tc = cell.borrow();
            if tc.is_empty() && self.contracts.is_empty() {
                Vec::new()
            } else {
                let mut out = Vec::with_capacity(tc.len() + self.contracts.len());
                out.extend(tc.iter().cloned());
                out.extend(self.contracts.iter().cloned());
                out
            }
        })
    }

    #[inline]
    fn has_active_contracts(&self) -> bool {
        !self.contracts.is_empty() || THREAD_CONTRACTS.with(|cell| !cell.borrow().is_empty())
    }

    #[inline]
    fn charge_contracts(
        contracts: &[SharedContract],
        bytes: u64,
        file: &str,
        line: i64,
    ) -> Option<String> {
        if contracts.is_empty() || bytes == 0 {
            return None;
        }
        for c in contracts {
            let mut frame = c.lock().unwrap_or_else(|e| e.into_inner());
            frame.mem_used = frame.mem_used.saturating_add(bytes);
            if let Some(limit) = frame.max_memory {
                if frame.mem_used > limit {
                    return Some(format!(
                        "runtime error at {file}:{line}\n  memory limit exceeded in '{}' (limit: {})",
                        frame.func_name,
                        format_bytes(limit)
                    ));
                }
            }
        }
        None
    }

    #[inline]
    fn charge_extra_for_entry(&mut self, id: i64, extra: u64) {
        if extra == 0 {
            return;
        }
        let active = self.active_contracts();
        let Some(idx) = Self::slot_index(id) else {
            return;
        };
        let to_charge = if let Some(Some(entry)) = self.objects.get_mut(idx) {
            if entry.alloc_contracts.is_empty() && !active.is_empty() {
                entry.alloc_contracts = active;
            }
            if entry.alloc_contracts.is_empty() {
                return;
            }
            entry.tracked_bytes = entry.tracked_bytes.saturating_add(extra);
            entry.alloc_contracts.clone()
        } else {
            return;
        };
        if let Some(msg) = Self::charge_contracts(&to_charge, extra, "<runtime>", 0) {
            eprintln!("{msg}");
            std::process::exit(1);
        }
    }

    #[inline]
    fn release_mem(bytes: u64, contracts: &[SharedContract]) {
        if bytes == 0 || contracts.is_empty() {
            return;
        }
        for c in contracts {
            let mut frame = c.lock().unwrap_or_else(|e| e.into_inner());
            frame.mem_used = frame.mem_used.saturating_sub(bytes);
        }
    }

    #[inline]
    fn charge_step(&mut self, file: &str, line: i64) -> Option<String> {
        let active = self.active_contracts();
        if active.is_empty() {
            return None;
        }
        for c in &active {
            let mut frame = c.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(rem) = frame.steps_remaining.as_mut() {
                if *rem == 0 {
                    return Some(format!(
                        "runtime error at {file}:{line}\n  step limit exceeded in '{}' (limit: {} steps)",
                        frame.func_name,
                        frame.max_steps.unwrap_or(0)
                    ));
                }
                *rem -= 1;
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
    }

    #[cfg(test)]
    fn push_limit(&mut self, func_name: String, max_memory: Option<u64>, max_steps: Option<u64>) {
        self.contracts.push(Arc::new(Mutex::new(ContractFrame {
            func_name,
            max_memory,
            mem_used: 0,
            max_steps,
            steps_remaining: max_steps,
        })));
    }

    #[cfg(test)]
    fn pop_limit(&mut self) {
        self.contracts.pop();
    }

    #[inline]
    fn slot_index(id: i64) -> Option<usize> {
        if id <= 0 {
            None
        } else {
            Some(id as usize)
        }
    }

    #[inline]
    fn get(&self, id: i64) -> Option<&Entry> {
        let idx = Self::slot_index(id)?;
        self.objects.get(idx)?.as_ref()
    }

    #[inline]
    fn get_mut(&mut self, id: i64) -> Option<&mut Entry> {
        let idx = Self::slot_index(id)?;
        self.objects.get_mut(idx)?.as_mut()
    }

    fn insert(&mut self, obj: HeapObj) -> i64 {
        let active = self.active_contracts();
        let tracked_bytes = if active.is_empty() {
            0
        } else {
            let b = estimate_obj_bytes(&obj);
            if let Some(err) = Self::charge_contracts(&active, b, "<runtime>", 0) {
                eprintln!("{err}");
                std::process::exit(1);
            }
            b
        };
        let entry = Entry {
            obj,
            refs: 1,
            tracked_bytes,
            alloc_contracts: active,
        };
        self.live += 1;
        if let Some(id) = self.free.pop() {
            if let Some(slot) = self.objects.get_mut(id as usize) {
                *slot = Some(entry);
                return id;
            }
        }
        let id = self.objects.len() as i64;
        self.objects.push(Some(entry));
        id
    }

    #[inline]
    fn get_str_ref(&self, id: i64) -> Option<&str> {
        match &self.get(id)?.obj {
            HeapObj::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    #[cfg(test)]
    fn get_str(&self, id: i64) -> Option<String> {
        self.get_str_ref(id).map(|s| s.to_string())
    }

    #[inline]
    fn retain(&mut self, id: i64) {
        if let Some(e) = self.get_mut(id) {
            e.refs += 1;
        }
    }

    /// Iteratively decrement refcounts and free dead objects using an explicit
    /// work stack so arbitrarily deep chains never overflow the call stack.
    fn release(&mut self, root_id: i64) {
        if root_id <= 0 {
            return;
        }
        let mut stack = vec![root_id];
        while let Some(id) = stack.pop() {
            let Some(idx) = Self::slot_index(id) else {
                continue;
            };
            let should_remove = match self.objects.get_mut(idx).and_then(|s| s.as_mut()) {
                Some(e) => {
                    e.refs -= 1;
                    e.refs <= 0
                }
                None => false,
            };
            if should_remove {
                if let Some(entry) = self.objects[idx].take() {
                    self.live -= 1;
                    Self::release_mem(entry.tracked_bytes, &entry.alloc_contracts);
                    self.free.push(id);
                    match entry.obj {
                        HeapObj::Str(_) => {}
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
                            if let Some(meta) = self.struct_metas.get(struct_id) {
                                for (i, child) in fields.into_iter().enumerate() {
                                    if meta.field_kinds.get(i) == Some(&ValKind::Heap) && child > 0
                                    {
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
                        HeapObj::Json(_) => {}
                    }
                }
            }
        }
    }

    /// Push all direct heap-typed child handles of `obj` onto `out`.
    fn push_heap_children(&self, obj: &HeapObj, out: &mut Vec<i64>) {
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
                if let Some(meta) = self.struct_metas.get(*struct_id) {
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

    /// Reclaim all unreachable reference cycles iteratively using root-counting
    /// + mark-sweep. Returns the number of objects freed.
    fn collect_cycles(&mut self) -> i64 {
        let len = self.objects.len();
        if self.live == 0 || len <= 1 {
            return 0;
        }
        // 1. Copy current refcounts into `ext_refs`.
        let mut ext_refs: Vec<i64> = vec![0; len];
        let mut live_ids: Vec<i64> = Vec::new();
        for (idx, slot) in self.objects.iter().enumerate().skip(1) {
            if let Some(entry) = slot {
                ext_refs[idx] = entry.refs;
                live_ids.push(idx as i64);
            }
        }
        // 2. Subtract internal edges between live heap objects.
        let mut children = Vec::new();
        for &id in &live_ids {
            if let Some(Some(entry)) = self.objects.get(id as usize) {
                children.clear();
                self.push_heap_children(&entry.obj, &mut children);
                for &c in &children {
                    if let Some(rc) = ext_refs.get_mut(c as usize) {
                        *rc -= 1;
                    }
                }
            }
        }
        // 3. Seed work stack with externally rooted objects (`ext_refs > 0`).
        let mut alive = vec![false; len];
        let mut stack: Vec<i64> = Vec::new();
        for &id in &live_ids {
            if ext_refs[id as usize] > 0 {
                alive[id as usize] = true;
                stack.push(id);
            }
        }
        // 4. Iteratively mark everything reachable from external roots.
        while let Some(id) = stack.pop() {
            if let Some(Some(entry)) = self.objects.get(id as usize) {
                children.clear();
                self.push_heap_children(&entry.obj, &mut children);
                for &c in &children {
                    let ci = c as usize;
                    if ci > 0 && ci < len && !alive[ci] && self.objects[ci].is_some() {
                        alive[ci] = true;
                        stack.push(c);
                    }
                }
            }
        }
        // 5. Free every unmarked live object (guaranteed unreachable cycle).
        let mut freed = 0i64;
        for &id in &live_ids {
            let idx = id as usize;
            if !alive[idx] {
                if let Some(entry) = self.objects[idx].take() {
                    self.live -= 1;
                    Self::release_mem(entry.tracked_bytes, &entry.alloc_contracts);
                    self.free.push(id);
                    freed += 1;
                }
            }
        }
        freed
    }

    fn register_struct(&mut self, id: usize, name: String, nfields: usize) {
        if self.struct_metas.len() <= id {
            self.struct_metas.resize_with(id + 1, || StructMeta {
                name: String::new(),
                field_names: Vec::new(),
                field_kinds: Vec::new(),
            });
        }
        self.struct_metas[id] = StructMeta {
            name,
            field_names: vec![String::new(); nfields],
            field_kinds: vec![ValKind::Int; nfields],
        };
    }

    fn register_struct_field(&mut self, id: usize, idx: usize, name: String, kind: ValKind) {
        if let Some(meta) = self.struct_metas.get_mut(id) {
            if idx < meta.field_names.len() {
                meta.field_names[idx] = name;
                meta.field_kinds[idx] = kind;
            }
        }
    }

    /// Iteratively format any heap object (string, array, struct) with cycle detection.
    fn format_heap(&self, root_id: i64) -> String {
        enum Frame {
            Enter { id: i64, quote_str: bool },
            Text(String),
            Exit(i64),
        }

        let mut out = String::new();
        let mut active = HashSet::new();
        let mut stack = vec![Frame::Enter {
            id: root_id,
            quote_str: false,
        }];

        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Text(t) => out.push_str(&t),
                Frame::Exit(id) => {
                    active.remove(&id);
                }
                Frame::Enter { id, quote_str } => {
                    if id == 0 {
                        out.push_str("<empty>");
                        continue;
                    }
                    if active.contains(&id) {
                        out.push_str("<cycle>");
                        continue;
                    }
                    let Some(entry) = self.get(id) else {
                        out.push_str("<invalid>");
                        continue;
                    };
                    match &entry.obj {
                        HeapObj::Str(s) => {
                            if quote_str {
                                out.push_str(&format!("{:?}", s));
                            } else {
                                out.push_str(s);
                            }
                        }
                        HeapObj::Array { elem_kind, items } => {
                            if items.is_empty() {
                                out.push_str("[]");
                                continue;
                            }
                            active.insert(id);
                            stack.push(Frame::Exit(id));
                            stack.push(Frame::Text("]".to_string()));
                            for i in (0..items.len()).rev() {
                                let raw = items[i];
                                match elem_kind {
                                    ValKind::Heap => stack.push(Frame::Enter {
                                        id: raw,
                                        quote_str: true,
                                    }),
                                    ValKind::Int => stack.push(Frame::Text(raw.to_string())),
                                    ValKind::Float => {
                                        let f = f64::from_bits(raw as u64);
                                        stack.push(Frame::Text(format_float(f)));
                                    }
                                    ValKind::Bool => {
                                        stack.push(Frame::Text(if raw != 0 {
                                            "true".to_string()
                                        } else {
                                            "false".to_string()
                                        }));
                                    }
                                }
                                if i > 0 {
                                    stack.push(Frame::Text(", ".to_string()));
                                }
                            }
                            stack.push(Frame::Text("[".to_string()));
                        }
                        HeapObj::Struct { struct_id, fields } => {
                            let meta = self.struct_metas.get(*struct_id);
                            let name = meta
                                .map(|m| m.name.as_str())
                                .filter(|n| !n.is_empty())
                                .unwrap_or("struct");
                            if fields.is_empty() {
                                out.push_str(name);
                                out.push_str(" {}");
                                continue;
                            }
                            active.insert(id);
                            stack.push(Frame::Exit(id));
                            stack.push(Frame::Text(" }".to_string()));
                            for i in (0..fields.len()).rev() {
                                let raw = fields[i];
                                let kind = meta
                                    .and_then(|m| m.field_kinds.get(i).copied())
                                    .unwrap_or(ValKind::Int);
                                match kind {
                                    ValKind::Heap => stack.push(Frame::Enter {
                                        id: raw,
                                        quote_str: true,
                                    }),
                                    ValKind::Int => stack.push(Frame::Text(raw.to_string())),
                                    ValKind::Float => {
                                        let f = f64::from_bits(raw as u64);
                                        stack.push(Frame::Text(format_float(f)));
                                    }
                                    ValKind::Bool => {
                                        stack.push(Frame::Text(if raw != 0 {
                                            "true".to_string()
                                        } else {
                                            "false".to_string()
                                        }));
                                    }
                                }
                                let fname = meta
                                    .and_then(|m| m.field_names.get(i))
                                    .map(|s| s.as_str())
                                    .unwrap_or("?");
                                stack.push(Frame::Text(format!("{}: ", fname)));
                                if i > 0 {
                                    stack.push(Frame::Text(", ".to_string()));
                                }
                            }
                            stack.push(Frame::Text(format!("{} {{ ", name)));
                        }
                        HeapObj::Map {
                            key_kind,
                            val_kind,
                            entries,
                            live,
                            ..
                        } => {
                            if *live == 0 {
                                out.push_str("{}");
                                continue;
                            }
                            active.insert(id);
                            stack.push(Frame::Exit(id));
                            stack.push(Frame::Text("}".to_string()));
                            let mut emitted = 0usize;
                            for slot in entries.iter().rev() {
                                let Some((raw_k, raw_v)) = *slot else {
                                    continue;
                                };
                                match val_kind {
                                    ValKind::Heap => stack.push(Frame::Enter {
                                        id: raw_v,
                                        quote_str: true,
                                    }),
                                    ValKind::Int => stack.push(Frame::Text(raw_v.to_string())),
                                    ValKind::Float => {
                                        let f = f64::from_bits(raw_v as u64);
                                        stack.push(Frame::Text(format_float(f)));
                                    }
                                    ValKind::Bool => {
                                        stack.push(Frame::Text(if raw_v != 0 {
                                            "true".to_string()
                                        } else {
                                            "false".to_string()
                                        }));
                                    }
                                }
                                stack.push(Frame::Text(": ".to_string()));
                                match key_kind {
                                    ValKind::Heap => stack.push(Frame::Enter {
                                        id: raw_k,
                                        quote_str: true,
                                    }),
                                    ValKind::Int => stack.push(Frame::Text(raw_k.to_string())),
                                    ValKind::Bool => {
                                        stack.push(Frame::Text(if raw_k != 0 {
                                            "true".to_string()
                                        } else {
                                            "false".to_string()
                                        }));
                                    }
                                    ValKind::Float => {
                                        stack.push(Frame::Text("<float>".to_string()))
                                    }
                                }
                                emitted += 1;
                                if emitted < *live {
                                    stack.push(Frame::Text(", ".to_string()));
                                }
                            }
                            stack.push(Frame::Text("{".to_string()));
                        }
                        HeapObj::Json(v) => {
                            out.push_str(&v.to_string());
                        }
                    }
                }
            }
        }
        out
    }

    fn make_map_key(&self, key_kind: ValKind, raw: i64) -> MapKey {
        match key_kind {
            ValKind::Bool => MapKey::Bool(raw != 0),
            ValKind::Heap => MapKey::Str(self.get_str_ref(raw).unwrap_or("").to_string()),
            _ => MapKey::Int(raw),
        }
    }

    fn map_set_inner(&mut self, h: i64, key: i64, val: i64, key_is_heap: bool, val_is_heap: bool) {
        let key_kind = match self.get(h).map(|e| &e.obj) {
            Some(HeapObj::Map { key_kind, .. }) => *key_kind,
            _ => {
                if key_is_heap {
                    self.release(key);
                }
                if val_is_heap {
                    self.release(val);
                }
                return;
            }
        };
        let mk = self.make_map_key(key_kind, key);
        let mut to_release_val = 0i64;
        let mut to_release_key = 0i64;
        if let Some(entry) = self.get_mut(h) {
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
                } else {
                    let pos = entries.len();
                    entries.push(Some((key, val)));
                    index.insert(mk, pos);
                    *live += 1;
                }
            }
        }
        if key_is_heap && to_release_key != 0 {
            self.release(to_release_key);
        }
        if val_is_heap && to_release_val != 0 {
            self.release(to_release_val);
        }
    }

    #[inline]
    fn live_count(&self) -> usize {
        self.live.max(0) as usize
    }
}

fn format_float(v: f64) -> String {
    if v.fract() == 0.0 && v.is_finite() {
        format!("{:.1}", v)
    } else {
        format!("{}", v)
    }
}

fn format_div_zero_error(file: &str, line: i64) -> String {
    format!(
        "runtime error at {}:{}\n  division by zero is not allowed",
        file, line
    )
}

fn format_overflow_error(file: &str, line: i64) -> String {
    format!("runtime error at {}:{}\n  integer overflow", file, line)
}

fn format_oob_error(file: &str, line: i64, idx: i64, len: i64) -> String {
    format!(
        "runtime error at {}:{}\n  index {} is out of bounds for array of length {}",
        file, line, idx, len
    )
}

/// # Safety
/// If `ptr != 0` and `len > 0`, `ptr` must point to `len` valid bytes.
unsafe fn read_utf8(ptr: i64, len: i64) -> String {
    if ptr == 0 || len <= 0 {
        return String::new();
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    String::from_utf8_lossy(slice).into_owned()
}

#[derive(Clone, Copy)]
struct StackFrame {
    func_ptr: i64,
    func_len: i64,
    file_ptr: i64,
    file_len: i64,
    line: i64,
}

struct CallState {
    depth: usize,
    active_contracts: usize,
    stack: Vec<StackFrame>,
}

impl CallState {
    const fn new() -> Self {
        Self {
            depth: 0,
            active_contracts: 0,
            stack: Vec::new(),
        }
    }
}

thread_local! {
    static CALL_STATE: std::cell::UnsafeCell<CallState> = const { std::cell::UnsafeCell::new(CallState::new()) };
    static THREAD_PERMS: RefCell<Vec<PermFrame>> = const { RefCell::new(Vec::new()) };
    static THREAD_PERM_FLOOR: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static THREAD_CONTRACTS: RefCell<Vec<SharedContract>> = const { RefCell::new(Vec::new()) };
    static THREAD_CONTRACT_FLOOR: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static THREAD_SCOPES: RefCell<Vec<Vec<i64>>> = const { RefCell::new(Vec::new()) };
    static PROP_RNG_STATE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static PROP_RNG_SEED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static PROP_RNG_INIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

static HAS_SPAWNED_THREAD: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static mut MAIN_DEPTH: usize = 0;
static mut MAIN_ACTIVE_CONTRACTS: usize = 0;
static mut MAIN_STACK_PTR: *mut StackFrame = std::ptr::null_mut();
static mut MAIN_STACK_LEN: usize = 0;
static mut MAIN_STACK_CAP: usize = 0;

#[inline(always)]
unsafe fn main_stack_push(frame: StackFrame) {
    let len = unsafe { MAIN_STACK_LEN };
    let cap = unsafe { MAIN_STACK_CAP };
    if len == cap {
        main_stack_grow();
    }
    unsafe {
        MAIN_STACK_PTR.add(len).write(frame);
        MAIN_STACK_LEN = len + 1;
    }
}

#[cold]
unsafe fn main_stack_grow() {
    let ptr = unsafe { MAIN_STACK_PTR };
    let len = unsafe { MAIN_STACK_LEN };
    let cap = unsafe { MAIN_STACK_CAP };
    let new_cap = if cap == 0 { 256 } else { cap * 2 };
    let mut v = if ptr.is_null() {
        Vec::with_capacity(new_cap)
    } else {
        let mut old = unsafe { Vec::from_raw_parts(ptr, len, cap) };
        old.reserve(new_cap - cap);
        old
    };
    let c = v.capacity();
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    unsafe {
        MAIN_STACK_PTR = p;
        MAIN_STACK_CAP = c;
    }
}

/// Migrate single-thread main state into TLS before spawning the first worker thread.
fn ensure_tls_call_state() {
    if !HAS_SPAWNED_THREAD.load(std::sync::atomic::Ordering::Acquire) {
        HAS_SPAWNED_THREAD.store(true, std::sync::atomic::Ordering::Release);
        unsafe {
            let depth = MAIN_DEPTH;
            let active = MAIN_ACTIVE_CONTRACTS;
            let ptr = MAIN_STACK_PTR;
            let len = MAIN_STACK_LEN;
            let cap = MAIN_STACK_CAP;
            MAIN_STACK_PTR = std::ptr::null_mut();
            MAIN_STACK_LEN = 0;
            MAIN_STACK_CAP = 0;
            let stack = if ptr.is_null() {
                Vec::new()
            } else {
                Vec::from_raw_parts(ptr, len, cap)
            };
            CALL_STATE.with(|cell| {
                let st = &mut *cell.get();
                st.depth = depth;
                st.active_contracts = active;
                st.stack = stack;
            });
        }
    }
}

#[inline]
fn active_contract_count() -> usize {
    if !HAS_SPAWNED_THREAD.load(std::sync::atomic::Ordering::Relaxed) {
        unsafe { MAIN_ACTIVE_CONTRACTS }
    } else {
        CALL_STATE.with(|cell| unsafe { (*cell.get()).active_contracts })
    }
}

#[inline]
fn set_active_contract_count(n: usize) {
    if !HAS_SPAWNED_THREAD.load(std::sync::atomic::Ordering::Relaxed) {
        unsafe { MAIN_ACTIVE_CONTRACTS = n };
    } else {
        CALL_STATE.with(|cell| unsafe { (*cell.get()).active_contracts = n });
    }
}

struct ThreadEntry {
    handle: std::thread::JoinHandle<()>,
    done: std::sync::Arc<(Mutex<bool>, std::sync::Condvar)>,
}

type ThreadTable = (i64, HashMap<i64, ThreadEntry>);

static GLOBAL_STORE: OnceLock<sharded::ShardedStore> = OnceLock::new();
static THREAD_TABLE: OnceLock<Mutex<ThreadTable>> = OnceLock::new();

fn global_store() -> &'static sharded::ShardedStore {
    GLOBAL_STORE.get_or_init(sharded::ShardedStore::new)
}

fn thread_table() -> &'static Mutex<ThreadTable> {
    THREAD_TABLE.get_or_init(|| Mutex::new((1, HashMap::new())))
}

fn current_call_loc() -> (String, i64) {
    if !HAS_SPAWNED_THREAD.load(std::sync::atomic::Ordering::Relaxed) {
        unsafe {
            if MAIN_STACK_LEN == 0 || MAIN_STACK_PTR.is_null() {
                return ("<runtime>".to_string(), 0);
            }
            let f = &*MAIN_STACK_PTR.add(MAIN_STACK_LEN - 1);
            return (read_utf8(f.file_ptr, f.file_len), f.line);
        }
    }
    CALL_STATE.with(|cell| unsafe {
        let st = &*cell.get();
        if let Some(f) = st.stack.last() {
            let file = read_utf8(f.file_ptr, f.file_len);
            (file, f.line)
        } else {
            ("<runtime>".to_string(), 0)
        }
    })
}

#[inline]
fn charge_builtin_step() {
    if active_contract_count() == 0 {
        return;
    }
    let err = with_store(|s| {
        if !s.has_active_contracts() {
            None
        } else {
            let (file, line) = current_call_loc();
            s.charge_step(&file, line)
        }
    });
    if let Some(msg) = err {
        eprintln!("{msg}");
        print_stack_trace();
        std::process::exit(1);
    }
}

fn print_frames(frames: &[StackFrame]) {
    if frames.is_empty() {
        return;
    }
    eprintln!("stack trace:");
    const MAX_FRAMES: usize = 20;
    let total = frames.len();
    for f in frames.iter().rev().take(MAX_FRAMES) {
        let func = unsafe { read_utf8(f.func_ptr, f.func_len) };
        let file = unsafe { read_utf8(f.file_ptr, f.file_len) };
        if func.is_empty() {
            eprintln!("  at {file}:{}", f.line);
        } else {
            eprintln!("  at {func} ({file}:{})", f.line);
        }
    }
    if total > MAX_FRAMES {
        eprintln!("  ... ({} more frames)", total - MAX_FRAMES);
    }
}

fn print_stack_trace() {
    if !HAS_SPAWNED_THREAD.load(std::sync::atomic::Ordering::Relaxed) {
        unsafe {
            if !MAIN_STACK_PTR.is_null() && MAIN_STACK_LEN > 0 {
                let slice = std::slice::from_raw_parts(MAIN_STACK_PTR, MAIN_STACK_LEN);
                print_frames(slice);
            }
        }
        return;
    }
    CALL_STATE.with(|cell| unsafe {
        print_frames(&(*cell.get()).stack);
    });
}

const MAX_CALL_DEPTH: usize = 100_000;
const USER_STACK_SIZE: usize = 128 * 1024 * 1024; // 128 MB virtual reserve (committed lazily)

#[cold]
unsafe fn call_enter_slow(depth_exceeded: bool, file_ptr: i64, file_len: i64, line: i64) {
    if depth_exceeded {
        let file = unsafe { read_utf8(file_ptr, file_len) };
        eprintln!(
            "runtime error at {file}:{line}: maximum call depth ({MAX_CALL_DEPTH}) exceeded (possible infinite recursion)"
        );
        print_stack_trace();
        std::process::exit(1);
    }
    let step_err = with_store(|s| {
        if !s.has_active_contracts() {
            None
        } else {
            let file = unsafe { read_utf8(file_ptr, file_len) };
            s.charge_step(&file, line)
        }
    });
    if let Some(msg) = step_err {
        eprintln!("{msg}");
        print_stack_trace();
        std::process::exit(1);
    }
}

/// Increment the call depth counter and check active `@limit(steps: ...)` budgets.
/// Exits with code 1 and a friendly message if recursion exceeds `MAX_CALL_DEPTH`
/// or a step limit is exceeded.
///
/// # Safety
/// `file_ptr` must point to `file_len` valid bytes if non-null.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_call_enter(file_ptr: i64, file_len: i64, line: i64) {
    let (depth_exceeded, has_contracts) =
        if !HAS_SPAWNED_THREAD.load(std::sync::atomic::Ordering::Relaxed) {
            unsafe {
                let next = MAIN_DEPTH + 1;
                MAIN_DEPTH = next;
                (next > MAX_CALL_DEPTH, MAIN_ACTIVE_CONTRACTS != 0)
            }
        } else {
            CALL_STATE.with(|cell| unsafe {
                let st = &mut *cell.get();
                let next = st.depth + 1;
                st.depth = next;
                (next > MAX_CALL_DEPTH, st.active_contracts != 0)
            })
        };
    if depth_exceeded || has_contracts {
        unsafe { call_enter_slow(depth_exceeded, file_ptr, file_len, line) };
    }
}

/// Like `krell_rt_call_enter`, also pushing the static function name/file pointers
/// for zero-allocation stack traces on runtime errors.
///
/// # Safety
/// `func_ptr`/`file_ptr` must remain valid for the duration of the call (static rodata).
#[no_mangle]
pub unsafe extern "C" fn krell_rt_call_enter_named(
    func_ptr: i64,
    func_len: i64,
    file_ptr: i64,
    file_len: i64,
    line: i64,
) {
    let frame = StackFrame {
        func_ptr,
        func_len,
        file_ptr,
        file_len,
        line,
    };
    let (depth_exceeded, has_contracts) =
        if !HAS_SPAWNED_THREAD.load(std::sync::atomic::Ordering::Relaxed) {
            unsafe {
                main_stack_push(frame);
                let next = MAIN_DEPTH + 1;
                MAIN_DEPTH = next;
                (next > MAX_CALL_DEPTH, MAIN_ACTIVE_CONTRACTS != 0)
            }
        } else {
            CALL_STATE.with(|cell| unsafe {
                let st = &mut *cell.get();
                st.stack.push(frame);
                let next = st.depth + 1;
                st.depth = next;
                (next > MAX_CALL_DEPTH, st.active_contracts != 0)
            })
        };
    if depth_exceeded || has_contracts {
        unsafe { call_enter_slow(depth_exceeded, file_ptr, file_len, line) };
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    if bytes.is_multiple_of(GB) {
        format!("{} GB", bytes / GB)
    } else if bytes.is_multiple_of(MB) {
        format!("{} MB", bytes / MB)
    } else if bytes.is_multiple_of(KB) {
        format!("{} KB", bytes / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Push a `@limit(...)` resource contract frame for the current function.
///
/// # Safety
/// `func_ptr` must point to `func_len` valid UTF-8 bytes if non-null.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_limit_push(
    func_ptr: i64,
    func_len: i64,
    has_mem: i64,
    max_mem: i64,
    has_steps: i64,
    max_steps: i64,
) {
    let func_name = unsafe { read_utf8(func_ptr, func_len) };
    let max_memory = if has_mem != 0 {
        Some(max_mem as u64)
    } else {
        None
    };
    let max_steps = if has_steps != 0 {
        Some(max_steps as u64)
    } else {
        None
    };
    let frame = Arc::new(Mutex::new(ContractFrame {
        func_name,
        max_memory,
        mem_used: 0,
        max_steps,
        steps_remaining: max_steps,
    }));
    THREAD_CONTRACTS.with(|cell| {
        let mut contracts = cell.borrow_mut();
        contracts.push(frame);
        set_active_contract_count(contracts.len());
    });
}

/// Pop the top `@limit(...)` resource contract frame for the current thread.
/// Never pops inherited parent frames below `THREAD_CONTRACT_FLOOR`.
#[no_mangle]
pub extern "C" fn krell_rt_limit_pop() {
    let floor = THREAD_CONTRACT_FLOOR.with(|c| c.get());
    THREAD_CONTRACTS.with(|cell| {
        let mut contracts = cell.borrow_mut();
        if contracts.len() > floor {
            contracts.pop();
            set_active_contract_count(contracts.len());
        }
    });
}

fn decode_fs_perm(mode: i64, ptr: i64, len: i64) -> FsPermRule {
    match mode {
        1 => FsPermRule::AllowAll,
        2 => FsPermRule::Prefix(unsafe { read_utf8(ptr, len) }),
        _ => FsPermRule::Deny,
    }
}

/// Push an `@allow(...)` permission frame for the current function.
/// `read_mode` / `write_mode`: `0` = deny, `1` = allow all, `2` = prefix string.
///
/// # Safety
/// String pointer/length pairs must be valid UTF-8 when non-null.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn krell_rt_perm_push(
    func_ptr: i64,
    func_len: i64,
    read_mode: i64,
    read_ptr: i64,
    read_len: i64,
    write_mode: i64,
    write_ptr: i64,
    write_len: i64,
    net_allow: i64,
) {
    let func_name = unsafe { read_utf8(func_ptr, func_len) };
    let fs_read = decode_fs_perm(read_mode, read_ptr, read_len);
    let fs_write = decode_fs_perm(write_mode, write_ptr, write_len);
    THREAD_PERMS.with(|cell| {
        cell.borrow_mut().push(PermFrame {
            func_name,
            fs_read,
            fs_write,
            net: net_allow != 0,
        });
    });
}

/// Pop the top `@allow(...)` permission frame for the current thread.
/// Never pops inherited frames below `THREAD_PERM_FLOOR`.
#[no_mangle]
pub extern "C" fn krell_rt_perm_pop() {
    let floor = THREAD_PERM_FLOOR.with(|c| c.get());
    THREAD_PERMS.with(|cell| {
        let mut perms = cell.borrow_mut();
        if perms.len() > floor {
            perms.pop();
        }
    });
}

/// Decrement active `@limit(steps: ...)` counters on a loop back-edge.
///
/// # Safety
/// `file_ptr` must point to `file_len` valid bytes if non-null.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_step_check(file_ptr: i64, file_len: i64, line: i64) {
    if active_contract_count() == 0 {
        return;
    }
    let step_err = with_store(|s| {
        if !s.has_active_contracts() {
            None
        } else {
            let file = unsafe { read_utf8(file_ptr, file_len) };
            s.charge_step(&file, line)
        }
    });
    if let Some(msg) = step_err {
        eprintln!("{msg}");
        std::process::exit(1);
    }
}

/// Decrement the call depth counter when leaving a function.
#[no_mangle]
pub extern "C" fn krell_rt_call_exit() {
    if !HAS_SPAWNED_THREAD.load(std::sync::atomic::Ordering::Relaxed) {
        unsafe {
            MAIN_DEPTH = MAIN_DEPTH.saturating_sub(1);
            MAIN_STACK_LEN = MAIN_STACK_LEN.saturating_sub(1);
        }
        return;
    }
    CALL_STATE.with(|cell| unsafe {
        let st = &mut *cell.get();
        st.depth = st.depth.saturating_sub(1);
        st.stack.pop();
    });
}

#[inline]
fn with_store<T>(f: impl FnOnce(&sharded::ShardedStore) -> T) -> T {
    f(global_store())
}

type DoneSignal = std::sync::Arc<(Mutex<bool>, std::sync::Condvar)>;
type RaceState = std::sync::Arc<(Mutex<Option<i64>>, std::sync::Condvar)>;

struct DoneGuard(DoneSignal);

impl Drop for DoneGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.0;
        let mut finished = lock.lock().unwrap_or_else(|e| e.into_inner());
        *finished = true;
        cvar.notify_all();
    }
}

struct ScopeGuard;

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        let ids = THREAD_SCOPES.with(|cell| cell.borrow_mut().pop().unwrap_or_default());
        for id in ids {
            krell_rt_join(id);
        }
    }
}

fn spawn_with_inherited_state(
    addr: usize,
    inherited_perms: Vec<PermFrame>,
    inherited_contracts: Vec<SharedContract>,
    done: DoneSignal,
    race_winner: Option<(i64, RaceState)>,
) -> std::thread::JoinHandle<()> {
    match std::thread::Builder::new()
        .name("krell-worker".to_string())
        .stack_size(USER_STACK_SIZE)
        .spawn(move || {
            let _done_guard = DoneGuard(done);
            let perm_floor = inherited_perms.len();
            THREAD_PERMS.with(|cell| {
                *cell.borrow_mut() = inherited_perms;
            });
            THREAD_PERM_FLOOR.with(|c| c.set(perm_floor));
            let contract_floor = inherited_contracts.len();
            THREAD_CONTRACTS.with(|cell| {
                *cell.borrow_mut() = inherited_contracts;
            });
            THREAD_CONTRACT_FLOOR.with(|c| c.set(contract_floor));
            set_active_contract_count(contract_floor);
            struct RaceGuard(Option<(i64, RaceState)>);
            impl Drop for RaceGuard {
                fn drop(&mut self) {
                    if let Some((idx, state)) = self.0.take() {
                        let (lock, cvar) = &*state;
                        let mut winner = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if winner.is_none() {
                            *winner = Some(idx);
                            cvar.notify_all();
                        }
                    }
                }
            }
            let _race_guard = RaceGuard(race_winner);
            let f: extern "C" fn() = unsafe { std::mem::transmute(addr) };
            f();
        }) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("runtime error: failed to spawn thread: {e}");
            std::process::exit(1);
        }
    }
}

/// Spawn a new OS thread running a zero-arg Krell function (`entry`).
/// The child thread **inherits** the caller's active `@allow` permission frames
/// (tighten-only, isolated stack so child pops never affect parent) and shares
/// the caller's active `@limit` contracts.
/// Returns a positive thread handle ID suitable for `krell_rt_join` or
/// `krell_rt_join_timeout`. When called inside `krell_rt_scope`, the handle is
/// also registered so it cannot outlive the scope.
#[no_mangle]
pub extern "C" fn krell_rt_spawn(entry: extern "C" fn()) -> i64 {
    ensure_tls_call_state();
    let addr = entry as usize;
    let inherited_perms: Vec<PermFrame> = THREAD_PERMS.with(|cell| cell.borrow().clone());
    let inherited_contracts: Vec<SharedContract> =
        THREAD_CONTRACTS.with(|cell| cell.borrow().clone());
    let done = std::sync::Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let handle = spawn_with_inherited_state(
        addr,
        inherited_perms,
        inherited_contracts,
        std::sync::Arc::clone(&done),
        None,
    );
    let id = {
        let mut table = thread_table().lock().unwrap_or_else(|e| e.into_inner());
        let id = table.0;
        table.0 = table.0.saturating_add(1);
        table.1.insert(id, ThreadEntry { handle, done });
        id
    };
    THREAD_SCOPES.with(|cell| {
        if let Some(top) = cell.borrow_mut().last_mut() {
            top.push(id);
        }
    });
    id
}

/// Wait for a spawned thread handle returned by `krell_rt_spawn` to finish.
#[no_mangle]
pub extern "C" fn krell_rt_join(id: i64) {
    let entry = {
        let mut table = thread_table().lock().unwrap_or_else(|e| e.into_inner());
        table.1.remove(&id)
    };
    if let Some(e) = entry {
        if e.handle.join().is_err() {
            eprintln!("runtime error: spawned thread panicked");
            std::process::exit(1);
        }
    }
}

/// Run `entry` inside a structured concurrency scope.
/// Every thread spawned via `krell_rt_spawn` directly inside `entry` is
/// deterministically joined when `entry` returns (or unwinds), so child
/// threads cannot outlive the scope.
#[no_mangle]
pub extern "C" fn krell_rt_scope(entry: extern "C" fn()) {
    ensure_tls_call_state();
    THREAD_SCOPES.with(|cell| cell.borrow_mut().push(Vec::new()));
    let _guard = ScopeGuard;
    entry();
}

/// Run `a` (index `0`) and `b` (index `1`) concurrently with inherited
/// `@allow` and `@limit` budgets. Returns the index of whichever finishes
/// first (`0` or `1`) after deterministically joining BOTH threads so neither
/// can outlive the `race` call.
#[no_mangle]
pub extern "C" fn krell_rt_race(a: extern "C" fn(), b: extern "C" fn()) -> i64 {
    ensure_tls_call_state();
    let inherited_perms: Vec<PermFrame> = THREAD_PERMS.with(|cell| cell.borrow().clone());
    let inherited_contracts: Vec<SharedContract> =
        THREAD_CONTRACTS.with(|cell| cell.borrow().clone());
    let state = std::sync::Arc::new((Mutex::new(None::<i64>), std::sync::Condvar::new()));
    let done_a = std::sync::Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let done_b = std::sync::Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let ha = spawn_with_inherited_state(
        a as usize,
        inherited_perms.clone(),
        inherited_contracts.clone(),
        done_a,
        Some((0, std::sync::Arc::clone(&state))),
    );
    let hb = spawn_with_inherited_state(
        b as usize,
        inherited_perms,
        inherited_contracts,
        done_b,
        Some((1, std::sync::Arc::clone(&state))),
    );
    let winner = {
        let (lock, cvar) = &*state;
        let mut w = lock.lock().unwrap_or_else(|e| e.into_inner());
        while w.is_none() {
            w = cvar.wait(w).unwrap_or_else(|e| e.into_inner());
        }
        w.unwrap_or(0)
    };
    let ra = ha.join();
    let rb = hb.join();
    if ra.is_err() || rb.is_err() {
        eprintln!("runtime error: raced thread panicked");
        std::process::exit(1);
    }
    winner
}

/// Wait up to `timeout_ms` milliseconds for thread `id` to finish.
/// Returns `1` (`true`) if the thread completed (and was joined) or was
/// already joined; returns `0` (`false`) if the timeout elapsed (the handle
/// remains tracked for a later `join` or enclosing `scope` exit).
/// Negative `timeout_ms` sets `*err_out` to an error string handle.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_join_timeout(id: i64, timeout_ms: i64, err_out: *mut i64) -> i64 {
    if !err_out.is_null() {
        *err_out = 0;
    }
    if timeout_ms < 0 {
        if !err_out.is_null() {
            let eh = with_store(|s| {
                s.insert(HeapObj::Str(
                    "join_timeout: timeout_ms must be >= 0".to_string(),
                ))
            });
            *err_out = eh;
        }
        return 0;
    }
    let done = {
        let table = thread_table().lock().unwrap_or_else(|e| e.into_inner());
        table.1.get(&id).map(|e| std::sync::Arc::clone(&e.done))
    };
    let Some(done) = done else {
        return 1;
    };
    let finished = {
        let (lock, cvar) = &*done;
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms as u64);
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        while !*guard {
            let now = std::time::Instant::now();
            if now >= deadline {
                break;
            }
            let (g, _) = cvar
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            guard = g;
        }
        *guard
    };
    if finished {
        krell_rt_join(id);
        1
    } else {
        0
    }
}

// ---------- Reference counting ----------

#[no_mangle]
pub extern "C" fn krell_rt_retain(h: i64) {
    with_store(|s| s.retain(h));
}

#[no_mangle]
pub extern "C" fn krell_rt_release(h: i64) {
    with_store(|s| s.release(h));
}

#[no_mangle]
pub extern "C" fn krell_rt_live_count() -> i64 {
    with_store(|s| s.live_count())
}

/// Reclaim unreachable reference cycles and return the number of objects freed.
#[no_mangle]
pub extern "C" fn krell_rt_collect_cycles() -> i64 {
    with_store(|s| s.collect_cycles())
}

#[no_mangle]
pub extern "C" fn krell_rt_sha256(s_h: i64) -> i64 {
    with_store(|s| {
        let input = s.get_str(s_h).unwrap_or_default();
        s.release(s_h);
        let hex = crypto_util::sha256_hex(&input);
        s.insert(HeapObj::Str(hex))
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_hmac_sha256(key_h: i64, msg_h: i64) -> i64 {
    with_store(|s| {
        let key = s.get_str(key_h).unwrap_or_default();
        let msg = s.get_str(msg_h).unwrap_or_default();
        s.release(key_h);
        s.release(msg_h);
        let hex = crypto_util::hmac_sha256_hex(&key, &msg);
        s.insert(HeapObj::Str(hex))
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_base64_encode(s_h: i64) -> i64 {
    with_store(|s| {
        let input = s.get_str(s_h).unwrap_or_default();
        s.release(s_h);
        let encoded = crypto_util::base64_encode(input.as_bytes());
        s.insert(HeapObj::Str(encoded))
    })
}

/// Decode Base64 to UTF-8 string. Writes error handle to `*err_out` on invalid input.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_base64_decode(s_h: i64, err_out: *mut i64) -> i64 {
    with_store(|s| {
        let input = s.get_str(s_h).unwrap_or_default();
        s.release(s_h);
        match crypto_util::base64_decode_utf8(&input) {
            Ok(decoded) => {
                if !err_out.is_null() {
                    unsafe { *err_out = 0 };
                }
                s.insert(HeapObj::Str(decoded))
            }
            Err(msg) => {
                if !err_out.is_null() {
                    let eh = s.insert(HeapObj::Str(msg));
                    unsafe { *err_out = eh };
                }
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_format_time_iso(epoch_ms: i64) -> i64 {
    with_store(|s| {
        let formatted = crypto_util::format_iso_utc(epoch_ms);
        s.insert(HeapObj::Str(formatted))
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_gc_stats() -> i64 {
    with_store(|s| {
        let tel = s.gc_telemetry();
        let live = s.live_count();
        let m = s.insert(HeapObj::Map {
            key_kind: ValKind::Heap,
            val_kind: ValKind::Int,
            entries: Vec::new(),
            index: HashMap::new(),
            live: 0,
        });
        let pairs: [(&str, i64); 9] = [
            ("live", live),
            ("runs", tel.runs as i64),
            ("examined", tel.examined_total as i64),
            ("freed", tel.freed_total as i64),
            ("last_freed", tel.last_freed as i64),
            ("skipped", tel.skipped_single_flight as i64),
            ("threshold", tel.threshold as i64),
            ("allocs_since_gc", tel.allocs_since_gc as i64),
            ("last_pause_us", (tel.last_pause_ns / 1000) as i64),
        ];
        for (k, v) in pairs {
            let kh = s.insert(HeapObj::Str(k.to_string()));
            s.map_set_inner(m, kh, v, true, false);
        }
        m
    })
}

// ---------- Milestone 7 Stage 7.1: CLI, OS & Directory stdlib ----------

/// Returns command-line arguments as a `[string]` array.
#[no_mangle]
pub extern "C" fn krell_rt_args() -> i64 {
    let items: Vec<String> = std::env::args().collect();
    with_store(|s| {
        let handles: Vec<i64> = items
            .into_iter()
            .map(|arg| s.insert(HeapObj::Str(arg)))
            .collect();
        s.insert(HeapObj::Array {
            elem_kind: ValKind::Heap,
            items: handles,
        })
    })
}

fn push_csv_row(s: &sharded::ShardedStore, row: Vec<String>, row_handles: &mut Vec<i64>) {
    let col_handles: Vec<i64> = row.into_iter().map(|c| s.insert(HeapObj::Str(c))).collect();
    let rh = s.insert(HeapObj::Array {
        elem_kind: ValKind::Heap,
        items: col_handles,
    });
    row_handles.push(rh);
}

/// Parse RFC-4180-style CSV text into `[[string]]`, inserting rows incrementally
/// so `@limit(memory)` and `@limit(steps)` apply while parsing.
#[no_mangle]
pub extern "C" fn krell_rt_csv_parse(text_h: i64) -> i64 {
    let text = with_store(|s| {
        let t = s.get_str(text_h).unwrap_or_default();
        s.release(text_h);
        t
    });
    let mut row_handles: Vec<i64> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut in_quotes = false;
    let mut saw_any = false;
    let mut char_steps: usize = 0;

    while let Some(ch) = chars.next() {
        char_steps += 1;
        if char_steps.is_multiple_of(64) {
            charge_builtin_step();
        }
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' if field.is_empty() => {
                    in_quotes = true;
                    saw_any = true;
                }
                ',' => {
                    row.push(std::mem::take(&mut field));
                    saw_any = true;
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    charge_builtin_step();
                    let finished = std::mem::take(&mut row);
                    with_store(|s| push_csv_row(s, finished, &mut row_handles));
                    saw_any = false;
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    charge_builtin_step();
                    let finished = std::mem::take(&mut row);
                    with_store(|s| push_csv_row(s, finished, &mut row_handles));
                    saw_any = false;
                }
                other => {
                    field.push(other);
                    saw_any = true;
                }
            }
        }
    }
    if saw_any || !field.is_empty() || !row.is_empty() {
        row.push(field);
        charge_builtin_step();
        with_store(|s| push_csv_row(s, row, &mut row_handles));
    }
    with_store(|s| {
        s.insert(HeapObj::Array {
            elem_kind: ValKind::Heap,
            items: row_handles,
        })
    })
}

const MAX_REGEX_TOKENS: usize = 512;

#[derive(Clone, PartialEq)]
enum RxAtom {
    Any,
    Lit(char),
    Digit,
    Word,
    Space,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

#[derive(Clone, PartialEq)]
enum RxQuant {
    One,
    ZeroOrMore,
    OneOrMore,
    Optional,
}

#[derive(Clone)]
struct RxToken {
    atom: RxAtom,
    quant: RxQuant,
}

fn rx_compile(pat: &str) -> (bool, bool, Vec<RxToken>) {
    let chars: Vec<char> = pat.chars().collect();
    let mut i = 0;
    let anchored_start = if chars.get(i) == Some(&'^') {
        i += 1;
        true
    } else {
        false
    };
    let mut anchored_end = false;
    let mut end = chars.len();
    if end > i && chars[end - 1] == '$' {
        // Count preceding backslashes to avoid treating `\$` as anchor.
        let mut bs = 0;
        let mut j = end - 1;
        while j > i && chars[j - 1] == '\\' {
            bs += 1;
            j -= 1;
        }
        if bs % 2 == 0 {
            anchored_end = true;
            end -= 1;
        }
    }
    let mut tokens: Vec<RxToken> = Vec::new();
    while i < end {
        let atom = match chars[i] {
            '.' => {
                i += 1;
                RxAtom::Any
            }
            '\\' => {
                i += 1;
                let c = chars.get(i).copied().unwrap_or('\\');
                if i < end {
                    i += 1;
                }
                match c {
                    'd' => RxAtom::Digit,
                    'w' => RxAtom::Word,
                    's' => RxAtom::Space,
                    other => RxAtom::Lit(other),
                }
            }
            '[' => {
                i += 1;
                let negated = if i < end && chars[i] == '^' {
                    i += 1;
                    true
                } else {
                    false
                };
                let mut ranges = Vec::new();
                while i < end && chars[i] != ']' {
                    let lo = if chars[i] == '\\' && i + 1 < end {
                        i += 1;
                        let c = chars[i];
                        i += 1;
                        c
                    } else {
                        let c = chars[i];
                        i += 1;
                        c
                    };
                    if i + 1 < end && chars[i] == '-' && chars[i + 1] != ']' {
                        i += 1;
                        let hi = chars[i];
                        i += 1;
                        ranges.push((lo, hi));
                    } else {
                        ranges.push((lo, lo));
                    }
                }
                if i < end && chars[i] == ']' {
                    i += 1;
                }
                RxAtom::Class { negated, ranges }
            }
            c => {
                i += 1;
                RxAtom::Lit(c)
            }
        };
        let quant = if i < end {
            match chars[i] {
                '*' => {
                    i += 1;
                    RxQuant::ZeroOrMore
                }
                '+' => {
                    i += 1;
                    RxQuant::OneOrMore
                }
                '?' => {
                    i += 1;
                    RxQuant::Optional
                }
                _ => RxQuant::One,
            }
        } else {
            RxQuant::One
        };
        // Collapse adjacent duplicate `*` atoms (e.g. `a*a*a*` -> `a*`).
        let is_dup_star = quant == RxQuant::ZeroOrMore
            && tokens
                .last()
                .is_some_and(|prev| prev.quant == RxQuant::ZeroOrMore && prev.atom == atom);
        if !is_dup_star {
            if tokens.len() >= MAX_REGEX_TOKENS {
                let (file, line) = current_call_loc();
                eprintln!(
                    "runtime error at {file}:{line}\n  regex pattern too complex (max {MAX_REGEX_TOKENS} tokens)"
                );
                print_stack_trace();
                std::process::exit(1);
            }
            tokens.push(RxToken { atom, quant });
        }
    }
    (anchored_start, anchored_end, tokens)
}

fn rx_atom_matches(atom: &RxAtom, ch: char) -> bool {
    match atom {
        RxAtom::Any => ch != '\n',
        RxAtom::Lit(c) => ch == *c,
        RxAtom::Digit => ch.is_ascii_digit(),
        RxAtom::Word => ch.is_ascii_alphanumeric() || ch == '_',
        RxAtom::Space => ch.is_whitespace(),
        RxAtom::Class { negated, ranges } => {
            let hit = ranges.iter().any(|(lo, hi)| ch >= *lo && ch <= *hi);
            if *negated {
                !hit
            } else {
                hit
            }
        }
    }
}

const MAX_REGEX_MEMO: usize = 2_000_000;

struct RxCtx<'a> {
    tokens: &'a [RxToken],
    text: &'a [char],
    anchored_end: bool,
    budget: usize,
    seen: Option<Vec<bool>>,
    stride: usize,
}

fn rx_match_from(ctx: &mut RxCtx<'_>, tok_idx: usize, ti: usize) -> Option<usize> {
    let key = tok_idx * ctx.stride + ti;
    if let Some(ref s) = ctx.seen {
        if s[key] {
            return None;
        }
    }
    if ctx.budget == 0 {
        return None;
    }
    ctx.budget -= 1;
    charge_builtin_step();
    let Some(tok) = ctx.tokens.get(tok_idx) else {
        return if !ctx.anchored_end || ti == ctx.text.len() {
            Some(ti)
        } else {
            if let Some(ref mut s) = ctx.seen {
                s[key] = true;
            }
            None
        };
    };
    let next_idx = tok_idx + 1;
    let res = match tok.quant {
        RxQuant::One => {
            if ti < ctx.text.len() && rx_atom_matches(&tok.atom, ctx.text[ti]) {
                rx_match_from(ctx, next_idx, ti + 1)
            } else {
                None
            }
        }
        RxQuant::Optional => {
            if ti < ctx.text.len() && rx_atom_matches(&tok.atom, ctx.text[ti]) {
                if let Some(end) = rx_match_from(ctx, next_idx, ti + 1) {
                    return Some(end);
                }
            }
            rx_match_from(ctx, next_idx, ti)
        }
        RxQuant::ZeroOrMore => {
            let mut max = ti;
            while max < ctx.text.len() && rx_atom_matches(&tok.atom, ctx.text[max]) {
                max += 1;
            }
            let mut found = None;
            for k in (ti..=max).rev() {
                if let Some(end) = rx_match_from(ctx, next_idx, k) {
                    found = Some(end);
                    break;
                }
            }
            found
        }
        RxQuant::OneOrMore => {
            let mut max = ti;
            while max < ctx.text.len() && rx_atom_matches(&tok.atom, ctx.text[max]) {
                max += 1;
            }
            if max == ti {
                None
            } else {
                let mut found = None;
                for k in (ti + 1..=max).rev() {
                    if let Some(end) = rx_match_from(ctx, next_idx, k) {
                        found = Some(end);
                        break;
                    }
                }
                found
            }
        }
    };
    if res.is_none() {
        if let Some(ref mut s) = ctx.seen {
            s[key] = true;
        }
    }
    res
}

fn rx_is_match(pattern: &str, text: &str) -> bool {
    let (anc_s, anc_e, tokens) = rx_compile(pattern);
    let chars: Vec<char> = text.chars().collect();
    let stride = chars.len() + 1;
    let memo_len = (tokens.len() + 1).saturating_mul(stride);
    let seen = if memo_len <= MAX_REGEX_MEMO {
        Some(vec![false; memo_len])
    } else {
        None
    };
    let max_start = if anc_s { 0 } else { chars.len() };
    let mut ctx = RxCtx {
        tokens: &tokens,
        text: &chars,
        anchored_end: anc_e,
        budget: 100_000,
        seen,
        stride,
    };
    for start in 0..=max_start {
        if rx_match_from(&mut ctx, 0, start).is_some() {
            return true;
        }
    }
    false
}

fn rx_replace_all(pattern: &str, text: &str, replacement: &str) -> String {
    let (anc_s, anc_e, tokens) = rx_compile(pattern);
    let chars: Vec<char> = text.chars().collect();
    let stride = chars.len() + 1;
    let memo_len = (tokens.len() + 1).saturating_mul(stride);
    let seen = if memo_len <= MAX_REGEX_MEMO {
        Some(vec![false; memo_len])
    } else {
        None
    };
    let mut out = String::new();
    let mut i = 0usize;
    let mut ctx = RxCtx {
        tokens: &tokens,
        text: &chars,
        anchored_end: anc_e,
        budget: 100_000,
        seen,
        stride,
    };
    while i <= chars.len() {
        charge_builtin_step();
        if i > 0 && anc_s {
            for &c in &chars[i..] {
                out.push(c);
            }
            break;
        }
        if let Some(end) = rx_match_from(&mut ctx, 0, i) {
            out.push_str(replacement);
            if end == i {
                if i < chars.len() {
                    out.push(chars[i]);
                }
                i += 1;
            } else {
                i = end;
            }
            if anc_s {
                for &c in &chars[i..] {
                    out.push(c);
                }
                break;
            }
        } else {
            if i < chars.len() {
                out.push(chars[i]);
            }
            i += 1;
        }
    }
    out
}

/// Test whether `pattern` matches anywhere in `text` (supports `. ^ $ * + ? [...] \d \w \s`).
#[no_mangle]
pub extern "C" fn krell_rt_regex_match(pat_h: i64, text_h: i64) -> i64 {
    let (pat, text) = with_store(|s| {
        let p = s.get_str(pat_h).unwrap_or_default();
        let t = s.get_str(text_h).unwrap_or_default();
        s.release(pat_h);
        s.release(text_h);
        (p, t)
    });
    if rx_is_match(&pat, &text) {
        1
    } else {
        0
    }
}

/// Replace all matches of `pattern` in `text` with `replacement`.
#[no_mangle]
pub extern "C" fn krell_rt_regex_replace(pat_h: i64, text_h: i64, repl_h: i64) -> i64 {
    let (pat, text, repl) = with_store(|s| {
        let p = s.get_str(pat_h).unwrap_or_default();
        let t = s.get_str(text_h).unwrap_or_default();
        let r = s.get_str(repl_h).unwrap_or_default();
        s.release(pat_h);
        s.release(text_h);
        s.release(repl_h);
        (p, t, r)
    });
    let out = rx_replace_all(&pat, &text, &repl);
    with_store(|s| s.insert(HeapObj::Str(out)))
}

/// Reads an environment variable by name, writing a friendly error to `err_out` if unset.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_env(name_h: i64, err_out: *mut i64) -> i64 {
    let name = with_store(|s| {
        let n = s.get_str(name_h).unwrap_or_default();
        s.release(name_h);
        n
    });
    match std::env::var(&name) {
        Ok(val) => {
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
            with_store(|s| s.insert(HeapObj::Str(val)))
        }
        Err(_) => {
            if !err_out.is_null() {
                let eh = with_store(|s| {
                    s.insert(HeapObj::Str(format!(
                        "environment variable '{name}' is not set"
                    )))
                });
                unsafe { *err_out = eh };
            }
            0
        }
    }
}

/// Returns current Unix timestamp in milliseconds.
#[no_mangle]
pub extern "C" fn krell_rt_time_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Sleeps the current thread for `ms` milliseconds (`ms <= 0` is a no-op).
#[no_mangle]
pub extern "C" fn krell_rt_sleep(ms: i64) {
    if ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(ms as u64));
    }
}

/// Lists sorted entry names in `path_h`, enforcing `@allow(fs.read)`.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_list_dir(path_h: i64, err_out: *mut i64) -> i64 {
    let (path, denied) = with_store(|s| {
        let p = s.get_str(path_h).unwrap_or_default();
        let d = s.check_fs_perm(&p, false).err();
        s.release(path_h);
        (p, d)
    });
    if let Some(msg) = denied {
        if !err_out.is_null() {
            let eh = with_store(|s| s.insert(HeapObj::Str(msg)));
            unsafe { *err_out = eh };
        }
        return 0;
    }
    match std::fs::read_dir(&path) {
        Ok(rd) => {
            let mut names = Vec::new();
            for entry in rd.flatten() {
                if let Some(n) = entry.file_name().to_str() {
                    names.push(n.to_string());
                }
            }
            names.sort();
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
            with_store(|s| {
                let handles: Vec<i64> = names
                    .into_iter()
                    .map(|n| s.insert(HeapObj::Str(n)))
                    .collect();
                s.insert(HeapObj::Array {
                    elem_kind: ValKind::Heap,
                    items: handles,
                })
            })
        }
        Err(e) => {
            if !err_out.is_null() {
                let eh = with_store(|s| {
                    s.insert(HeapObj::Str(format!("cannot list directory '{path}': {e}")))
                });
                unsafe { *err_out = eh };
            }
            0
        }
    }
}

/// Creates directory `path_h` and any missing parent directories, enforcing `@allow(fs.write)`.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_make_dir(path_h: i64, err_out: *mut i64) {
    let (path, denied) = with_store(|s| {
        let p = s.get_str(path_h).unwrap_or_default();
        let d = s.check_fs_perm(&p, true).err();
        s.release(path_h);
        (p, d)
    });
    if let Some(msg) = denied {
        if !err_out.is_null() {
            let eh = with_store(|s| s.insert(HeapObj::Str(msg)));
            unsafe { *err_out = eh };
        }
        return;
    }
    match std::fs::create_dir_all(&path) {
        Ok(()) => {
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
        }
        Err(e) => {
            if !err_out.is_null() {
                let eh = with_store(|s| {
                    s.insert(HeapObj::Str(format!(
                        "cannot create directory '{path}': {e}"
                    )))
                });
                unsafe { *err_out = eh };
            }
        }
    }
}

/// Deletes file `path_h`, enforcing `@allow(fs.write)`.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_delete_file(path_h: i64, err_out: *mut i64) {
    let (path, denied) = with_store(|s| {
        let p = s.get_str(path_h).unwrap_or_default();
        let d = s.check_fs_perm(&p, true).err();
        s.release(path_h);
        (p, d)
    });
    if let Some(msg) = denied {
        if !err_out.is_null() {
            let eh = with_store(|s| s.insert(HeapObj::Str(msg)));
            unsafe { *err_out = eh };
        }
        return;
    }
    match std::fs::remove_file(&path) {
        Ok(()) => {
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
        }
        Err(e) => {
            if !err_out.is_null() {
                let eh = with_store(|s| {
                    s.insert(HeapObj::Str(format!("cannot delete file '{path}': {e}")))
                });
                unsafe { *err_out = eh };
            }
        }
    }
}

#[cfg(not(all(windows, target_env = "gnu")))]
fn http_request(method: &str, url: &str, body: Option<&str>) -> Result<String, String> {
    use std::time::Duration;

    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(format!(
            "unsupported URL '{url}' (expected http:// or https://)"
        ));
    }

    let agent = ureq::AgentBuilder::new()
        .timeout_read(Duration::from_secs(10))
        .timeout_write(Duration::from_secs(10))
        .timeout_connect(Duration::from_secs(10))
        .build();

    let resp = match method {
        "POST" => agent
            .post(url)
            .set("Content-Type", "text/plain; charset=utf-8")
            .send_string(body.unwrap_or("")),
        _ => agent.get(url).call(),
    };

    match resp {
        Ok(r) => r
            .into_string()
            .map_err(|e| format!("HTTP read failed: {e}")),
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            if text.is_empty() {
                Err(format!("HTTP error {code}"))
            } else {
                Ok(text)
            }
        }
        Err(ureq::Error::Transport(t)) => Err(format!("HTTP request failed: {t}")),
    }
}

#[cfg(all(windows, target_env = "gnu"))]
fn http_request(method: &str, url: &str, body: Option<&str>) -> Result<String, String> {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    let Some(rest) = url.strip_prefix("http://") else {
        return Err(format!(
            "unsupported URL '{url}' (HTTPS requires the windows-msvc build with native-tls)"
        ));
    };
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if host_port.is_empty() {
        return Err(format!("invalid URL '{url}': missing host"));
    }
    let (host, addr) = if host_port.contains(':') {
        (host_port, host_port.to_string())
    } else {
        (host_port, format!("{host_port}:80"))
    };

    let mut stream =
        TcpStream::connect(&addr).map_err(|e| format!("cannot connect to '{addr}': {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let req = if let Some(b) = body {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        )
    } else {
        format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
    };
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("HTTP send failed: {e}"))?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("HTTP read failed: {e}"))?;
    let text = String::from_utf8_lossy(&raw);
    let body_text = if let Some(idx) = text.find("\r\n\r\n") {
        &text[idx + 4..]
    } else if let Some(idx) = text.find("\n\n") {
        &text[idx + 2..]
    } else {
        &text[..]
    };
    Ok(body_text.to_string())
}

enum NetHandle {
    Listener(std::net::TcpListener),
    Stream(std::net::TcpStream),
}

struct NetTable {
    next_id: i64,
    handles: HashMap<i64, NetHandle>,
}

fn with_net<R>(f: impl FnOnce(&mut NetTable) -> R) -> R {
    static TABLE: OnceLock<Mutex<NetTable>> = OnceLock::new();
    let lock = TABLE.get_or_init(|| {
        Mutex::new(NetTable {
            next_id: 1,
            handles: HashMap::new(),
        })
    });
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

unsafe fn set_err(err_out: *mut i64, msg: String) {
    if !err_out.is_null() {
        let eh = with_store(|s| s.insert(HeapObj::Str(msg)));
        unsafe { *err_out = eh };
    }
}

/// Bind a TCP listener on `addr` (e.g. `"127.0.0.1:8080"`), enforcing `@allow(net: ...)`.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_tcp_listen(addr_h: i64, err_out: *mut i64) -> i64 {
    let (addr, denied) = with_store(|s| {
        let a = s.get_str(addr_h).unwrap_or_default();
        let d = s.check_net_perm(&format!("tcp://{a}")).err();
        s.release(addr_h);
        (a, d)
    });
    if let Some(msg) = denied {
        set_err(err_out, msg);
        return 0;
    }
    match std::net::TcpListener::bind(&addr) {
        Ok(listener) => {
            clear_err(err_out);
            with_net(|t| {
                let id = t.next_id;
                t.next_id += 1;
                t.handles.insert(id, NetHandle::Listener(listener));
                id
            })
        }
        Err(e) => {
            set_err(err_out, format!("tcp_listen '{addr}' failed: {e}"));
            0
        }
    }
}

/// Accept a single incoming TCP connection on `listener_id`.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_tcp_accept(listener_id: i64, err_out: *mut i64) -> i64 {
    let listener = with_net(|t| match t.handles.get(&listener_id) {
        Some(NetHandle::Listener(l)) => l.try_clone().ok(),
        _ => None,
    });
    let Some(listener) = listener else {
        set_err(
            err_out,
            format!("tcp_accept: invalid listener handle {listener_id}"),
        );
        return 0;
    };
    match listener.accept() {
        Ok((stream, _)) => {
            clear_err(err_out);
            with_net(|t| {
                let id = t.next_id;
                t.next_id += 1;
                t.handles.insert(id, NetHandle::Stream(stream));
                id
            })
        }
        Err(e) => {
            set_err(err_out, format!("tcp_accept failed: {e}"));
            0
        }
    }
}

/// Read up to 64 KB of UTF-8 text from a TCP stream handle.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_tcp_read(stream_id: i64, err_out: *mut i64) -> i64 {
    let stream = with_net(|t| match t.handles.get(&stream_id) {
        Some(NetHandle::Stream(s)) => s.try_clone().ok(),
        _ => None,
    });
    let Some(mut stream) = stream else {
        set_err(
            err_out,
            format!("tcp_read: invalid stream handle {stream_id}"),
        );
        return 0;
    };
    let mut buf = vec![0u8; 65536];
    match std::io::Read::read(&mut stream, &mut buf) {
        Ok(n) => {
            clear_err(err_out);
            let text = String::from_utf8_lossy(&buf[..n]).into_owned();
            with_store(|s| s.insert(HeapObj::Str(text)))
        }
        Err(e) => {
            set_err(err_out, format!("tcp_read failed: {e}"));
            0
        }
    }
}

/// Write a UTF-8 string to a TCP stream handle and flush.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_tcp_write(stream_id: i64, data_h: i64, err_out: *mut i64) {
    let data = with_store(|s| {
        let d = s.get_str(data_h).unwrap_or_default();
        s.release(data_h);
        d
    });
    let stream = with_net(|t| match t.handles.get(&stream_id) {
        Some(NetHandle::Stream(s)) => s.try_clone().ok(),
        _ => None,
    });
    let Some(mut stream) = stream else {
        set_err(
            err_out,
            format!("tcp_write: invalid stream handle {stream_id}"),
        );
        return;
    };
    if let Err(e) = std::io::Write::write_all(&mut stream, data.as_bytes())
        .and_then(|_| std::io::Write::flush(&mut stream))
    {
        set_err(err_out, format!("tcp_write failed: {e}"));
    } else {
        clear_err(err_out);
    }
}

/// Close a TCP listener or stream handle.
#[no_mangle]
pub extern "C" fn krell_rt_tcp_close(handle_id: i64) {
    with_net(|t| {
        t.handles.remove(&handle_id);
    });
}

/// Serve a simple HTTP/1.1 `200 OK text/plain` response on `addr`.
/// `max_requests == 0` runs forever; `> 0` handles that many requests and returns.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_http_serve(
    addr_h: i64,
    body_h: i64,
    max_requests: i64,
    err_out: *mut i64,
) {
    let (addr, body, denied) = with_store(|s| {
        let a = s.get_str(addr_h).unwrap_or_default();
        let b = s.get_str(body_h).unwrap_or_default();
        let d = s.check_net_perm(&format!("http://{a}")).err();
        s.release(addr_h);
        s.release(body_h);
        (a, b, d)
    });
    if let Some(msg) = denied {
        set_err(err_out, msg);
        return;
    }
    let listener = match std::net::TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => {
            set_err(err_out, format!("http_serve '{addr}' failed: {e}"));
            return;
        }
    };
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut handled = 0i64;
    loop {
        match listener.accept() {
            Ok((mut sock, _)) => {
                let mut req_buf = [0u8; 4096];
                let _ = std::io::Read::read(&mut sock, &mut req_buf);
                let _ = std::io::Write::write_all(&mut sock, resp.as_bytes());
                let _ = std::io::Write::flush(&mut sock);
                let _ = sock.shutdown(std::net::Shutdown::Write);
                handled += 1;
                if max_requests > 0 && handled >= max_requests {
                    break;
                }
            }
            Err(e) => {
                set_err(err_out, format!("http_serve accept failed: {e}"));
                return;
            }
        }
    }
    clear_err(err_out);
}

/// Performs an HTTP/1.1 GET request (`http://` only), enforcing `@allow(net: ...)`.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_http_get(url_h: i64, err_out: *mut i64) -> i64 {
    let (url, denied) = with_store(|s| {
        let u = s.get_str(url_h).unwrap_or_default();
        let d = s.check_net_perm(&u).err();
        s.release(url_h);
        (u, d)
    });
    if let Some(msg) = denied {
        if !err_out.is_null() {
            let eh = with_store(|s| s.insert(HeapObj::Str(msg)));
            unsafe { *err_out = eh };
        }
        return 0;
    }
    if is_test_mode() {
        let mocked = test_mocks()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .http
            .get(&url)
            .cloned();
        if let Some(resp) = mocked {
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
            return with_store(|s| s.insert(HeapObj::Str(resp)));
        }
    }
    match http_request("GET", &url, None) {
        Ok(resp) => {
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
            with_store(|s| s.insert(HeapObj::Str(resp)))
        }
        Err(msg) => {
            if !err_out.is_null() {
                let eh = with_store(|s| s.insert(HeapObj::Str(msg)));
                unsafe { *err_out = eh };
            }
            0
        }
    }
}

#[derive(Default)]
struct TestMocks {
    fs: HashMap<String, String>,
    http: HashMap<String, String>,
}

static TEST_MOCKS: OnceLock<Mutex<TestMocks>> = OnceLock::new();

#[inline]
fn is_test_mode() -> bool {
    std::env::var_os("KRELL_TEST_MODE").is_some_and(|v| v == "1")
}

fn test_mocks() -> &'static Mutex<TestMocks> {
    TEST_MOCKS.get_or_init(|| Mutex::new(TestMocks::default()))
}

fn require_test_mode(name: &str) {
    if !is_test_mode() {
        eprintln!(
            "runtime error: '{name}' is only available inside `krell test` runs (KRELL_TEST_MODE=1)"
        );
        std::process::exit(1);
    }
}

/// Register an in-memory mock file for `krell test` runs.
#[no_mangle]
pub extern "C" fn krell_rt_mock_fs(path_h: i64, content_h: i64) {
    let (path, content) = with_store(|s| {
        let p = s.get_str(path_h).unwrap_or_default();
        let c = s.get_str(content_h).unwrap_or_default();
        s.release(path_h);
        s.release(content_h);
        (p, c)
    });
    require_test_mode("mock_fs");
    let mut mocks = test_mocks().lock().unwrap_or_else(|e| e.into_inner());
    mocks.fs.insert(path, content);
}

/// Register an in-memory mock HTTP response for `krell test` runs.
#[no_mangle]
pub extern "C" fn krell_rt_mock_http(url_h: i64, resp_h: i64) {
    let (url, resp) = with_store(|s| {
        let u = s.get_str(url_h).unwrap_or_default();
        let r = s.get_str(resp_h).unwrap_or_default();
        s.release(url_h);
        s.release(resp_h);
        (u, r)
    });
    require_test_mode("mock_http");
    let mut mocks = test_mocks().lock().unwrap_or_else(|e| e.into_inner());
    mocks.http.insert(url, resp);
}

/// Clear all registered in-memory `fs` and `http` test mocks.
#[no_mangle]
pub extern "C" fn krell_rt_mock_reset() {
    require_test_mode("mock_reset");
    let mut mocks = test_mocks().lock().unwrap_or_else(|e| e.into_inner());
    mocks.fs.clear();
    mocks.http.clear();
}

// ---------- Deterministic property-based testing helpers ----------

const DEFAULT_PROP_SEED: u64 = 0x5EED_CAFE_1234_5678;

#[inline]
fn ensure_prop_rng() {
    if !PROP_RNG_INIT.with(|c| c.get()) {
        let seed = std::env::var("KRELL_TEST_SEED")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_PROP_SEED);
        PROP_RNG_SEED.with(|c| c.set(seed));
        PROP_RNG_STATE.with(|c| c.set(seed));
        PROP_RNG_INIT.with(|c| c.set(true));
    }
}

#[inline]
fn prop_next_u64() -> u64 {
    ensure_prop_rng();
    let mut x = PROP_RNG_STATE.with(|c| c.get());
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    PROP_RNG_STATE.with(|c| c.set(x));
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[inline]
fn prop_range_i64(min: i64, max: i64) -> i64 {
    let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
    let span = (hi as i128 - lo as i128) as u128;
    if span == u128::MAX {
        return prop_next_u64() as i64;
    }
    let width = span + 1;
    let offset = (prop_next_u64() as u128) % width;
    (lo as i128 + offset as i128) as i64
}

/// Set the deterministic seed for property-based test generators on this thread.
#[no_mangle]
pub extern "C" fn krell_rt_prop_seed(seed: i64) {
    let s = seed as u64;
    PROP_RNG_SEED.with(|c| c.set(s));
    PROP_RNG_STATE.with(|c| c.set(s));
    PROP_RNG_INIT.with(|c| c.set(true));
}

/// Generate a deterministic `int` in `[min, max]`.
#[no_mangle]
pub extern "C" fn krell_rt_prop_int(min: i64, max: i64) -> i64 {
    prop_range_i64(min, max)
}

/// Generate a deterministic `float` in `[min, max]`.
#[no_mangle]
pub extern "C" fn krell_rt_prop_float(min: f64, max: f64) -> f64 {
    let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
    if !lo.is_finite() || !hi.is_finite() {
        return lo;
    }
    let unit = ((prop_next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
    lo + unit * (hi - lo)
}

/// Generate a deterministic `bool` (`0` or `1`).
#[no_mangle]
pub extern "C" fn krell_rt_prop_bool() -> i64 {
    (prop_next_u64() & 1) as i64
}

/// Generate a deterministic printable ASCII `string` of length `0..=max_len.clamp(0, 256)`.
#[no_mangle]
pub extern "C" fn krell_rt_prop_string(max_len: i64) -> i64 {
    let cap = max_len.clamp(0, 256);
    let len = prop_range_i64(0, cap) as usize;
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        let ch = (b' ' + (prop_next_u64() % 95) as u8) as char;
        out.push(ch);
    }
    with_store(|s| s.insert(HeapObj::Str(out)))
}

/// Generate a deterministic `[int]` array of length `0..=max_len.clamp(0, 128)` with values in `[min, max]`.
#[no_mangle]
pub extern "C" fn krell_rt_prop_int_array(max_len: i64, min: i64, max: i64) -> i64 {
    let cap = max_len.clamp(0, 128);
    let len = prop_range_i64(0, cap) as usize;
    let mut elems = Vec::with_capacity(len);
    for _ in 0..len {
        elems.push(prop_range_i64(min, max));
    }
    with_store(|s| {
        s.insert(HeapObj::Array {
            elem_kind: ValKind::Int,
            items: elems,
        })
    })
}

fn shrink_int_counterexample(
    mut failing: i64,
    lo: i64,
    hi: i64,
    pred: extern "C" fn(i64) -> i64,
) -> i64 {
    // Prefer shrinking toward 0 (clamped to [lo, hi]).
    let target = 0i64.clamp(lo, hi);
    let mut passing = target;
    if pred(passing) == 0 {
        return passing;
    }
    // Binary search between `passing` and `failing`.
    for _ in 0..64 {
        if passing == failing {
            break;
        }
        let mid = ((passing as i128 + failing as i128) / 2) as i64;
        if mid == passing || mid == failing {
            break;
        }
        if pred(mid) == 0 {
            failing = mid;
        } else {
            passing = mid;
        }
    }
    // One-step nudge toward target.
    loop {
        let next = if failing > target {
            failing - 1
        } else if failing < target {
            failing + 1
        } else {
            break;
        };
        if next < lo || next > hi {
            break;
        }
        if pred(next) == 0 {
            failing = next;
        } else {
            break;
        }
    }
    failing
}

/// Run a deterministic property check over `cases` generated integers in `[min, max]`.
/// On failure, shrinks to a minimal counterexample, emits a structured
/// `PROPERTY FAILED [<name>]: seed=<seed> cases=<n> counterexample=<val>` line
/// to stderr, and returns `0` (`false`). Returns `1` (`true`) if all cases pass.
#[no_mangle]
pub extern "C" fn krell_rt_prop_check_int(
    name_h: i64,
    cases: i64,
    min: i64,
    max: i64,
    pred: extern "C" fn(i64) -> i64,
) -> i64 {
    let name = with_store(|s| {
        let n = s.get_str(name_h).unwrap_or_else(|| "property".to_string());
        s.release(name_h);
        n
    });
    ensure_prop_rng();
    let seed = PROP_RNG_SEED.with(|c| c.get());
    let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
    let total = cases.max(1);
    for i in 1..=total {
        let x = prop_range_i64(lo, hi);
        if pred(x) == 0 {
            let minimal = shrink_int_counterexample(x, lo, hi, pred);
            eprintln!("PROPERTY FAILED [{name}]: seed={seed} cases={i} counterexample={minimal}");
            return 0;
        }
    }
    1
}

// ---------- C ABI FFI string marshalling helpers ----------

/// Allocate a temporary NUL-terminated UTF-8 C string from a Krell string handle
/// and release `str_h`. Interior NUL bytes truncate safely.
#[no_mangle]
pub extern "C" fn krell_rt_cstr_new(str_h: i64) -> i64 {
    let text = with_store(|s| {
        let v = s.get_str(str_h).unwrap_or_default();
        s.release(str_h);
        v
    });
    let clean = text.split('\0').next().unwrap_or("");
    let cstr = std::ffi::CString::new(clean).unwrap_or_default();
    cstr.into_raw() as usize as i64
}

/// Free a temporary C string returned by `krell_rt_cstr_new`.
///
/// # Safety
/// `ptr` must be `0` or a pointer previously returned by `krell_rt_cstr_new`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_cstr_free(ptr: i64) {
    if ptr != 0 {
        let _ = std::ffi::CString::from_raw(ptr as usize as *mut std::ffi::c_char);
    }
}

/// Copy a borrowed NUL-terminated C string into a new owned Krell string handle.
/// Returns an empty string handle when `ptr` is null.
///
/// # Safety
/// `ptr` must be `0` or point to a valid NUL-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_cstr_to_string(ptr: i64) -> i64 {
    let s = if ptr == 0 {
        String::new()
    } else {
        std::ffi::CStr::from_ptr(ptr as usize as *const std::ffi::c_char)
            .to_string_lossy()
            .into_owned()
    };
    with_store(|store| store.insert(HeapObj::Str(s)))
}

/// Performs an HTTP/1.1 POST request (`http://` only), enforcing `@allow(net: ...)`.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_http_post(url_h: i64, body_h: i64, err_out: *mut i64) -> i64 {
    let (url, body, denied) = with_store(|s| {
        let u = s.get_str(url_h).unwrap_or_default();
        let b = s.get_str(body_h).unwrap_or_default();
        let d = s.check_net_perm(&u).err();
        s.release(url_h);
        s.release(body_h);
        (u, b, d)
    });
    if let Some(msg) = denied {
        if !err_out.is_null() {
            let eh = with_store(|s| s.insert(HeapObj::Str(msg)));
            unsafe { *err_out = eh };
        }
        return 0;
    }
    if is_test_mode() {
        let mocked = test_mocks()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .http
            .get(&url)
            .cloned();
        if let Some(resp) = mocked {
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
            return with_store(|s| s.insert(HeapObj::Str(resp)));
        }
    }
    match http_request("POST", &url, Some(&body)) {
        Ok(resp) => {
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
            with_store(|s| s.insert(HeapObj::Str(resp)))
        }
        Err(msg) => {
            if !err_out.is_null() {
                let eh = with_store(|s| s.insert(HeapObj::Str(msg)));
                unsafe { *err_out = eh };
            }
            0
        }
    }
}

// ---------- Custom HTTP headers & last status ----------

thread_local! {
    static LAST_HTTP_STATUS: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

#[inline]
fn set_last_http_status(code: i64) {
    LAST_HTTP_STATUS.with(|c| c.set(code));
}

/// Returns the HTTP status code of the most recent HTTP request on this thread (`0` if none).
#[no_mangle]
pub extern "C" fn krell_rt_http_last_status() -> i64 {
    LAST_HTTP_STATUS.with(|c| c.get())
}

#[cfg(not(all(windows, target_env = "gnu")))]
fn http_request_with_headers(
    method: &str,
    url: &str,
    body: Option<&str>,
    headers: &[(String, String)],
) -> Result<(i64, String), String> {
    use std::time::Duration;

    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(format!(
            "unsupported URL '{url}' (expected http:// or https://)"
        ));
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_read(Duration::from_secs(15))
        .timeout_write(Duration::from_secs(10))
        .timeout_connect(Duration::from_secs(10))
        .build();
    let mut req = agent.request(method, url);
    for (k, v) in headers {
        req = req.set(k, v);
    }
    let resp = if let Some(b) = body {
        req.send_string(b)
    } else {
        req.call()
    };
    match resp {
        Ok(r) => {
            let status = r.status() as i64;
            let text = r
                .into_string()
                .map_err(|e| format!("HTTP read failed: {e}"))?;
            Ok((status, text))
        }
        Err(ureq::Error::Status(code, r)) => {
            let status = code as i64;
            let text = r.into_string().unwrap_or_default();
            Ok((status, text))
        }
        Err(ureq::Error::Transport(t)) => Err(format!("HTTP request failed: {t}")),
    }
}

#[cfg(all(windows, target_env = "gnu"))]
fn http_request_with_headers(
    method: &str,
    url: &str,
    body: Option<&str>,
    headers: &[(String, String)],
) -> Result<(i64, String), String> {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    let Some(rest) = url.strip_prefix("http://") else {
        return Err(format!(
            "unsupported URL '{url}' (HTTPS requires the windows-msvc build with native-tls)"
        ));
    };
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if host_port.is_empty() {
        return Err(format!("invalid URL '{url}': missing host"));
    }
    let (host, addr) = if host_port.contains(':') {
        (host_port, host_port.to_string())
    } else {
        (host_port, format!("{host_port}:80"))
    };
    let mut stream =
        TcpStream::connect(&addr).map_err(|e| format!("cannot connect to '{addr}': {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let mut hdr_lines = String::new();
    for (k, v) in headers {
        let clean_k = k.replace(['\r', '\n'], "");
        let clean_v = v.replace(['\r', '\n'], "");
        hdr_lines.push_str(&format!("{clean_k}: {clean_v}\r\n"));
    }
    let req = if let Some(b) = body {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{hdr_lines}Content-Length: {}\r\n\r\n{b}",
            b.len()
        )
    } else {
        format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{hdr_lines}\r\n")
    };
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("HTTP write failed: {e}"))?;
    let _ = stream.flush();

    let mut buf = String::new();
    stream
        .read_to_string(&mut buf)
        .map_err(|e| format!("HTTP read failed: {e}"))?;
    let (head, body_part) = buf.split_once("\r\n\r\n").unwrap_or((&buf, ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(200);
    Ok((status, body_part.to_string()))
}

/// Perform an HTTP/HTTPS request with custom headers (`map[string, string]`),
/// enforcing `@allow(net: ...)` and recording the status code in `http_last_status()`.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_http_request_headers(
    method_h: i64,
    url_h: i64,
    body_h: i64,
    headers_h: i64,
    err_out: *mut i64,
) -> i64 {
    let (method, url, body, headers, denied) = with_store(|s| {
        let m = s.get_str(method_h).unwrap_or_default();
        let u = s.get_str(url_h).unwrap_or_default();
        let b = s.get_str(body_h).unwrap_or_default();
        let hdrs = s.get_map_string_pairs(headers_h);
        let d = s.check_net_perm(&u).err();
        s.release(method_h);
        s.release(url_h);
        s.release(body_h);
        s.release(headers_h);
        (m, u, b, hdrs, d)
    });
    charge_builtin_step();
    set_last_http_status(0);
    if let Some(msg) = denied {
        set_err(err_out, msg);
        return 0;
    }
    let upper = method.to_ascii_uppercase();
    if upper != "GET" && upper != "POST" && upper != "PUT" && upper != "DELETE" && upper != "PATCH"
    {
        set_err(
            err_out,
            format!("http_request_headers: unsupported method '{method}'"),
        );
        return 0;
    }
    if is_test_mode() {
        let mocked = test_mocks()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .http
            .get(&url)
            .cloned();
        if let Some(resp) = mocked {
            set_last_http_status(200);
            clear_err(err_out);
            return with_store(|s| s.insert(HeapObj::Str(resp)));
        }
    }
    let req_body = if upper == "GET" || upper == "DELETE" {
        None
    } else {
        Some(body.as_str())
    };
    match http_request_with_headers(&upper, &url, req_body, &headers) {
        Ok((status, resp)) => {
            set_last_http_status(status);
            clear_err(err_out);
            with_store(|s| s.insert(HeapObj::Str(resp)))
        }
        Err(msg) => {
            set_err(err_out, msg);
            0
        }
    }
}

// ---------- Streaming HTTP / SSE client ----------

const HTTP_STREAM_MAX_LINE: usize = 1024 * 1024; // 1 MiB safety cap per chunk/line

struct HttpStreamState {
    url: String,
    reader: Box<dyn std::io::BufRead + Send>,
    chunked: bool,
    remaining_chunk: usize,
    eof: bool,
}

struct HttpStreamTable {
    next_id: i64,
    handles: HashMap<i64, std::sync::Arc<Mutex<HttpStreamState>>>,
}

fn with_http_streams<R>(f: impl FnOnce(&mut HttpStreamTable) -> R) -> R {
    static TABLE: OnceLock<Mutex<HttpStreamTable>> = OnceLock::new();
    let lock = TABLE.get_or_init(|| {
        Mutex::new(HttpStreamTable {
            next_id: 1,
            handles: HashMap::new(),
        })
    });
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

fn read_bounded_line(reader: &mut dyn std::io::BufRead, max_len: usize) -> std::io::Result<String> {
    let mut buf = Vec::new();
    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            break;
        }
        if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
            let take = (pos + 1).min(max_len.saturating_sub(buf.len()));
            buf.extend_from_slice(&avail[..take]);
            reader.consume(take);
            break;
        }
        let take = avail.len().min(max_len.saturating_sub(buf.len()));
        buf.extend_from_slice(&avail[..take]);
        reader.consume(take);
        if buf.len() >= max_len {
            break;
        }
    }
    if buf.ends_with(b"\r\n") {
        let len = buf.len();
        buf[len - 2] = b'\n';
        buf.pop();
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(all(windows, target_env = "gnu"))]
fn read_next_chunk_size(reader: &mut dyn std::io::BufRead) -> std::io::Result<usize> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(0);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let hex = trimmed.split(';').next().unwrap_or(trimmed).trim();
        return usize::from_str_radix(hex, 16).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid HTTP chunk size '{trimmed}'"),
            )
        });
    }
}

fn read_stream_line(state: &mut HttpStreamState) -> Result<String, String> {
    if state.eof {
        return Ok(String::new());
    }
    if !state.chunked {
        let line = read_bounded_line(&mut *state.reader, HTTP_STREAM_MAX_LINE)
            .map_err(|e| format!("http_stream_next read failed: {e}"))?;
        if line.is_empty() {
            state.eof = true;
        }
        return Ok(line);
    }
    #[cfg(all(windows, target_env = "gnu"))]
    {
        let mut buf = Vec::new();
        while buf.len() < HTTP_STREAM_MAX_LINE {
            if state.remaining_chunk == 0 {
                let sz = read_next_chunk_size(&mut *state.reader)
                    .map_err(|e| format!("http_stream_next chunk header failed: {e}"))?;
                if sz == 0 {
                    state.eof = true;
                    break;
                }
                state.remaining_chunk = sz;
            }
            let avail = state
                .reader
                .fill_buf()
                .map_err(|e| format!("http_stream_next read failed: {e}"))?;
            if avail.is_empty() {
                state.eof = true;
                break;
            }
            let max_take = avail
                .len()
                .min(state.remaining_chunk)
                .min(HTTP_STREAM_MAX_LINE - buf.len());
            let slice = &avail[..max_take];
            if let Some(pos) = slice.iter().position(|&b| b == b'\n') {
                let take = pos + 1;
                buf.extend_from_slice(&slice[..take]);
                state.reader.consume(take);
                state.remaining_chunk -= take;
                break;
            }
            buf.extend_from_slice(slice);
            state.reader.consume(max_take);
            state.remaining_chunk -= max_take;
        }
        if buf.ends_with(b"\r\n") {
            let len = buf.len();
            buf[len - 2] = b'\n';
            buf.pop();
        }
        if buf.is_empty() {
            state.eof = true;
            return Ok(String::new());
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }
    #[cfg(not(all(windows, target_env = "gnu")))]
    {
        let _ = state.remaining_chunk;
        unreachable!("ureq decodes chunked transfer-encoding automatically")
    }
}

#[cfg(not(all(windows, target_env = "gnu")))]
fn http_stream_connect(
    method: &str,
    url: &str,
    body: Option<&str>,
) -> Result<HttpStreamState, String> {
    use std::io::BufReader;
    use std::time::Duration;

    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(format!(
            "unsupported URL '{url}' (expected http:// or https://)"
        ));
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_read(Duration::from_secs(30))
        .timeout_write(Duration::from_secs(10))
        .timeout_connect(Duration::from_secs(10))
        .build();
    let resp = match method {
        "POST" => agent
            .post(url)
            .set("Accept", "text/event-stream, */*")
            .set("Content-Type", "application/json; charset=utf-8")
            .send_string(body.unwrap_or("")),
        _ => agent
            .get(url)
            .set("Accept", "text/event-stream, */*")
            .call(),
    };
    match resp {
        Ok(r) => Ok(HttpStreamState {
            url: url.to_string(),
            reader: Box::new(BufReader::new(r.into_reader())),
            chunked: false,
            remaining_chunk: 0,
            eof: false,
        }),
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            if text.is_empty() {
                Err(format!("HTTP stream error {code}"))
            } else {
                Err(format!("HTTP stream error {code}: {text}"))
            }
        }
        Err(ureq::Error::Transport(t)) => Err(format!("HTTP stream request failed: {t}")),
    }
}

#[cfg(all(windows, target_env = "gnu"))]
fn http_stream_connect(
    method: &str,
    url: &str,
    body: Option<&str>,
) -> Result<HttpStreamState, String> {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    let Some(rest) = url.strip_prefix("http://") else {
        return Err(format!(
            "unsupported URL '{url}' (HTTPS requires the windows-msvc build with native-tls)"
        ));
    };
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if host_port.is_empty() {
        return Err(format!("invalid URL '{url}': missing host"));
    }
    let (host, addr) = if host_port.contains(':') {
        (host_port, host_port.to_string())
    } else {
        (host_port, format!("{host_port}:80"))
    };

    let mut stream =
        TcpStream::connect(&addr).map_err(|e| format!("cannot connect to '{addr}': {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let req = if let Some(b) = body {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream, */*\r\nConnection: close\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        )
    } else {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream, */*\r\nConnection: close\r\n\r\n"
        )
    };
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("HTTP stream write failed: {e}"))?;
    let _ = stream.flush();

    let mut reader = BufReader::new(stream);
    let mut header_line = String::new();
    let status_n = reader
        .read_line(&mut header_line)
        .map_err(|e| format!("HTTP stream read status failed: {e}"))?;
    if status_n == 0 {
        return Err("HTTP stream closed before response headers".to_string());
    }
    let status_code = header_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(200);
    let mut chunked = false;
    loop {
        header_line.clear();
        let n = reader
            .read_line(&mut header_line)
            .map_err(|e| format!("HTTP stream read header failed: {e}"))?;
        if n == 0 || header_line == "\r\n" || header_line == "\n" {
            break;
        }
        let lower = header_line.to_ascii_lowercase();
        if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
            chunked = true;
        }
    }
    if status_code >= 400 {
        return Err(format!("HTTP stream error {status_code}"));
    }
    Ok(HttpStreamState {
        url: url.to_string(),
        reader: Box::new(reader),
        chunked,
        remaining_chunk: 0,
        eof: false,
    })
}

/// Opens a streaming HTTP/SSE connection (`GET` or `POST`), enforcing `@allow(net: ...)`
/// and `@limit(steps: ...)`. Supports `mock_http` when `KRELL_TEST_MODE=1`.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_http_stream_open(
    method_h: i64,
    url_h: i64,
    body_h: i64,
    err_out: *mut i64,
) -> i64 {
    let (method, url, body, denied) = with_store(|s| {
        let m = s.get_str(method_h).unwrap_or_default();
        let u = s.get_str(url_h).unwrap_or_default();
        let b = s.get_str(body_h).unwrap_or_default();
        let d = s.check_net_perm(&u).err();
        s.release(method_h);
        s.release(url_h);
        s.release(body_h);
        (m, u, b, d)
    });
    charge_builtin_step();
    if let Some(msg) = denied {
        set_err(err_out, msg);
        return 0;
    }
    let upper = method.to_ascii_uppercase();
    if upper != "GET" && upper != "POST" {
        set_err(
            err_out,
            format!(
                "http_stream_open: unsupported method '{method}' (expected \"GET\" or \"POST\")"
            ),
        );
        return 0;
    }
    if is_test_mode() {
        let mocked = test_mocks()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .http
            .get(&url)
            .cloned();
        if let Some(resp) = mocked {
            clear_err(err_out);
            let state = HttpStreamState {
                url,
                reader: Box::new(std::io::BufReader::new(std::io::Cursor::new(
                    resp.into_bytes(),
                ))),
                chunked: false,
                remaining_chunk: 0,
                eof: false,
            };
            return with_http_streams(|t| {
                let id = t.next_id;
                t.next_id += 1;
                t.handles.insert(id, std::sync::Arc::new(Mutex::new(state)));
                id
            });
        }
    }
    let req_body = if upper == "POST" {
        Some(body.as_str())
    } else {
        None
    };
    match http_stream_connect(&upper, &url, req_body) {
        Ok(state) => {
            clear_err(err_out);
            with_http_streams(|t| {
                let id = t.next_id;
                t.next_id += 1;
                t.handles.insert(id, std::sync::Arc::new(Mutex::new(state)));
                id
            })
        }
        Err(msg) => {
            set_err(err_out, msg);
            0
        }
    }
}

/// Reads the next line/chunk from a streaming HTTP/SSE handle.
/// Returns `""` on EOF, keeps trailing `"\n"` on non-EOF lines so blank SSE
/// separators (`"\n"`) remain distinguishable from EOF. Enforces `@allow(net: ...)`
/// and `@limit(steps/memory: ...)` on every chunk.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_http_stream_next(handle_id: i64, err_out: *mut i64) -> i64 {
    charge_builtin_step();
    let entry = with_http_streams(|t| t.handles.get(&handle_id).cloned());
    let Some(arc) = entry else {
        set_err(
            err_out,
            format!("http_stream_next: invalid or closed stream handle {handle_id}"),
        );
        return 0;
    };
    let mut state = arc.lock().unwrap_or_else(|e| e.into_inner());
    let denied = with_store(|s| s.check_net_perm(&state.url).err());
    if let Some(msg) = denied {
        set_err(err_out, msg);
        return 0;
    }
    match read_stream_line(&mut state) {
        Ok(line) => {
            clear_err(err_out);
            with_store(|s| s.insert(HeapObj::Str(line)))
        }
        Err(msg) => {
            set_err(err_out, msg);
            0
        }
    }
}

/// Closes a streaming HTTP/SSE handle and releases its underlying reader/socket.
/// Closing an invalid or already-closed handle is a safe no-op.
#[no_mangle]
pub extern "C" fn krell_rt_http_stream_close(handle_id: i64) {
    with_http_streams(|t| {
        t.handles.remove(&handle_id);
    });
}

#[cfg(windows)]
#[repr(C)]
struct ProcessMemoryCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
}

#[cfg(windows)]
extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32GetProcessMemoryInfo(
        process: isize,
        ppsmem_counters: *mut ProcessMemoryCounters,
        cb: u32,
    ) -> i32;
}

#[cfg(windows)]
fn report_peak_mem() {
    let mut pmc = ProcessMemoryCounters {
        cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
        page_fault_count: 0,
        peak_working_set_size: 0,
        working_set_size: 0,
        quota_peak_paged_pool_usage: 0,
        quota_paged_pool_usage: 0,
        quota_peak_non_paged_pool_usage: 0,
        quota_non_paged_pool_usage: 0,
        pagefile_usage: 0,
        peak_pagefile_usage: 0,
    };
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) };
    if ok != 0 {
        let mb = pmc.peak_working_set_size as f64 / (1024.0 * 1024.0);
        eprintln!("peak working set: {:.2} MB", mb);
    }
}

#[cfg(not(windows))]
fn report_peak_mem() {}

/// Run post-`main` runtime hooks (peak memory report & leak check) and exit cleanly.
/// Called by the standalone PE entry point (`krell_main_crt`) linked with `lld-link`.
#[no_mangle]
pub extern "C" fn krell_rt_finish() -> ! {
    if std::env::var_os("KRELL_REPORT_PEAK_MEM").is_some_and(|v| v == "1") {
        report_peak_mem();
    }
    if std::env::var_os("KRELL_CHECK_LEAKS").is_some_and(|v| v == "1") {
        let live = with_store(|s| s.live_count());
        if live != 0 {
            eprintln!("leak detected: {} live heap object(s) at exit", live);
            std::process::exit(2);
        }
    }
    std::process::exit(0);
}

/// Run the user program entry point on a dedicated thread with a large stack
/// (`USER_STACK_SIZE` = 128 MB virtual reserve) so deep recursion (100,000+ calls,
/// including large stack frames) succeeds safely, then report peak memory / leaks
/// from that same thread and exit cleanly.
#[no_mangle]
pub extern "C" fn krell_rt_run_entry(entry: extern "C" fn()) -> ! {
    let entry_addr = entry as usize;
    let handle = std::thread::Builder::new()
        .name("krell-main".to_string())
        .stack_size(USER_STACK_SIZE)
        .spawn(move || {
            let f: extern "C" fn() = unsafe { std::mem::transmute(entry_addr) };
            f();
            krell_rt_finish();
        });
    match handle {
        Ok(h) => match h.join() {
            Ok(()) => std::process::exit(0),
            Err(_) => {
                eprintln!("runtime error: main thread exited unexpectedly");
                std::process::exit(1);
            }
        },
        Err(e) => {
            eprintln!("runtime error: failed to start main thread: {e}");
            std::process::exit(1);
        }
    }
}

#[no_mangle]
pub extern "C" fn krell_rt_str_retain(h: i64) {
    krell_rt_retain(h);
}

#[no_mangle]
pub extern "C" fn krell_rt_str_release(h: i64) {
    krell_rt_release(h);
}

// ---------- Strings ----------

/// # Safety
/// ptr must point to len bytes.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_new_string(ptr: i64, len: i64) -> i64 {
    let s = unsafe { read_utf8(ptr, len) };
    with_store(|st| st.insert(HeapObj::Str(s)))
}

#[no_mangle]
pub extern "C" fn krell_rt_concat(a: i64, b: i64) -> i64 {
    with_store(|s| {
        let mut out = String::new();
        s.with_two_entries(a, b, |ea, eb| {
            let sa = match ea.map(|e| &e.obj) {
                Some(HeapObj::Str(st)) => st.as_str(),
                _ => "",
            };
            let sb = match eb.map(|e| &e.obj) {
                Some(HeapObj::Str(st)) => st.as_str(),
                _ => "",
            };
            out.reserve(sa.len() + sb.len());
            out.push_str(sa);
            out.push_str(sb);
        });
        let id = s.insert(HeapObj::Str(out));
        s.release(a);
        s.release(b);
        id
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_str_eq(a: i64, b: i64) -> i64 {
    with_store(|s| {
        let eq = s.with_two_entries(a, b, |ea, eb| {
            let sa = match ea.map(|e| &e.obj) {
                Some(HeapObj::Str(st)) => Some(st.as_str()),
                _ => None,
            };
            let sb = match eb.map(|e| &e.obj) {
                Some(HeapObj::Str(st)) => Some(st.as_str()),
                _ => None,
            };
            sa == sb
        });
        i64::from(eq)
    })
}

// ---------- Struct metadata & operations ----------

/// # Safety
/// `name_ptr` must point to `name_len` valid bytes.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_register_struct(
    id: i64,
    name_ptr: i64,
    name_len: i64,
    nfields: i64,
) {
    let name = unsafe { read_utf8(name_ptr, name_len) };
    let n = nfields.max(0) as usize;
    with_store(|s| s.register_struct(id.max(0) as usize, name, n));
}

/// # Safety
/// `name_ptr` must point to `name_len` valid bytes.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_register_struct_field(
    id: i64,
    field_idx: i64,
    name_ptr: i64,
    name_len: i64,
    kind: i64,
) {
    let name = unsafe { read_utf8(name_ptr, name_len) };
    let k = ValKind::from_i64(kind);
    with_store(|s| s.register_struct_field(id.max(0) as usize, field_idx.max(0) as usize, name, k));
}

#[no_mangle]
pub extern "C" fn krell_rt_struct_new(struct_id: i64, nfields: i64) -> i64 {
    let n = nfields.max(0) as usize;
    with_store(|s| {
        s.insert(HeapObj::Struct {
            struct_id: struct_id.max(0) as usize,
            fields: vec![0; n],
        })
    })
}

/// Store an initial field value directly without releasing the old slot or `h`.
#[no_mangle]
pub extern "C" fn krell_rt_struct_init_field(h: i64, offset: i64, val: i64) {
    with_store(|s| {
        s.with_entry_mut(h, |entry| {
            if let HeapObj::Struct { fields, .. } = &mut entry.obj {
                let idx = offset.max(0) as usize;
                if idx < fields.len() {
                    fields[idx] = val;
                }
            }
        });
    });
}

/// Read field at `offset` (atomically retaining if `is_heap != 0`), then release `h`.
#[no_mangle]
pub extern "C" fn krell_rt_struct_get(h: i64, offset: i64, is_heap: i64) -> i64 {
    let idx = offset.max(0) as usize;
    with_store(|s| {
        let val = s
            .get_and_retain::<()>(h, is_heap != 0, |e| match &e.obj {
                HeapObj::Struct { fields, .. } => Ok(fields.get(idx).copied().unwrap_or(0)),
                _ => Ok(0),
            })
            .and_then(Result::ok)
            .unwrap_or(0);
        s.release(h);
        val
    })
}

/// Replace field at `offset` with `val` (consuming `val`), release old field
/// if `is_heap != 0`, then release `h`.
#[no_mangle]
pub extern "C" fn krell_rt_struct_set(h: i64, offset: i64, val: i64, is_heap: i64) {
    with_store(|s| {
        let old = s
            .with_entry_mut(h, |entry| {
                if let HeapObj::Struct { fields, .. } = &mut entry.obj {
                    let idx = offset.max(0) as usize;
                    if idx < fields.len() {
                        let o = fields[idx];
                        fields[idx] = val;
                        return o;
                    }
                }
                0
            })
            .unwrap_or(0);
        if is_heap != 0 {
            s.release(old);
        }
        s.release(h);
    });
}

// ---------- Array operations ----------

#[no_mangle]
pub extern "C" fn krell_rt_array_new(elem_kind: i64) -> i64 {
    let k = ValKind::from_i64(elem_kind);
    with_store(|s| {
        s.insert(HeapObj::Array {
            elem_kind: k,
            items: Vec::new(),
        })
    })
}

/// Append `val` (consuming it) while constructing an array literal (does NOT release `h`).
#[no_mangle]
pub extern "C" fn krell_rt_array_push_init(h: i64, val: i64) {
    with_store(|s| {
        s.with_entry_mut(h, |entry| {
            if let HeapObj::Array { items, .. } = &mut entry.obj {
                items.push(val);
            }
        });
    });
}

/// Append `val` (consuming it) and release the temporary array handle `h`.
#[no_mangle]
pub extern "C" fn krell_rt_array_push(h: i64, val: i64) {
    with_store(|s| {
        let grew = s
            .with_entry_mut(h, |entry| {
                if let HeapObj::Array { items, .. } = &mut entry.obj {
                    let old_cap = items.capacity();
                    items.push(val);
                    let new_cap = items.capacity();
                    if new_cap > old_cap && !entry.alloc_contracts.is_empty() {
                        return (new_cap - old_cap) as u64 * 8;
                    }
                }
                0
            })
            .unwrap_or(0);
        if grew > 0 {
            s.charge_extra_for_entry(h, grew);
        }
        s.release(h);
    });
}

/// Return array length and release the temporary array handle `h`.
#[no_mangle]
pub extern "C" fn krell_rt_array_len(h: i64) -> i64 {
    with_store(|s| {
        let len = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Array { items, .. } => items.len() as i64,
                _ => 0,
            })
            .unwrap_or(0);
        s.release(h);
        len
    })
}

/// Remove and return the last element of an array. Prints a friendly error and exits 1 if empty.
///
/// # Safety
/// `file_ptr` must point to `file_len` valid bytes if non-null.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_array_pop(
    h: i64,
    file_ptr: i64,
    file_len: i64,
    line: i64,
) -> i64 {
    let result = with_store(|s| {
        let popped = s
            .with_entry_mut(h, |e| match &mut e.obj {
                HeapObj::Array { items, .. } => items.pop(),
                _ => None,
            })
            .flatten();
        s.release(h);
        popped
    });
    match result {
        Some(v) => v,
        None => {
            let file = unsafe { read_utf8(file_ptr, file_len) };
            eprintln!("runtime error at {file}:{line}: cannot pop() from an empty array");
            std::process::exit(1);
        }
    }
}

/// Bounds-checked removal at `idx`. Prints a friendly error and exits 1 if out of bounds.
///
/// # Safety
/// `file_ptr` must point to `file_len` valid bytes if non-null.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_array_remove_at(
    h: i64,
    idx: i64,
    file_ptr: i64,
    file_len: i64,
    line: i64,
) -> i64 {
    let result = with_store(|s| {
        let res = s
            .with_entry_mut(h, |e| match &mut e.obj {
                HeapObj::Array { items, .. } => {
                    let len = items.len() as i64;
                    if idx < 0 || idx >= len {
                        Err(len)
                    } else {
                        Ok(items.remove(idx as usize))
                    }
                }
                _ => Err(0),
            })
            .unwrap_or(Err(0));
        s.release(h);
        res
    });
    match result {
        Ok(v) => v,
        Err(len) => unsafe { krell_rt_panic_oob(file_ptr, file_len, line, idx, len) },
    }
}

/// Bounds-checked array read. Atomically retains element if `elem_is_heap != 0`, releases `h`.
///
/// # Safety
/// `file_ptr` must point to `file_len` valid bytes if non-null.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_array_get(
    h: i64,
    idx: i64,
    elem_is_heap: i64,
    file_ptr: i64,
    file_len: i64,
    line: i64,
) -> i64 {
    let result = with_store(|s| {
        let res = s
            .get_and_retain(h, elem_is_heap != 0, |e| match &e.obj {
                HeapObj::Array { items, .. } => {
                    let len = items.len() as i64;
                    if idx < 0 || idx >= len {
                        Err(len)
                    } else {
                        Ok(items[idx as usize])
                    }
                }
                _ => Err(0),
            })
            .unwrap_or(Err(0));
        if res.is_ok() {
            s.release(h);
        }
        res
    });
    match result {
        Ok(v) => v,
        Err(len) => unsafe { krell_rt_panic_oob(file_ptr, file_len, line, idx, len) },
    }
}

/// Bounds-checked array write. Consumes `val`, releases old element if heap, releases `h`.
///
/// # Safety
/// `file_ptr` must point to `file_len` valid bytes if non-null.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_array_set(
    h: i64,
    idx: i64,
    val: i64,
    elem_is_heap: i64,
    file_ptr: i64,
    file_len: i64,
    line: i64,
) {
    let result = with_store(|s| {
        let res = s
            .with_entry_mut(h, |e| match &mut e.obj {
                HeapObj::Array { items, .. } => {
                    let len = items.len() as i64;
                    if idx < 0 || idx >= len {
                        Err(len)
                    } else {
                        let old = items[idx as usize];
                        items[idx as usize] = val;
                        Ok(old)
                    }
                }
                _ => Err(0),
            })
            .unwrap_or(Err(0));
        match res {
            Ok(old) => {
                if elem_is_heap != 0 {
                    s.release(old);
                }
                s.release(h);
                None
            }
            Err(len) => Some(len),
        }
    });
    if let Some(len) = result {
        unsafe { krell_rt_panic_oob(file_ptr, file_len, line, idx, len) };
    }
}

// ---------- Map operations ----------

#[no_mangle]
pub extern "C" fn krell_rt_map_new(key_kind: i64, val_kind: i64) -> i64 {
    let kk = ValKind::from_i64(key_kind);
    let vk = ValKind::from_i64(val_kind);
    with_store(|s| {
        s.insert(HeapObj::Map {
            key_kind: kk,
            val_kind: vk,
            entries: Vec::new(),
            index: HashMap::new(),
            live: 0,
        })
    })
}

/// Insert/overwrite entry (consumes key & val, releases old val if overwritten), releases `h`.
#[no_mangle]
pub extern "C" fn krell_rt_map_set(h: i64, key: i64, val: i64, key_is_heap: i64, val_is_heap: i64) {
    with_store(|s| {
        s.map_set_inner(h, key, val, key_is_heap != 0, val_is_heap != 0);
        s.release(h);
    });
}

/// Insert/overwrite while building a map literal (does NOT release `h`).
#[no_mangle]
pub extern "C" fn krell_rt_map_set_init(
    h: i64,
    key: i64,
    val: i64,
    key_is_heap: i64,
    val_is_heap: i64,
) {
    with_store(|s| s.map_set_inner(h, key, val, key_is_heap != 0, val_is_heap != 0));
}

/// Map lookup with zero heap allocation on hit.
/// On miss, writes an owned `"key not found"` string handle to `*err_out` and returns `0`.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_map_get(
    h: i64,
    key: i64,
    key_is_heap: i64,
    val_is_heap: i64,
    err_out: *mut i64,
) -> i64 {
    with_store(|s| {
        let key_kind = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Map { key_kind, .. } => Some(*key_kind),
                _ => None,
            })
            .flatten();
        let Some(key_kind) = key_kind else {
            if key_is_heap != 0 {
                s.release(key);
            }
            s.release(h);
            if !err_out.is_null() {
                let msg = s.insert(HeapObj::Str("key not found".to_string()));
                unsafe { *err_out = msg };
            }
            return 0;
        };
        let mk = s.make_map_key(key_kind, key);
        let found = s
            .get_and_retain::<()>(h, val_is_heap != 0, |e| match &e.obj {
                HeapObj::Map { entries, index, .. } => match index
                    .get(&mk)
                    .and_then(|&pos| entries.get(pos).and_then(|slot| slot.map(|pair| pair.1)))
                {
                    Some(v) => Ok(v),
                    None => Err(()),
                },
                _ => Err(()),
            })
            .and_then(Result::ok);
        if key_is_heap != 0 {
            s.release(key);
        }
        match found {
            Some(val) => {
                s.release(h);
                if !err_out.is_null() {
                    unsafe { *err_out = 0 };
                }
                val
            }
            None => {
                s.release(h);
                if !err_out.is_null() {
                    let msg = s.insert(HeapObj::Str("key not found".to_string()));
                    unsafe { *err_out = msg };
                }
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_map_has(h: i64, key: i64, key_is_heap: i64) -> i64 {
    with_store(|s| {
        let key_kind = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Map { key_kind, .. } => Some(*key_kind),
                _ => None,
            })
            .flatten();
        let Some(key_kind) = key_kind else {
            if key_is_heap != 0 {
                s.release(key);
            }
            s.release(h);
            return 0;
        };
        let mk = s.make_map_key(key_kind, key);
        let has = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Map { index, .. } => index.contains_key(&mk),
                _ => false,
            })
            .unwrap_or(false);
        if key_is_heap != 0 {
            s.release(key);
        }
        s.release(h);
        i64::from(has)
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_map_remove(h: i64, key: i64, key_is_heap: i64, val_is_heap: i64) -> i64 {
    with_store(|s| {
        let key_kind = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Map { key_kind, .. } => Some(*key_kind),
                _ => None,
            })
            .flatten();
        let Some(key_kind) = key_kind else {
            if key_is_heap != 0 {
                s.release(key);
            }
            s.release(h);
            return 0;
        };
        let mk = s.make_map_key(key_kind, key);
        let (removed, need_compact) = s
            .with_entry_mut(h, |e| match &mut e.obj {
                HeapObj::Map {
                    entries,
                    index,
                    live,
                    ..
                } => {
                    let mut nc = false;
                    let rem = if let Some(pos) = index.remove(&mk) {
                        let taken = entries[pos].take();
                        if taken.is_some() {
                            *live -= 1;
                            if entries.len() > 64 && *live * 2 < entries.len() {
                                nc = true;
                            }
                        }
                        taken
                    } else {
                        None
                    };
                    (rem, nc)
                }
                _ => (None, false),
            })
            .unwrap_or((None, false));
        if need_compact {
            let raw_pairs: Vec<(i64, i64)> = s
                .with_entry(h, |e| match &e.obj {
                    HeapObj::Map { entries, .. } => entries.iter().flatten().copied().collect(),
                    _ => Vec::new(),
                })
                .unwrap_or_default();
            let new_keys: Vec<(MapKey, usize)> = raw_pairs
                .iter()
                .enumerate()
                .map(|(i, &(k, _))| (s.make_map_key(key_kind, k), i))
                .collect();
            s.with_entry_mut(h, |e| {
                if let HeapObj::Map {
                    entries,
                    index,
                    live,
                    ..
                } = &mut e.obj
                {
                    *entries = raw_pairs.into_iter().map(Some).collect();
                    index.clear();
                    for (k, i) in new_keys {
                        index.insert(k, i);
                    }
                    *live = entries.len();
                }
            });
        }
        if key_is_heap != 0 {
            s.release(key);
        }
        s.release(h);
        if let Some((old_k, old_v)) = removed {
            if key_is_heap != 0 {
                s.release(old_k);
            }
            if val_is_heap != 0 {
                s.release(old_v);
            }
            1
        } else {
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_map_len(h: i64) -> i64 {
    with_store(|s| {
        let len = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Map { live, .. } => *live as i64,
                _ => 0,
            })
            .unwrap_or(0);
        s.release(h);
        len
    })
}

/// Return a new owned array `[K]` containing keys in insertion order, and release `h`.
#[no_mangle]
pub extern "C" fn krell_rt_map_keys(h: i64) -> i64 {
    with_store(|s| {
        let (key_kind, raw_keys) = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Map {
                    key_kind, entries, ..
                } => (
                    *key_kind,
                    entries
                        .iter()
                        .flatten()
                        .map(|(k, _)| *k)
                        .collect::<Vec<_>>(),
                ),
                _ => (ValKind::Int, Vec::new()),
            })
            .unwrap_or((ValKind::Int, Vec::new()));
        if key_kind == ValKind::Heap {
            for &k in &raw_keys {
                s.retain(k);
            }
        }
        let arr = s.insert(HeapObj::Array {
            elem_kind: key_kind,
            items: raw_keys,
        });
        s.release(h);
        arr
    })
}

// ---------- Runtime errors (friendly message, exit code 1, no crash) ----------

/// Print a runtime error string handle to stderr and exit with code 1.
#[no_mangle]
pub extern "C" fn krell_rt_panic_error(err_handle: i64) -> ! {
    with_store(|s| {
        let msg = s
            .get_str(err_handle)
            .unwrap_or_else(|| "unknown error".to_string());
        eprintln!("error: {}", msg);
    });
    krell_rt_release(err_handle);
    std::process::exit(1);
}

/// # Safety
/// `file_ptr` must point to `file_len` valid bytes if non-null.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_panic_div_zero(file_ptr: i64, file_len: i64, line: i64) -> ! {
    let file = unsafe { read_utf8(file_ptr, file_len) };
    eprintln!("{}", format_div_zero_error(&file, line));
    print_stack_trace();
    std::process::exit(1);
}

/// # Safety
/// `file_ptr` must point to `file_len` valid bytes if non-null.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_panic_overflow(file_ptr: i64, file_len: i64, line: i64) -> ! {
    let file = unsafe { read_utf8(file_ptr, file_len) };
    eprintln!("{}", format_overflow_error(&file, line));
    print_stack_trace();
    std::process::exit(1);
}

/// # Safety
/// `file_ptr` must point to `file_len` valid bytes if non-null.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_panic_oob(
    file_ptr: i64,
    file_len: i64,
    line: i64,
    idx: i64,
    len: i64,
) -> ! {
    let file = unsafe { read_utf8(file_ptr, file_len) };
    eprintln!("{}", format_oob_error(&file, line, idx, len));
    print_stack_trace();
    std::process::exit(1);
}

// ---------- Printing ----------

#[no_mangle]
pub extern "C" fn krell_rt_say_int(v: i64) {
    println!("{}", v);
}

#[no_mangle]
pub extern "C" fn krell_rt_int_to_str(v: i64) -> i64 {
    with_store(|s| s.insert(HeapObj::Str(v.to_string())))
}

#[no_mangle]
pub extern "C" fn krell_rt_float_to_str(v: f64) -> i64 {
    with_store(|s| s.insert(HeapObj::Str(format_float(v))))
}

#[no_mangle]
pub extern "C" fn krell_rt_bool_to_str(v: i64) -> i64 {
    with_store(|s| {
        s.insert(HeapObj::Str(
            if v != 0 { "true" } else { "false" }.to_string(),
        ))
    })
}

/// Count Unicode scalar values (`chars().count()`) and release `h`.
#[no_mangle]
pub extern "C" fn krell_rt_str_len(h: i64) -> i64 {
    with_store(|s| {
        let len = s
            .get_str(h)
            .map(|st| st.chars().count() as i64)
            .unwrap_or(0);
        s.release(h);
        len
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_str_trim(h: i64) -> i64 {
    with_store(|s| {
        let out = s
            .get_str(h)
            .map(|st| st.trim().to_string())
            .unwrap_or_default();
        s.release(h);
        s.insert(HeapObj::Str(out))
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_str_to_upper(h: i64) -> i64 {
    with_store(|s| {
        let out = s.get_str(h).map(|st| st.to_uppercase()).unwrap_or_default();
        s.release(h);
        s.insert(HeapObj::Str(out))
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_str_to_lower(h: i64) -> i64 {
    with_store(|s| {
        let out = s.get_str(h).map(|st| st.to_lowercase()).unwrap_or_default();
        s.release(h);
        s.insert(HeapObj::Str(out))
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_str_contains(h: i64, sub: i64) -> i64 {
    with_store(|s| {
        let res = match (s.get_str(h), s.get_str(sub)) {
            (Some(a), Some(b)) => a.contains(&b),
            _ => false,
        };
        s.release(h);
        s.release(sub);
        i64::from(res)
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_str_starts_with(h: i64, prefix: i64) -> i64 {
    with_store(|s| {
        let res = match (s.get_str(h), s.get_str(prefix)) {
            (Some(a), Some(b)) => a.starts_with(&b),
            _ => false,
        };
        s.release(h);
        s.release(prefix);
        i64::from(res)
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_str_ends_with(h: i64, suffix: i64) -> i64 {
    with_store(|s| {
        let res = match (s.get_str(h), s.get_str(suffix)) {
            (Some(a), Some(b)) => a.ends_with(&b),
            _ => false,
        };
        s.release(h);
        s.release(suffix);
        i64::from(res)
    })
}

/// Slice a string by Unicode character offset and count. Prints a friendly error and exits 1 if out of range.
///
/// # Safety
/// `file_ptr` must point to `file_len` valid bytes if non-null.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_str_substr(
    h: i64,
    start: i64,
    count: i64,
    file_ptr: i64,
    file_len: i64,
    line: i64,
) -> i64 {
    let result = with_store(|s| {
        let text = s.get_str(h).unwrap_or_default();
        let total = text.chars().count() as i64;
        let out = if start < 0 || count < 0 {
            Err((total, "start and count must be non-negative"))
        } else {
            match start.checked_add(count) {
                Some(end) if end <= total => {
                    let sliced: String = text
                        .chars()
                        .skip(start as usize)
                        .take(count as usize)
                        .collect();
                    Ok(sliced)
                }
                _ => Err((total, "range exceeds string length")),
            }
        };
        s.release(h);
        match out {
            Ok(sliced) => Ok(s.insert(HeapObj::Str(sliced))),
            Err(info) => Err(info),
        }
    });
    match result {
        Ok(handle) => handle,
        Err((total, reason)) => {
            let file = unsafe { read_utf8(file_ptr, file_len) };
            eprintln!(
                "runtime error at {file}:{line}: substr({start}, {count}) out of range for string of length {total} ({reason})"
            );
            std::process::exit(1);
        }
    }
}

#[no_mangle]
pub extern "C" fn krell_rt_str_replace(h: i64, from: i64, to: i64) -> i64 {
    with_store(|s| {
        let out = match (s.get_str(h), s.get_str(from), s.get_str(to)) {
            (Some(a), Some(f), Some(t)) => a.replace(&f, &t),
            _ => String::new(),
        };
        s.release(h);
        s.release(from);
        s.release(to);
        s.insert(HeapObj::Str(out))
    })
}

/// Split string by separator. Fails with `"split separator cannot be empty"` if `sep == ""`.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_str_split(h: i64, sep: i64, err_out: *mut i64) -> i64 {
    with_store(|s| {
        let sep_empty = s.get_str(sep).map(|st| st.is_empty()).unwrap_or(true);
        if sep_empty {
            s.release(h);
            s.release(sep);
            if !err_out.is_null() {
                let msg = s.insert(HeapObj::Str("split separator cannot be empty".to_string()));
                unsafe { *err_out = msg };
            }
            return 0;
        }
        let parts: Vec<String> = match (s.get_str(h), s.get_str(sep)) {
            (Some(a), Some(b)) => a.split(&b).map(|p| p.to_string()).collect(),
            _ => Vec::new(),
        };
        s.release(h);
        s.release(sep);
        let mut items = Vec::with_capacity(parts.len());
        for p in parts {
            items.push(s.insert(HeapObj::Str(p)));
        }
        if !err_out.is_null() {
            unsafe { *err_out = 0 };
        }
        s.insert(HeapObj::Array {
            elem_kind: ValKind::Heap,
            items,
        })
    })
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_str_parse_int(h: i64, err_out: *mut i64) -> i64 {
    with_store(|s| {
        let parsed = s
            .get_str(h)
            .ok_or_else(|| "invalid integer string".to_string())
            .and_then(|st| {
                st.trim()
                    .parse::<i64>()
                    .map_err(|e| format!("cannot parse '{st}' as int: {e}"))
            });
        s.release(h);
        match parsed {
            Ok(v) => {
                if !err_out.is_null() {
                    unsafe { *err_out = 0 };
                }
                v
            }
            Err(msg) => {
                if !err_out.is_null() {
                    let eh = s.insert(HeapObj::Str(msg));
                    unsafe { *err_out = eh };
                }
                0
            }
        }
    })
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_str_parse_float(h: i64, err_out: *mut i64) -> f64 {
    with_store(|s| {
        let parsed = s
            .get_str(h)
            .ok_or_else(|| "invalid float string".to_string())
            .and_then(|st| {
                st.trim()
                    .parse::<f64>()
                    .map_err(|e| format!("cannot parse '{st}' as float: {e}"))
            });
        s.release(h);
        match parsed {
            Ok(v) => {
                if !err_out.is_null() {
                    unsafe { *err_out = 0 };
                }
                v
            }
            Err(msg) => {
                if !err_out.is_null() {
                    let eh = s.insert(HeapObj::Str(msg));
                    unsafe { *err_out = eh };
                }
                0.0
            }
        }
    })
}

// ---------- Math & numeric conversions ----------

#[no_mangle]
pub extern "C" fn krell_rt_math_abs_int(v: i64) -> i64 {
    v.wrapping_abs()
}

#[no_mangle]
pub extern "C" fn krell_rt_math_abs_float(v: f64) -> f64 {
    v.abs()
}

#[no_mangle]
pub extern "C" fn krell_rt_math_min_int(a: i64, b: i64) -> i64 {
    a.min(b)
}

#[no_mangle]
pub extern "C" fn krell_rt_math_min_float(a: f64, b: f64) -> f64 {
    a.min(b)
}

#[no_mangle]
pub extern "C" fn krell_rt_math_max_int(a: i64, b: i64) -> i64 {
    a.max(b)
}

#[no_mangle]
pub extern "C" fn krell_rt_math_max_float(a: f64, b: f64) -> f64 {
    a.max(b)
}

#[no_mangle]
pub extern "C" fn krell_rt_math_floor(v: f64) -> f64 {
    v.floor()
}

#[no_mangle]
pub extern "C" fn krell_rt_math_ceil(v: f64) -> f64 {
    v.ceil()
}

#[no_mangle]
pub extern "C" fn krell_rt_math_round(v: f64) -> f64 {
    v.round()
}

/// Returns `NaN` for negative inputs (standard IEEE 754 behavior).
#[no_mangle]
pub extern "C" fn krell_rt_math_sqrt(v: f64) -> f64 {
    v.sqrt()
}

#[no_mangle]
pub extern "C" fn krell_rt_math_pow(base: f64, exp: f64) -> f64 {
    base.powf(exp)
}

#[no_mangle]
pub extern "C" fn krell_rt_int_to_float(v: i64) -> f64 {
    v as f64
}

/// Convert float to int. Fails on `NaN`, `±Infinity`, or values outside `[i64::MIN, i64::MAX]`.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_float_to_int(v: f64, err_out: *mut i64) -> i64 {
    const MIN_F: f64 = -9_223_372_036_854_775_808.0; // -2^63 (exact in f64)
    const MAX_EX_F: f64 = 9_223_372_036_854_775_808.0; // +2^63 (exact in f64, exclusive)
    if v.is_nan() || !v.is_finite() || v < MIN_F || v >= MAX_EX_F {
        with_store(|s| {
            if !err_out.is_null() {
                let msg = if v.is_nan() {
                    "cannot convert NaN to int".to_string()
                } else {
                    format!("float value {v} is out of range for int")
                };
                let eh = s.insert(HeapObj::Str(msg));
                unsafe { *err_out = eh };
            }
        });
        return 0;
    }
    if !err_out.is_null() {
        unsafe { *err_out = 0 };
    }
    v as i64
}

// ---------- File I/O & keyboard input ----------

#[no_mangle]
pub extern "C" fn krell_rt_file_exists(path_h: i64) -> i64 {
    let (path, denied) = with_store(|s| {
        let p = s.get_str(path_h).unwrap_or_default();
        let d = s.check_fs_perm(&p, false).err();
        s.release(path_h);
        (p, d)
    });
    if let Some(msg) = denied {
        eprintln!("runtime error: {msg}");
        std::process::exit(1);
    }
    if is_test_mode() {
        let exists = test_mocks()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fs
            .contains_key(&path);
        if exists {
            return 1;
        }
    }
    if std::path::Path::new(&path).exists() {
        1
    } else {
        0
    }
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_read_file(path_h: i64, err_out: *mut i64) -> i64 {
    let (path, denied) = with_store(|s| {
        let p = s.get_str(path_h).unwrap_or_default();
        let d = s.check_fs_perm(&p, false).err();
        s.release(path_h);
        (p, d)
    });
    if let Some(msg) = denied {
        if !err_out.is_null() {
            let eh = with_store(|s| s.insert(HeapObj::Str(msg)));
            unsafe { *err_out = eh };
        }
        return 0;
    }
    if is_test_mode() {
        let mocked = test_mocks()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fs
            .get(&path)
            .cloned();
        if let Some(content) = mocked {
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
            return with_store(|s| s.insert(HeapObj::Str(content)));
        }
    }
    match std::fs::read_to_string(&path) {
        Ok(content) => {
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
            with_store(|s| s.insert(HeapObj::Str(content)))
        }
        Err(e) => {
            if !err_out.is_null() {
                let eh = with_store(|s| {
                    s.insert(HeapObj::Str(format!("cannot read file '{path}': {e}")))
                });
                unsafe { *err_out = eh };
            }
            0
        }
    }
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_write_file(path_h: i64, content_h: i64, err_out: *mut i64) {
    let (path, content, denied) = with_store(|s| {
        let p = s.get_str(path_h).unwrap_or_default();
        let c = s.get_str(content_h).unwrap_or_default();
        let d = s.check_fs_perm(&p, true).err();
        s.release(path_h);
        s.release(content_h);
        (p, c, d)
    });
    if let Some(msg) = denied {
        if !err_out.is_null() {
            let eh = with_store(|s| s.insert(HeapObj::Str(msg)));
            unsafe { *err_out = eh };
        }
        return;
    }
    if is_test_mode() {
        let mut mocks = test_mocks().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = mocks.fs.get_mut(&path) {
            *entry = content;
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
            return;
        }
    }
    match std::fs::write(&path, content.as_bytes()) {
        Ok(()) => {
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
        }
        Err(e) => {
            if !err_out.is_null() {
                let eh = with_store(|s| {
                    s.insert(HeapObj::Str(format!("cannot write file '{path}': {e}")))
                });
                unsafe { *err_out = eh };
            }
        }
    }
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_append_file(path_h: i64, content_h: i64, err_out: *mut i64) {
    use std::io::Write;
    let (path, content, denied) = with_store(|s| {
        let p = s.get_str(path_h).unwrap_or_default();
        let c = s.get_str(content_h).unwrap_or_default();
        let d = s.check_fs_perm(&p, true).err();
        s.release(path_h);
        s.release(content_h);
        (p, c, d)
    });
    if let Some(msg) = denied {
        if !err_out.is_null() {
            let eh = with_store(|s| s.insert(HeapObj::Str(msg)));
            unsafe { *err_out = eh };
        }
        return;
    }
    if is_test_mode() {
        let mut mocks = test_mocks().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = mocks.fs.get_mut(&path) {
            entry.push_str(&content);
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
            return;
        }
    }
    let res = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| f.write_all(content.as_bytes()));
    match res {
        Ok(()) => {
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
        }
        Err(e) => {
            if !err_out.is_null() {
                let eh = with_store(|s| {
                    s.insert(HeapObj::Str(format!("cannot append to file '{path}': {e}")))
                });
                unsafe { *err_out = eh };
            }
        }
    }
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_input_line(prompt_h: i64, err_out: *mut i64) -> i64 {
    use std::io::Write;
    let prompt = with_store(|s| {
        let p = s.get_str(prompt_h).unwrap_or_default();
        s.release(prompt_h);
        p
    });
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match std::io::stdin().read_line(&mut line) {
        Ok(0) => {
            if !err_out.is_null() {
                let eh = with_store(|s| {
                    s.insert(HeapObj::Str("unexpected end of input (EOF)".to_string()))
                });
                unsafe { *err_out = eh };
            }
            0
        }
        Ok(_) => {
            if line.ends_with('\n') {
                line.pop();
                if line.ends_with('\r') {
                    line.pop();
                }
            }
            if !err_out.is_null() {
                unsafe { *err_out = 0 };
            }
            with_store(|s| s.insert(HeapObj::Str(line)))
        }
        Err(e) => {
            if !err_out.is_null() {
                let eh =
                    with_store(|s| s.insert(HeapObj::Str(format!("failed to read input: {e}"))));
                unsafe { *err_out = eh };
            }
            0
        }
    }
}

// ---------- JSON (serde_json, deep-copy, bounded depth) ----------

const MAX_JSON_DEPTH: usize = 128;

fn json_depth(root: &serde_json::Value) -> usize {
    let mut max_d = 1usize;
    let mut stack = vec![(root, 1usize)];
    while let Some((val, d)) = stack.pop() {
        if d > max_d {
            max_d = d;
        }
        match val {
            serde_json::Value::Array(items) => {
                for item in items {
                    stack.push((item, d + 1));
                }
            }
            serde_json::Value::Object(map) => {
                for item in map.values() {
                    stack.push((item, d + 1));
                }
            }
            _ => {}
        }
    }
    max_d
}

fn write_err(err_out: *mut i64, msg: String) {
    if !err_out.is_null() {
        let eh = with_store(|s| s.insert(HeapObj::Str(msg)));
        unsafe { *err_out = eh };
    }
}

fn clear_err(err_out: *mut i64) {
    if !err_out.is_null() {
        unsafe { *err_out = 0 };
    }
}

#[no_mangle]
pub extern "C" fn krell_rt_json_object() -> i64 {
    with_store(|s| s.insert(HeapObj::Json(serde_json::Value::Object(Default::default()))))
}

#[no_mangle]
pub extern "C" fn krell_rt_json_array() -> i64 {
    with_store(|s| s.insert(HeapObj::Json(serde_json::Value::Array(Vec::new()))))
}

#[no_mangle]
pub extern "C" fn krell_rt_json_from_str(h: i64) -> i64 {
    with_store(|s| {
        let st = s.get_str(h).unwrap_or_default();
        s.release(h);
        s.insert(HeapObj::Json(serde_json::Value::String(st)))
    })
}

#[no_mangle]
pub extern "C" fn krell_rt_json_from_int(v: i64) -> i64 {
    with_store(|s| s.insert(HeapObj::Json(serde_json::Value::Number(v.into()))))
}

#[no_mangle]
pub extern "C" fn krell_rt_json_from_float(v: f64) -> i64 {
    let val = serde_json::Number::from_f64(v)
        .map(serde_json::Value::Number)
        .unwrap_or(serde_json::Value::Null);
    with_store(|s| s.insert(HeapObj::Json(val)))
}

#[no_mangle]
pub extern "C" fn krell_rt_json_from_bool(v: i64) -> i64 {
    with_store(|s| s.insert(HeapObj::Json(serde_json::Value::Bool(v != 0))))
}

#[no_mangle]
pub extern "C" fn krell_rt_json_stringify(h: i64) -> i64 {
    with_store(|s| {
        let out = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Json(v) => v.to_string(),
                _ => "null".to_string(),
            })
            .unwrap_or_else(|| "null".to_string());
        s.release(h);
        s.insert(HeapObj::Str(out))
    })
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_json_parse(h: i64, err_out: *mut i64) -> i64 {
    let text = with_store(|s| {
        let t = s.get_str(h).unwrap_or_default();
        s.release(h);
        t
    });
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(val) => {
            if json_depth(&val) > MAX_JSON_DEPTH {
                write_err(
                    err_out,
                    format!("JSON nesting exceeds maximum depth of {MAX_JSON_DEPTH}"),
                );
                return 0;
            }
            clear_err(err_out);
            with_store(|s| s.insert(HeapObj::Json(val)))
        }
        Err(e) => {
            write_err(err_out, format!("invalid JSON: {e}"));
            0
        }
    }
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_json_get(h: i64, key_h: i64, err_out: *mut i64) -> i64 {
    let res = with_store(|s| {
        let key = s.get_str(key_h).unwrap_or_default();
        let out = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Json(serde_json::Value::Object(map)) => match map.get(&key) {
                    Some(v) => Ok(v.clone()),
                    None => Err(format!("JSON key '{key}' not found")),
                },
                HeapObj::Json(_) => Err("JSON value is not an object".to_string()),
                _ => Err("invalid JSON handle".to_string()),
            })
            .unwrap_or_else(|| Err("invalid JSON handle".to_string()));
        s.release(key_h);
        s.release(h);
        out
    });
    match res {
        Ok(v) => {
            clear_err(err_out);
            with_store(|s| s.insert(HeapObj::Json(v)))
        }
        Err(msg) => {
            write_err(err_out, msg);
            0
        }
    }
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_json_at(h: i64, idx: i64, err_out: *mut i64) -> i64 {
    let res = with_store(|s| {
        let out = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Json(serde_json::Value::Array(items)) => {
                    if idx < 0 || idx >= items.len() as i64 {
                        Err(format!(
                            "JSON index {idx} out of bounds for array of length {}",
                            items.len()
                        ))
                    } else {
                        Ok(items[idx as usize].clone())
                    }
                }
                HeapObj::Json(_) => Err("JSON value is not an array".to_string()),
                _ => Err("invalid JSON handle".to_string()),
            })
            .unwrap_or_else(|| Err("invalid JSON handle".to_string()));
        s.release(h);
        out
    });
    match res {
        Ok(v) => {
            clear_err(err_out);
            with_store(|s| s.insert(HeapObj::Json(v)))
        }
        Err(msg) => {
            write_err(err_out, msg);
            0
        }
    }
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_json_as_string(h: i64, err_out: *mut i64) -> i64 {
    let res = with_store(|s| {
        let out = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Json(serde_json::Value::String(st)) => Ok(st.clone()),
                HeapObj::Json(_) => Err("JSON value is not a string".to_string()),
                _ => Err("invalid JSON handle".to_string()),
            })
            .unwrap_or_else(|| Err("invalid JSON handle".to_string()));
        s.release(h);
        out
    });
    match res {
        Ok(st) => {
            clear_err(err_out);
            with_store(|s| s.insert(HeapObj::Str(st)))
        }
        Err(msg) => {
            write_err(err_out, msg);
            0
        }
    }
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_json_as_int(h: i64, err_out: *mut i64) -> i64 {
    let res = with_store(|s| {
        let out = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Json(serde_json::Value::Number(n)) => n
                    .as_i64()
                    .ok_or_else(|| "JSON number is not an int".to_string()),
                HeapObj::Json(_) => Err("JSON value is not an int".to_string()),
                _ => Err("invalid JSON handle".to_string()),
            })
            .unwrap_or_else(|| Err("invalid JSON handle".to_string()));
        s.release(h);
        out
    });
    match res {
        Ok(v) => {
            clear_err(err_out);
            v
        }
        Err(msg) => {
            write_err(err_out, msg);
            0
        }
    }
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_json_as_float(h: i64, err_out: *mut i64) -> f64 {
    let res = with_store(|s| {
        let out = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Json(serde_json::Value::Number(n)) => n
                    .as_f64()
                    .ok_or_else(|| "JSON number is not a float".to_string()),
                HeapObj::Json(_) => Err("JSON value is not a float".to_string()),
                _ => Err("invalid JSON handle".to_string()),
            })
            .unwrap_or_else(|| Err("invalid JSON handle".to_string()));
        s.release(h);
        out
    });
    match res {
        Ok(v) => {
            clear_err(err_out);
            v
        }
        Err(msg) => {
            write_err(err_out, msg);
            0.0
        }
    }
}

/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_json_as_bool(h: i64, err_out: *mut i64) -> i64 {
    let res = with_store(|s| {
        let out = s
            .with_entry(h, |e| match &e.obj {
                HeapObj::Json(serde_json::Value::Bool(b)) => Ok(*b),
                HeapObj::Json(_) => Err("JSON value is not a bool".to_string()),
                _ => Err("invalid JSON handle".to_string()),
            })
            .unwrap_or_else(|| Err("invalid JSON handle".to_string()));
        s.release(h);
        out
    });
    match res {
        Ok(b) => {
            clear_err(err_out);
            i64::from(b)
        }
        Err(msg) => {
            write_err(err_out, msg);
            0
        }
    }
}

/// Inserts a deep copy of `val_h` into `obj_h[key_h]`, preventing reference cycles.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_json_set(obj_h: i64, key_h: i64, val_h: i64, err_out: *mut i64) {
    let err = with_store(|s| {
        let key = s.get_str(key_h).unwrap_or_default();
        let val_clone = s
            .with_entry(val_h, |e| match &e.obj {
                HeapObj::Json(v) => Ok(v.clone()),
                _ => Err("invalid JSON value handle".to_string()),
            })
            .unwrap_or_else(|| Err("invalid JSON value handle".to_string()));
        let out = match val_clone {
            Ok(vc) => s
                .with_entry_mut(obj_h, |e| match &mut e.obj {
                    HeapObj::Json(serde_json::Value::Object(map)) => {
                        let prev = map.insert(key.clone(), vc);
                        let cur_depth = json_depth(&serde_json::Value::Object(map.clone()));
                        if cur_depth > MAX_JSON_DEPTH {
                            if let Some(p) = prev {
                                map.insert(key, p);
                            } else {
                                map.remove(&key);
                            }
                            Err(format!(
                                "JSON nesting exceeds maximum depth of {MAX_JSON_DEPTH}"
                            ))
                        } else {
                            Ok(())
                        }
                    }
                    HeapObj::Json(_) => Err("JSON target is not an object".to_string()),
                    _ => Err("invalid JSON object handle".to_string()),
                })
                .unwrap_or_else(|| Err("invalid JSON object handle".to_string())),
            Err(m) => Err(m),
        };
        s.release(val_h);
        s.release(key_h);
        s.release(obj_h);
        out
    });
    match err {
        Ok(()) => clear_err(err_out),
        Err(msg) => write_err(err_out, msg),
    }
}

/// Pushes a deep copy of `val_h` onto `arr_h`, preventing reference cycles.
///
/// # Safety
/// `err_out` must be a valid writable pointer to an `i64`.
#[no_mangle]
pub unsafe extern "C" fn krell_rt_json_push(arr_h: i64, val_h: i64, err_out: *mut i64) {
    let err = with_store(|s| {
        let val_clone = s
            .with_entry(val_h, |e| match &e.obj {
                HeapObj::Json(v) => Ok(v.clone()),
                _ => Err("invalid JSON value handle".to_string()),
            })
            .unwrap_or_else(|| Err("invalid JSON value handle".to_string()));
        let out = match val_clone {
            Ok(vc) => s
                .with_entry_mut(arr_h, |e| match &mut e.obj {
                    HeapObj::Json(serde_json::Value::Array(items)) => {
                        items.push(vc);
                        let cur_depth = json_depth(&serde_json::Value::Array(items.clone()));
                        if cur_depth > MAX_JSON_DEPTH {
                            items.pop();
                            Err(format!(
                                "JSON nesting exceeds maximum depth of {MAX_JSON_DEPTH}"
                            ))
                        } else {
                            Ok(())
                        }
                    }
                    HeapObj::Json(_) => Err("JSON target is not an array".to_string()),
                    _ => Err("invalid JSON array handle".to_string()),
                })
                .unwrap_or_else(|| Err("invalid JSON array handle".to_string())),
            Err(m) => Err(m),
        };
        s.release(val_h);
        s.release(arr_h);
        out
    });
    match err {
        Ok(()) => clear_err(err_out),
        Err(msg) => write_err(err_out, msg),
    }
}

#[no_mangle]
pub extern "C" fn krell_rt_say_float(v: f64) {
    println!("{}", format_float(v));
}

#[no_mangle]
pub extern "C" fn krell_rt_say_bool(v: i64) {
    println!("{}", if v != 0 { "true" } else { "false" });
}

#[no_mangle]
pub extern "C" fn krell_rt_say_string(h: i64) {
    with_store(|s| {
        println!(
            "{}",
            s.get_str(h).unwrap_or_else(|| "<bad string>".to_string())
        )
    });
}

#[no_mangle]
pub extern "C" fn krell_rt_say_heap(h: i64) {
    let s = with_store(|s| s.format_heap(h));
    println!("{}", s);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes tests that assert exact global `krell_rt_live_count()`.
    fn test_store_guard() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn string_new_concat_release() {
        let _g = test_store_guard();
        let a = unsafe { krell_rt_new_string(b"Hello, ".as_ptr() as i64, 7) };
        let b = unsafe { krell_rt_new_string(b"Jojin".as_ptr() as i64, 5) };
        let c = krell_rt_concat(a, b);
        let s = with_store(|st| st.get_str(c)).unwrap();
        assert_eq!(s, "Hello, Jojin");
        assert!(with_store(|st| st.get_str(a)).is_none());
        assert!(with_store(|st| st.get_str(b)).is_none());
        krell_rt_str_release(c);
        assert!(with_store(|st| st.get_str(c)).is_none());
    }

    #[test]
    fn retain_keeps_string() {
        let _g = test_store_guard();
        let a = unsafe { krell_rt_new_string(b"hi".as_ptr() as i64, 2) };
        krell_rt_str_retain(a);
        krell_rt_str_release(a);
        let still = with_store(|st| st.get_str(a));
        assert_eq!(still.as_deref(), Some("hi"));
        krell_rt_str_release(a);
        let gone = with_store(|st| st.get_str(a));
        assert!(gone.is_none());
    }

    #[test]
    fn str_eq_works() {
        let _g = test_store_guard();
        let a = unsafe { krell_rt_new_string(b"abc".as_ptr() as i64, 3) };
        let b = unsafe { krell_rt_new_string(b"abc".as_ptr() as i64, 3) };
        let c = unsafe { krell_rt_new_string(b"def".as_ptr() as i64, 3) };
        assert_eq!(krell_rt_str_eq(a, b), 1);
        assert_eq!(krell_rt_str_eq(a, c), 0);
        krell_rt_str_release(a);
        krell_rt_str_release(b);
        krell_rt_str_release(c);
    }

    #[test]
    fn say_functions_do_not_panic() {
        let _g = test_store_guard();
        krell_rt_say_int(42);
        krell_rt_say_bool(1);
        krell_rt_say_bool(0);
        krell_rt_say_float(3.5);
        let s = unsafe { krell_rt_new_string(b"ok".as_ptr() as i64, 2) };
        krell_rt_say_string(s);
        krell_rt_str_release(s);
    }

    #[test]
    fn m2_iterative_release_100k_deep_chain_reaches_zero() {
        let _g = test_store_guard();
        let mut st = Store::new();
        st.register_struct(0, "Node".to_string(), 2);
        st.register_struct_field(0, 0, "val".to_string(), ValKind::Int);
        st.register_struct_field(0, 1, "next".to_string(), ValKind::Heap);

        let depth = 100_000;
        let mut cur = 0i64;
        for i in 0..depth {
            let children = st.insert(HeapObj::Array {
                elem_kind: ValKind::Heap,
                items: if cur == 0 { Vec::new() } else { vec![cur] },
            });
            let node = st.insert(HeapObj::Struct {
                struct_id: 0,
                fields: vec![i as i64, children],
            });
            cur = node;
        }
        assert_eq!(st.live_count(), depth * 2);
        // Must free all 200,000 objects iteratively without overflowing the stack.
        st.release(cur);
        assert_eq!(st.live_count(), 0);
    }

    #[test]
    fn m2_self_assign_and_array_element_self_assign() {
        let _g = test_store_guard();
        let mut st = Store::new();
        let s = st.insert(HeapObj::Str("hello".to_string()));
        let arr = st.insert(HeapObj::Array {
            elem_kind: ValKind::Heap,
            items: vec![s],
        });

        // Simulate `arr = arr`: retain before release.
        st.retain(arr);
        st.release(arr);
        assert_eq!(st.live_count(), 2);

        // Simulate `arr[0] = arr[0]`: retain element, swap, release old.
        st.retain(arr);
        let elem = match &st.get(arr).unwrap().obj {
            HeapObj::Array { items, .. } => items[0],
            _ => unreachable!(),
        };
        st.retain(elem);
        st.release(arr);
        // Set slot 0 with `elem`, release old.
        let old = match &mut st.get_mut(arr).unwrap().obj {
            HeapObj::Array { items, .. } => {
                let o = items[0];
                items[0] = elem;
                o
            }
            _ => unreachable!(),
        };
        st.release(old);
        assert_eq!(st.live_count(), 2);
        assert_eq!(st.get_str(elem).as_deref(), Some("hello"));

        st.release(arr);
        assert_eq!(st.live_count(), 0);
    }

    #[test]
    fn m2_say_formats_structs_arrays_and_cycles() {
        let _g = test_store_guard();
        let mut st = Store::new();
        st.register_struct(0, "Point".to_string(), 2);
        st.register_struct_field(0, 0, "x".to_string(), ValKind::Int);
        st.register_struct_field(0, 1, "label".to_string(), ValKind::Heap);

        let lbl = st.insert(HeapObj::Str("origin".to_string()));
        let pt = st.insert(HeapObj::Struct {
            struct_id: 0,
            fields: vec![1, lbl],
        });
        assert_eq!(st.format_heap(pt), "Point { x: 1, label: \"origin\" }");

        let arr = st.insert(HeapObj::Array {
            elem_kind: ValKind::Int,
            items: vec![1, 2, 3],
        });
        assert_eq!(st.format_heap(arr), "[1, 2, 3]");

        // Create a deliberate cycle to confirm formatter never hangs/overflows.
        let cyc = st.insert(HeapObj::Array {
            elem_kind: ValKind::Heap,
            items: Vec::new(),
        });
        st.retain(cyc);
        if let Some(entry) = st.get_mut(cyc) {
            if let HeapObj::Array { items, .. } = &mut entry.obj {
                items.push(cyc);
            }
        }
        assert_eq!(st.format_heap(cyc), "[<cycle>]");

        st.release(pt);
        st.release(arr);
        // Break cycle before checking zero leak for non-cyclic objects.
        if let Some(entry) = st.get_mut(cyc) {
            if let HeapObj::Array { items, .. } = &mut entry.obj {
                items.clear();
            }
        }
        st.release(cyc);
        st.release(cyc);
        assert_eq!(st.live_count(), 0);
    }

    #[test]
    fn m2_error_messages_include_file_and_line() {
        let _g = test_store_guard();
        let dz = format_div_zero_error("math.krl", 7);
        assert!(dz.contains("math.krl:7"));
        assert!(dz.contains("division by zero"));

        let oob = format_oob_error("list.krl", 12, 5, 3);
        assert!(oob.contains("list.krl:12"));
        assert!(oob.contains("index 5"));
        assert!(oob.contains("length 3"));
    }

    #[test]
    fn m3_map_insert_overwrite_remove_order_and_zero_leak() {
        let _g = test_store_guard();
        let m = krell_rt_map_new(3, 0); // string -> int
        let k1 = unsafe { krell_rt_new_string(b"a".as_ptr() as i64, 1) };
        let k2 = unsafe { krell_rt_new_string(b"b".as_ptr() as i64, 1) };
        krell_rt_retain(m);
        krell_rt_map_set(m, k1, 10, 1, 0);
        krell_rt_retain(m);
        krell_rt_map_set(m, k2, 20, 1, 0);

        // Overwrite "a" -> preserves order ["a", "b"]
        let k1_dup = unsafe { krell_rt_new_string(b"a".as_ptr() as i64, 1) };
        krell_rt_retain(m);
        krell_rt_map_set(m, k1_dup, 99, 1, 0);

        assert_eq!(with_store(|s| s.format_heap(m)), "{\"a\": 99, \"b\": 20}");

        // Hit does not allocate error
        let mut err = 0i64;
        let q = unsafe { krell_rt_new_string(b"a".as_ptr() as i64, 1) };
        krell_rt_retain(m);
        let got = unsafe { krell_rt_map_get(m, q, 1, 0, &mut err) };
        assert_eq!(err, 0);
        assert_eq!(got, 99);

        // Miss writes error handle
        let qm = unsafe { krell_rt_new_string(b"missing".as_ptr() as i64, 7) };
        krell_rt_retain(m);
        let _ = unsafe { krell_rt_map_get(m, qm, 1, 0, &mut err) };
        assert_ne!(err, 0);
        krell_rt_release(err);

        krell_rt_release(m);
        assert_eq!(krell_rt_live_count(), 0);
    }

    #[test]
    fn m5_contract_steps_memory_and_tighten_only_nesting() {
        let _g = test_store_guard();
        let mut st = Store::new();
        st.push_limit("outer".to_string(), Some(1024), Some(10));
        assert!(st.charge_step("a.krl", 1).is_none()); // outer: 9
        st.push_limit("inner".to_string(), Some(2048), Some(100)); // cannot loosen outer!
        for _ in 0..8 {
            assert!(st.charge_step("a.krl", 2).is_none()); // outer: 1, inner: 92
        }
        let err = st.charge_step("a.krl", 3).expect("outer should hit 0");
        assert!(err.contains("outer"));
        assert!(err.contains("step limit exceeded"));
        st.pop_limit();
        st.pop_limit();

        // Memory tracking frees on release.
        st.push_limit("mem_fn".to_string(), Some(200), None);
        let s1 = st.insert(HeapObj::Str("hello world".to_string()));
        assert!(st.contracts[0].lock().unwrap().mem_used > 0);
        st.release(s1);
        assert_eq!(st.contracts[0].lock().unwrap().mem_used, 0);
        st.pop_limit();
        assert_eq!(st.live_count(), 0);
    }

    #[test]
    fn m5_perm_prefix_traversal_and_tighten_only_nesting() {
        let _g = test_store_guard();
        assert!(path_allowed_by_prefix("data/report.txt", "data/"));
        assert!(path_allowed_by_prefix("data/sub/a.json", "data/"));
        assert!(!path_allowed_by_prefix("data/../secret.txt", "data/"));
        assert!(!path_allowed_by_prefix("other/file.txt", "data/"));

        let mut st = Store::new();
        st.perms.push(PermFrame {
            func_name: "outer".to_string(),
            fs_read: FsPermRule::Prefix("data/".to_string()),
            fs_write: FsPermRule::Deny,
            net: false,
        });
        assert!(st.check_fs_perm("data/ok.txt", false).is_ok());
        assert!(st.check_fs_perm("data/../secret.txt", false).is_err());
        assert!(st.check_fs_perm("data/ok.txt", true).is_err());

        // Inner tries to widen write access -> outer still denies!
        st.perms.push(PermFrame {
            func_name: "inner".to_string(),
            fs_read: FsPermRule::AllowAll,
            fs_write: FsPermRule::AllowAll,
            net: true,
        });
        assert!(st.check_fs_perm("data/ok.txt", true).is_err());
        assert!(st.check_fs_perm("other/secret.txt", false).is_err());
        assert!(st.check_fs_perm("data/ok.txt", false).is_ok());
        st.perms.pop();
        st.perms.pop();
    }

    #[test]
    fn m6_collect_cycles_frees_unreachable_cycles_only() {
        let _g = test_store_guard();
        let mut st = Store::new();
        // Rooted object must survive.
        let keep = st.insert(HeapObj::Str("alive".to_string()));

        // Deliberate 2-node array cycle: a -> b -> a, then drop external refs.
        let a = st.insert(HeapObj::Array {
            elem_kind: ValKind::Heap,
            items: Vec::new(),
        });
        let b = st.insert(HeapObj::Array {
            elem_kind: ValKind::Heap,
            items: Vec::new(),
        });
        st.retain(b);
        if let Some(HeapObj::Array { items, .. }) = st.get_mut(a).map(|e| &mut e.obj) {
            items.push(b);
        }
        st.retain(a);
        if let Some(HeapObj::Array { items, .. }) = st.get_mut(b).map(|e| &mut e.obj) {
            items.push(a);
        }
        // Drop both external refs; cycle keeps internal refcounts == 1.
        st.release(a);
        st.release(b);
        assert_eq!(st.live_count(), 3); // keep + a + b

        let freed = st.collect_cycles();
        assert_eq!(freed, 2);
        assert_eq!(st.live_count(), 1);
        assert_eq!(st.get_str(keep).as_deref(), Some("alive"));

        st.release(keep);
        assert_eq!(st.live_count(), 0);
    }

    #[test]
    fn sec_allow_attacks_traversal_abs_unc_case_and_symlink() {
        let _g = test_store_guard();
        // Traversal
        assert!(!path_allowed_by_prefix("data/../secret.txt", "data/"));
        assert!(!path_allowed_by_prefix(
            "data/sub/../../secret.txt",
            "data/"
        ));
        // Absolute paths must not match a relative prefix
        assert!(!path_allowed_by_prefix("C:/Windows/win.ini", "data/"));
        assert!(!path_allowed_by_prefix(r"C:\Windows\win.ini", "data/"));
        // UNC and extended-length paths must never match a normal prefix
        assert!(!path_allowed_by_prefix(r"\\server\share\file.txt", "data/"));
        assert!(!path_allowed_by_prefix("//server/share/file.txt", "data/"));
        assert!(!path_allowed_by_prefix(r"\\?\C:\Windows\win.ini", "data/"));
        // Windows case insensitivity (case-sensitive on Unix)
        #[cfg(windows)]
        assert!(path_allowed_by_prefix("DATA/ok.txt", "data/"));
        #[cfg(not(windows))]
        assert!(!path_allowed_by_prefix("DATA/ok.txt", "data/"));
        // Non-matching sibling prefix (`data2/` must NOT match `data`)
        assert!(!path_allowed_by_prefix("data2/ok.txt", "data"));
    }

    #[test]
    fn sec_thread_inherits_allow_and_cannot_escape() {
        let _g = test_store_guard();
        unsafe {
            krell_rt_perm_push(
                b"parent".as_ptr() as i64,
                6,
                2,
                b"data/".as_ptr() as i64,
                5,
                0,
                0,
                0,
                0,
            );
        }

        let escaped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let escaped_c = escaped.clone();
        static ESC: std::sync::OnceLock<std::sync::Arc<std::sync::atomic::AtomicBool>> =
            std::sync::OnceLock::new();
        let _ = ESC.set(escaped_c);
        extern "C" fn child() {
            // Child tries to pop parent's permission and widen its own — must NOT escape!
            krell_rt_perm_pop();
            let can_read_secret = with_store(|s| s.check_fs_perm("secret.txt", false).is_ok());
            let can_write = with_store(|s| s.check_fs_perm("data/ok.txt", true).is_ok());
            let can_net = with_store(|s| s.check_net_perm("https://example.com").is_ok());
            // Even without popping, child's inherited perms must block all three.
            let _ = (can_read_secret, can_write, can_net);
        }
        // Test real inheritance without pop:
        static ESC2: std::sync::OnceLock<std::sync::Arc<std::sync::atomic::AtomicBool>> =
            std::sync::OnceLock::new();
        let _ = ESC2.set(escaped.clone());
        extern "C" fn child_strict() {
            let can_read_secret = with_store(|s| s.check_fs_perm("secret.txt", false).is_ok());
            let can_write = with_store(|s| s.check_fs_perm("data/ok.txt", true).is_ok());
            let can_net = with_store(|s| s.check_net_perm("https://example.com").is_ok());
            if can_read_secret || can_write || can_net {
                if let Some(flag) = ESC2.get() {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
        }
        let t1 = krell_rt_spawn(child_strict);
        krell_rt_join(t1);
        // Child popping on its own thread must NOT affect parent's frame.
        let t2 = krell_rt_spawn(child);
        krell_rt_join(t2);
        assert!(with_store(|s| s
            .check_net_perm("https://example.com")
            .is_err()));
        krell_rt_perm_pop();

        assert!(
            !escaped.load(std::sync::atomic::Ordering::SeqCst),
            "spawned thread escaped parent @allow permissions!"
        );
    }

    #[test]
    fn sec_collect_cycles_concurrent_with_threads() {
        let _g = test_store_guard();
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let stop = Arc::new(AtomicBool::new(false));
        let mut workers = Vec::new();
        for _ in 0..4 {
            let stop_c = stop.clone();
            workers.push(std::thread::spawn(move || {
                while !stop_c.load(Ordering::Relaxed) {
                    let s = with_store(|st| st.insert(HeapObj::Str("tmp".to_string())));
                    let a = with_store(|st| {
                        st.insert(HeapObj::Array {
                            elem_kind: ValKind::Heap,
                            items: vec![s],
                        })
                    });
                    krell_rt_release(a);
                }
            }));
        }
        for _ in 0..20 {
            let _ = krell_rt_collect_cycles();
            std::thread::yield_now();
        }
        stop.store(true, Ordering::Relaxed);
        for w in workers {
            w.join().unwrap();
        }
        let _ = krell_rt_collect_cycles();
        assert_eq!(krell_rt_live_count(), 0);
    }

    #[test]
    #[cfg(not(all(windows, target_env = "gnu")))]
    fn sec_https_bad_cert_rejected() {
        use std::io::Write;
        use std::net::TcpListener;
        // Start a fake TLS server that sends an invalid/non-trusted response.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\nnot-tls");
            }
        });
        let res = http_request("GET", &format!("https://127.0.0.1:{port}/"), None);
        let _ = srv.join();
        assert!(res.is_err(), "expected invalid TLS endpoint to be rejected");
    }

    #[test]
    fn sec_limit_per_thread_tree_1_100_nested_and_isolation() {
        let _g = test_store_guard();
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        // 1. Single spawned thread shares parent's step budget (cannot pop or escape).
        unsafe {
            krell_rt_limit_push(b"parent1".as_ptr() as i64, 7, 0, 0, 1, 3);
        }
        static HIT_1: AtomicBool = AtomicBool::new(false);
        extern "C" fn child_1() {
            krell_rt_limit_pop(); // must be a no-op (below floor)
            for _ in 0..3 {
                if with_store(|s| s.charge_step("t.krl", 1)).is_some() {
                    HIT_1.store(true, Ordering::SeqCst);
                }
            }
        }
        let t1 = krell_rt_spawn(child_1);
        krell_rt_join(t1);
        krell_rt_limit_pop();
        assert!(HIT_1.load(Ordering::SeqCst), "1-thread escape succeeded!");

        // 2. 100 spawned threads share a single `steps: 50` budget (no budget multiplication!).
        unsafe {
            krell_rt_limit_push(b"parent100".as_ptr() as i64, 9, 0, 0, 1, 50);
        }
        static HIT_100: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn child_100() {
            if with_store(|s| s.charge_step("t.krl", 2)).is_some() {
                HIT_100.fetch_add(1, Ordering::SeqCst);
            }
        }
        let mut tids = Vec::with_capacity(100);
        for _ in 0..100 {
            tids.push(krell_rt_spawn(child_100));
        }
        for tid in tids {
            krell_rt_join(tid);
        }
        krell_rt_limit_pop();
        assert!(
            HIT_100.load(Ordering::SeqCst) >= 50,
            "100 threads escaped shared 50-step budget! hits={}",
            HIT_100.load(Ordering::SeqCst)
        );

        // 3. Nested spawns (parent -> child -> grandchild) share parent's budget.
        unsafe {
            krell_rt_limit_push(b"root_nest".as_ptr() as i64, 9, 0, 0, 1, 2);
        }
        static NEST_HIT: AtomicBool = AtomicBool::new(false);
        extern "C" fn grandchild() {
            if with_store(|s| s.charge_step("g.krl", 1)).is_some() {
                NEST_HIT.store(true, Ordering::SeqCst);
            }
        }
        extern "C" fn middle_child() {
            let _ = with_store(|s| s.charge_step("m.krl", 1));
            let g = krell_rt_spawn(grandchild);
            krell_rt_join(g);
        }
        let mc = krell_rt_spawn(middle_child);
        krell_rt_join(mc);
        krell_rt_limit_pop();
        assert!(
            NEST_HIT.load(Ordering::SeqCst),
            "nested grandchild escaped root budget!"
        );

        // 4. Parent returns (pops its Arc) before child finishes; child still enforces parent's budget.
        static AFTER_PARENT_HIT: AtomicBool = AtomicBool::new(false);
        extern "C" fn slow_child() {
            std::thread::sleep(std::time::Duration::from_millis(25));
            if with_store(|s| s.charge_step("slow.krl", 1)).is_some() {
                AFTER_PARENT_HIT.store(true, Ordering::SeqCst);
            }
        }
        unsafe {
            krell_rt_limit_push(b"early_parent".as_ptr() as i64, 12, 0, 0, 1, 1);
        }
        let sc = krell_rt_spawn(slow_child);
        krell_rt_limit_pop(); // parent "returns" immediately!
        krell_rt_join(sc);
        assert!(
            AFTER_PARENT_HIT.load(Ordering::SeqCst),
            "child escaped after parent returned!"
        );

        // 5. Unrelated thread is completely unaffected by another thread's limit.
        unsafe {
            krell_rt_limit_push(b"tight_a".as_ptr() as i64, 7, 0, 0, 1, 1);
        }
        let other = std::thread::spawn(|| {
            assert!(
                with_store(|s| s.charge_step("other.krl", 1)).is_none(),
                "unrelated thread was affected by another thread's @limit!"
            );
        });
        other.join().unwrap();
        krell_rt_limit_pop();
    }

    #[test]
    fn scoped_concurrency_joins_races_timeouts_and_inherits_contracts() {
        let _g = test_store_guard();
        use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

        // 1. scope() deterministically joins all spawned children (including nested scopes).
        static SCOPE_COUNT: AtomicI64 = AtomicI64::new(0);
        extern "C" fn slow_inc() {
            std::thread::sleep(std::time::Duration::from_millis(25));
            SCOPE_COUNT.fetch_add(1, Ordering::SeqCst);
        }
        extern "C" fn inner_scope() {
            let _ = krell_rt_spawn(slow_inc);
        }
        extern "C" fn outer_scope() {
            let _ = krell_rt_spawn(slow_inc);
            let _ = krell_rt_spawn(slow_inc);
            krell_rt_scope(inner_scope);
        }
        SCOPE_COUNT.store(0, Ordering::SeqCst);
        krell_rt_scope(outer_scope);
        assert_eq!(SCOPE_COUNT.load(Ordering::SeqCst), 3);

        // 2. race() returns index of the faster worker and joins both before returning.
        static RACE_BOTH_DONE: AtomicI64 = AtomicI64::new(0);
        extern "C" fn slow_a() {
            std::thread::sleep(std::time::Duration::from_millis(60));
            RACE_BOTH_DONE.fetch_add(1, Ordering::SeqCst);
        }
        extern "C" fn fast_b() {
            std::thread::sleep(std::time::Duration::from_millis(5));
            RACE_BOTH_DONE.fetch_add(1, Ordering::SeqCst);
        }
        RACE_BOTH_DONE.store(0, Ordering::SeqCst);
        let winner = krell_rt_race(slow_a, fast_b);
        assert_eq!(winner, 1);
        assert_eq!(
            RACE_BOTH_DONE.load(Ordering::SeqCst),
            2,
            "race must join both workers before returning"
        );

        // 3. join_timeout() returns 0 on timeout, 1 once done, and errors on negative ms.
        extern "C" fn sleeper() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let tid = krell_rt_spawn(sleeper);
        let mut err_h: i64 = 0;
        let bad = unsafe { krell_rt_join_timeout(tid, -5, &mut err_h) };
        assert_eq!(bad, 0);
        assert_ne!(err_h, 0);
        krell_rt_release(err_h);

        let early = unsafe { krell_rt_join_timeout(tid, 5, &mut err_h) };
        assert_eq!(early, 0);
        assert_eq!(err_h, 0);

        let done = unsafe { krell_rt_join_timeout(tid, 500, &mut err_h) };
        assert_eq!(done, 1);
        assert_eq!(err_h, 0);

        // 4. @allow and @limit are inherited inside scope() and race().
        static RACE_DENIED: AtomicBool = AtomicBool::new(false);
        extern "C" fn try_fs() {
            if with_store(|s| s.check_fs_perm("secret.txt", false)).is_err() {
                RACE_DENIED.store(true, Ordering::SeqCst);
            }
        }
        extern "C" fn noop() {}
        unsafe {
            krell_rt_perm_push(b"scoped_parent".as_ptr() as i64, 13, 0, 0, 0, 0, 0, 0, 0);
        }
        RACE_DENIED.store(false, Ordering::SeqCst);
        let _ = krell_rt_race(try_fs, noop);
        krell_rt_perm_pop();
        assert!(RACE_DENIED.load(Ordering::SeqCst));
    }

    #[test]
    fn test_scoped_mocks_respect_allow_and_test_mode() {
        let _g = test_store_guard();
        struct TestModeGuard;
        impl Drop for TestModeGuard {
            fn drop(&mut self) {
                std::env::remove_var("KRELL_TEST_MODE");
            }
        }
        let _tm = TestModeGuard;
        // Test-mode gated unit check using a fresh in-memory mock map.
        let path = "virtual/hello.txt";
        let url = "http://mock.local/ping";
        {
            let mut mocks = test_mocks().lock().unwrap_or_else(|e| e.into_inner());
            mocks.fs.insert(path.to_string(), "hello".to_string());
            mocks.http.insert(url.to_string(), "pong".to_string());
        }
        std::env::set_var("KRELL_TEST_MODE", "1");

        // 1. file_exists / read_file / write_file / append_file hit in-memory mocks.
        let ph = with_store(|s| s.insert(HeapObj::Str(path.to_string())));
        assert_eq!(krell_rt_file_exists(ph), 1);

        let ph = with_store(|s| s.insert(HeapObj::Str(path.to_string())));
        let mut err_h: i64 = 0;
        let ch = unsafe { krell_rt_read_file(ph, &mut err_h) };
        assert_eq!(err_h, 0);
        let got = with_store(|s| {
            let v = s.get_str(ch).unwrap_or_default();
            s.release(ch);
            v
        });
        assert_eq!(got, "hello");

        let ph = with_store(|s| s.insert(HeapObj::Str(path.to_string())));
        let wh = with_store(|s| s.insert(HeapObj::Str("hi".to_string())));
        unsafe { krell_rt_write_file(ph, wh, &mut err_h) };
        assert_eq!(err_h, 0);

        let ph = with_store(|s| s.insert(HeapObj::Str(path.to_string())));
        let ah = with_store(|s| s.insert(HeapObj::Str("!".to_string())));
        unsafe { krell_rt_append_file(ph, ah, &mut err_h) };
        assert_eq!(err_h, 0);

        let ph = with_store(|s| s.insert(HeapObj::Str(path.to_string())));
        let ch2 = unsafe { krell_rt_read_file(ph, &mut err_h) };
        assert_eq!(err_h, 0);
        let got2 = with_store(|s| {
            let v = s.get_str(ch2).unwrap_or_default();
            s.release(ch2);
            v
        });
        assert_eq!(got2, "hi!");

        // 2. http_get / http_post hit in-memory mocks.
        let uh = with_store(|s| s.insert(HeapObj::Str(url.to_string())));
        let rh = unsafe { krell_rt_http_get(uh, &mut err_h) };
        assert_eq!(err_h, 0);
        let body = with_store(|s| {
            let v = s.get_str(rh).unwrap_or_default();
            s.release(rh);
            v
        });
        assert_eq!(body, "pong");

        let uh = with_store(|s| s.insert(HeapObj::Str(url.to_string())));
        let bh = with_store(|s| s.insert(HeapObj::Str("{\"ok\":true}".to_string())));
        let rh2 = unsafe { krell_rt_http_post(uh, bh, &mut err_h) };
        assert_eq!(err_h, 0);
        with_store(|s| s.release(rh2));

        // 3. Denied @allow STILL fails even when mocked!
        unsafe {
            krell_rt_perm_push(b"deny_all".as_ptr() as i64, 8, 0, 0, 0, 0, 0, 0, 0);
        }
        let ph = with_store(|s| s.insert(HeapObj::Str(path.to_string())));
        let denied_fs = unsafe { krell_rt_read_file(ph, &mut err_h) };
        assert_eq!(denied_fs, 0);
        assert_ne!(err_h, 0);
        let msg = with_store(|s| {
            let v = s.get_str(err_h).unwrap_or_default();
            s.release(err_h);
            v
        });
        assert!(msg.contains("permission denied"), "got: {msg}");

        let uh = with_store(|s| s.insert(HeapObj::Str(url.to_string())));
        let denied_net = unsafe { krell_rt_http_get(uh, &mut err_h) };
        assert_eq!(denied_net, 0);
        assert_ne!(err_h, 0);
        with_store(|s| s.release(err_h));
        krell_rt_perm_pop();

        // 4. mock_reset clears all mocks cleanly.
        krell_rt_mock_reset();
        {
            let mocks = test_mocks().lock().unwrap_or_else(|e| e.into_inner());
            assert!(mocks.fs.is_empty());
            assert!(mocks.http.is_empty());
        }
        std::env::remove_var("KRELL_TEST_MODE");
    }

    #[test]
    fn property_generators_are_deterministic_and_shrink_counterexamples() {
        let _g = test_store_guard();
        // 1. Same seed yields identical sequence across int, float, bool, string, array.
        krell_rt_prop_seed(12345);
        let a_i = krell_rt_prop_int(-100, 100);
        let a_f = krell_rt_prop_float(0.0, 10.0);
        let a_b = krell_rt_prop_bool();
        let a_s = krell_rt_prop_string(16);
        let a_arr = krell_rt_prop_int_array(8, -5, 5);

        krell_rt_prop_seed(12345);
        let b_i = krell_rt_prop_int(-100, 100);
        let b_f = krell_rt_prop_float(0.0, 10.0);
        let b_b = krell_rt_prop_bool();
        let b_s = krell_rt_prop_string(16);
        let b_arr = krell_rt_prop_int_array(8, -5, 5);

        assert_eq!(a_i, b_i);
        assert_eq!(a_f.to_bits(), b_f.to_bits());
        assert_eq!(a_b, b_b);
        with_store(|s| {
            assert_eq!(s.get_str(a_s), s.get_str(b_s));
            s.release(a_s);
            s.release(b_s);
            s.release(a_arr);
            s.release(b_arr);
        });

        // 2. Passing property returns 1.
        extern "C" fn always_ok(x: i64) -> i64 {
            i64::from(x.wrapping_add(0) == x)
        }
        let n1 = with_store(|s| s.insert(HeapObj::Str("identity".to_string())));
        krell_rt_prop_seed(99);
        assert_eq!(krell_rt_prop_check_int(n1, 50, -100, 100, always_ok), 1);

        // 3. Failing property shrinks to minimal counterexample (x < 10 fails at 10).
        extern "C" fn lt_ten(x: i64) -> i64 {
            if x < 10 {
                1
            } else {
                0
            }
        }
        let minimal = shrink_int_counterexample(87, 0, 100, lt_ten);
        assert_eq!(minimal, 10);
        let n2 = with_store(|s| s.insert(HeapObj::Str("lt_ten".to_string())));
        krell_rt_prop_seed(42);
        assert_eq!(krell_rt_prop_check_int(n2, 200, 0, 100, lt_ten), 0);
    }

    #[test]
    fn http_stream_mock_chunks_perms_and_close() {
        let _guard = test_store_guard();
        struct TestModeGuard;
        impl Drop for TestModeGuard {
            fn drop(&mut self) {
                std::env::remove_var("KRELL_TEST_MODE");
            }
        }
        let _tm = TestModeGuard;
        std::env::set_var("KRELL_TEST_MODE", "1");
        let url = "http://mock.krell.test/sse";
        let sse = "data: one\r\n\r\ndata: two\n\ndata: [DONE]";

        // Register mock via krell_rt_mock_http.
        let uh = with_store(|s| s.insert(HeapObj::Str(url.to_string())));
        let rh = with_store(|s| s.insert(HeapObj::Str(sse.to_string())));
        krell_rt_mock_http(uh, rh);

        // Invalid method fails cleanly with explicit error.
        let mut err_h = 0i64;
        let mh = with_store(|s| s.insert(HeapObj::Str("DELETE".to_string())));
        let uh = with_store(|s| s.insert(HeapObj::Str(url.to_string())));
        let bh = with_store(|s| s.insert(HeapObj::Str(String::new())));
        let bad_h = unsafe { krell_rt_http_stream_open(mh, uh, bh, &mut err_h) };
        assert_eq!(bad_h, 0);
        assert_ne!(err_h, 0);
        let bad_msg = with_store(|s| {
            let m = s.get_str(err_h).unwrap_or_default();
            s.release(err_h);
            m
        });
        assert!(bad_msg.contains("unsupported method"), "got: {bad_msg}");

        // Valid open streams line-by-line, preserving blank SSE separator lines.
        let mh = with_store(|s| s.insert(HeapObj::Str("POST".to_string())));
        let uh = with_store(|s| s.insert(HeapObj::Str(url.to_string())));
        let bh = with_store(|s| s.insert(HeapObj::Str("{\"prompt\":\"hi\"}".to_string())));
        let h = unsafe { krell_rt_http_stream_open(mh, uh, bh, &mut err_h) };
        assert!(h > 0 && err_h == 0);

        let expected = ["data: one\n", "\n", "data: two\n", "\n", "data: [DONE]", ""];
        for exp in expected {
            let ch = unsafe { krell_rt_http_stream_next(h, &mut err_h) };
            assert_eq!(err_h, 0);
            let got = with_store(|s| {
                let v = s.get_str(ch).unwrap_or_default();
                s.release(ch);
                v
            });
            assert_eq!(got, exp);
        }

        // Mid-stream @allow(net: false) denies next read on an open handle.
        unsafe {
            krell_rt_perm_push(b"deny_net".as_ptr() as i64, 8, 0, 0, 0, 0, 0, 1, 0);
        }
        let ch = unsafe { krell_rt_http_stream_next(h, &mut err_h) };
        assert_eq!(ch, 0);
        assert_ne!(err_h, 0);
        let perm_msg = with_store(|s| {
            let m = s.get_str(err_h).unwrap_or_default();
            s.release(err_h);
            m
        });
        assert!(perm_msg.contains("permission denied"), "got: {perm_msg}");

        // Opening with @allow(net: false) also fails before mock lookup.
        let mh = with_store(|s| s.insert(HeapObj::Str("GET".to_string())));
        let uh = with_store(|s| s.insert(HeapObj::Str(url.to_string())));
        let bh = with_store(|s| s.insert(HeapObj::Str(String::new())));
        let denied_h = unsafe { krell_rt_http_stream_open(mh, uh, bh, &mut err_h) };
        assert_eq!(denied_h, 0);
        assert_ne!(err_h, 0);
        with_store(|s| s.release(err_h));
        krell_rt_perm_pop();

        // Close is idempotent; reading after close returns an explicit error.
        krell_rt_http_stream_close(h);
        krell_rt_http_stream_close(h);
        let after_close = unsafe { krell_rt_http_stream_next(h, &mut err_h) };
        assert_eq!(after_close, 0);
        assert_ne!(err_h, 0);
        with_store(|s| s.release(err_h));

        krell_rt_mock_reset();
    }
}
