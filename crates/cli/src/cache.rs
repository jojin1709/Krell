//! Per-module incremental check cache for `krell check` and `krell lsp`.
//!
//! Keys are derived from:
//! - compiler crate version (`CARGO_PKG_VERSION`)
//! - canonical module path
//! - exact source content bytes
//! - nearest `krell.toml` and `krell.lock` contents (when present)
//! - sorted transitive import module keys

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::Diag;

const CACHE_SCHEMA_VERSION: &str = "1";

#[inline]
fn fnv1a_update(mut h: u64, bytes: &[u8]) -> u64 {
    const FNV_PRIME: u64 = 0x0000_0100_0000_01B3;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

pub fn hash_bytes_hex(parts: &[&[u8]]) -> String {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for part in parts {
        h = fnv1a_update(h, &(part.len() as u64).to_le_bytes());
        h = fnv1a_update(h, part);
        h = fnv1a_update(h, &[0xFF]);
    }
    format!("{h:016x}")
}

/// Walk upward from `start` looking for a directory containing `krell.toml`.
/// Falls back to `start` (or `.`).
pub fn find_project_root(start: &Path) -> PathBuf {
    let mut cur = if start.is_file() {
        start.parent().unwrap_or_else(|| Path::new("."))
    } else if !start.as_os_str().is_empty() {
        start
    } else {
        Path::new(".")
    };
    let origin = cur.to_path_buf();
    loop {
        if cur.join("krell.toml").exists() {
            return cur.to_path_buf();
        }
        match cur.parent() {
            Some(p) if p != cur => cur = p,
            _ => return origin,
        }
    }
}

/// Cache directory used by `krell check`.
pub fn cache_dir_for(entry_path: &Path) -> PathBuf {
    let root = find_project_root(entry_path);
    root.join(".krell-cache").join("check")
}

/// Cache directory used by incremental native `krell build` object caching.
pub fn obj_cache_dir_for(entry_path: &Path) -> PathBuf {
    let root = find_project_root(entry_path);
    root.join(".krell-cache").join("obj")
}

/// Load a cached compiled native object file from `.krell-cache/obj/`.
pub fn load_obj(cache_dir: &Path, key: &str) -> Option<Vec<u8>> {
    fs::read(cache_dir.join(format!("{key}.obj"))).ok()
}

/// Persist a compiled native object file to `.krell-cache/obj/` (best-effort atomic write).
pub fn save_obj(cache_dir: &Path, key: &str, bytes: &[u8]) {
    if fs::create_dir_all(cache_dir).is_err() {
        return;
    }
    let final_path = cache_dir.join(format!("{key}.obj"));
    let tmp_path = cache_dir.join(format!("{key}.{}.tmp", std::process::id()));
    if fs::write(&tmp_path, bytes).is_ok() && fs::rename(&tmp_path, &final_path).is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
}

/// Hash the nearest `krell.toml` and `krell.lock` state for a project root.
fn project_config_hash(root: &Path) -> String {
    let toml_bytes = fs::read(root.join("krell.toml")).unwrap_or_default();
    let lock_bytes = fs::read(root.join("krell.lock")).unwrap_or_default();
    let has_toml = u8::from(root.join("krell.toml").exists());
    let has_lock = u8::from(root.join("krell.lock").exists());
    hash_bytes_hex(&[&[has_toml], &toml_bytes, &[has_lock], &lock_bytes])
}

/// Compute a deterministic cache key for `file_path` with contents `source`,
/// folding in compiler version, `krell.toml`/`krell.lock`, and transitive imports.
///
/// Returns `None` if an imported file is missing (deleted/moved) or if an import
/// cycle is encountered, ensuring callers run a fresh check instead of serving
/// stale cached results.
pub fn compute_module_key(
    file_path: &Path,
    source: &str,
    overrides: &HashMap<PathBuf, String>,
    visiting: &mut HashSet<PathBuf>,
) -> Option<String> {
    let canon = fs::canonicalize(file_path).unwrap_or_else(|_| file_path.to_path_buf());
    if !visiting.insert(canon.clone()) {
        return None;
    }

    let base_dir = file_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let root = find_project_root(base_dir);
    let cfg_hash = project_config_hash(&root);

    // Best-effort extraction of `import "..."` targets using the real lexer/parser.
    // If lex/parse fails, we still compute a key over the exact source bytes so
    // repeated checks on the same broken file can hit the cache safely.
    let mut dep_keys: Vec<(String, String)> = Vec::new();
    if let Ok(tokens) = lexer::lex(source) {
        if let Ok(ast) = parser::parse(&tokens) {
            for imp in &ast.imports {
                let mut candidate = base_dir.join(&imp.path);
                if !candidate.exists() {
                    if let Some(dep) =
                        crate::manifest::resolve_dependency_entry(&imp.path, base_dir)
                    {
                        candidate = dep;
                    }
                }
                let dep_canon = match fs::canonicalize(&candidate) {
                    Ok(c) => c,
                    Err(_) => {
                        visiting.remove(&canon);
                        return None;
                    }
                };
                let dep_src = if let Some(ov) = overrides.get(&dep_canon) {
                    ov.clone()
                } else {
                    match fs::read_to_string(&dep_canon) {
                        Ok(s) => s,
                        Err(_) => {
                            visiting.remove(&canon);
                            return None;
                        }
                    }
                };
                let dep_key = compute_module_key(&dep_canon, &dep_src, overrides, visiting)?;
                dep_keys.push((dep_canon.to_string_lossy().into_owned(), dep_key));
            }
        }
    }
    visiting.remove(&canon);

    dep_keys.sort();
    let canon_str = canon.to_string_lossy();
    let mut parts: Vec<Vec<u8>> = vec![
        CACHE_SCHEMA_VERSION.as_bytes().to_vec(),
        env!("CARGO_PKG_VERSION").as_bytes().to_vec(),
        canon_str.as_bytes().to_vec(),
        cfg_hash.into_bytes(),
        source.as_bytes().to_vec(),
    ];
    for (p, k) in dep_keys {
        parts.push(p.into_bytes());
        parts.push(k.into_bytes());
    }
    let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    Some(hash_bytes_hex(&refs))
}

fn escape_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn entry_path(cache_dir: &Path, key: &str) -> PathBuf {
    cache_dir.join(format!("{key}.entry"))
}

/// Load a cached check result from disk.
pub fn load_entry(cache_dir: &Path, key: &str) -> Option<Result<(), Diag>> {
    let text = fs::read_to_string(entry_path(cache_dir, key)).ok()?;
    let mut lines = text.lines();
    match lines.next()? {
        "status=ok" => Some(Ok(())),
        "status=err" => {
            let mut file = None;
            let mut line = None;
            let mut col = None;
            let mut message = None;
            let mut help = None;
            for l in lines {
                if let Some(v) = l.strip_prefix("file=") {
                    file = Some(unescape_field(v));
                } else if let Some(v) = l.strip_prefix("line=") {
                    line = v.parse::<usize>().ok();
                } else if let Some(v) = l.strip_prefix("col=") {
                    col = v.parse::<usize>().ok();
                } else if let Some(v) = l.strip_prefix("message=") {
                    message = Some(unescape_field(v));
                } else if let Some(v) = l.strip_prefix("help=") {
                    help = Some(unescape_field(v));
                }
            }
            Some(Err(Diag {
                file: file?,
                line: line?,
                col: col?,
                message: message?,
                help: help?,
            }))
        }
        _ => None,
    }
}

/// Persist a check result to the on-disk per-module cache (best-effort).
pub fn save_entry(cache_dir: &Path, key: &str, result: &Result<(), Diag>) {
    if fs::create_dir_all(cache_dir).is_err() {
        return;
    }
    let body = match result {
        Ok(()) => "status=ok\n".to_string(),
        Err(d) => format!(
            "status=err\nfile={}\nline={}\ncol={}\nmessage={}\nhelp={}\n",
            escape_field(&d.file),
            d.line,
            d.col,
            escape_field(&d.message),
            escape_field(&d.help),
        ),
    };
    let final_path = entry_path(cache_dir, key);
    let tmp_path = cache_dir.join(format!("{key}.{}.tmp", std::process::id()));
    if fs::write(&tmp_path, body).is_ok() && fs::rename(&tmp_path, &final_path).is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
}

/// In-memory per-document check cache for `krell lsp` v2.
#[derive(Default)]
pub struct MemCheckCache {
    entries: HashMap<String, (String, Option<Diag>)>,
}

impl MemCheckCache {
    pub fn get(&self, uri: &str, key: &str) -> Option<Option<Diag>> {
        self.entries
            .get(uri)
            .filter(|(k, _)| k == key)
            .map(|(_, d)| d.clone())
    }

    pub fn insert(&mut self, uri: String, key: String, diag: Option<Diag>) {
        self.entries.insert(uri, (key, diag));
    }

    pub fn invalidate(&mut self, uri: &str) {
        self.entries.remove(uri);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "krell_cache_unit_{}_{}_{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cache_round_trips_ok_and_error_entries() {
        let dir = temp_dir("roundtrip");
        let cache = dir.join("check");

        save_entry(&cache, "k_ok", &Ok(()));
        assert!(matches!(load_entry(&cache, "k_ok"), Some(Ok(()))));

        let err = Diag {
            file: r"C:\proj\main.krl".to_string(),
            line: 12,
            col: 5,
            message: "type mismatch\nline two".to_string(),
            help: "use `int`".to_string(),
        };
        save_entry(&cache, "k_err", &Err(err.clone()));
        match load_entry(&cache, "k_err") {
            Some(Err(got)) => {
                assert_eq!(got.file, err.file);
                assert_eq!(got.line, err.line);
                assert_eq!(got.col, err.col);
                assert_eq!(got.message, err.message);
                assert_eq!(got.help, err.help);
            }
            other => panic!("expected cached err, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_key_changes_on_edit_manifest_lock_and_transitive_import() {
        let dir = temp_dir("invalidate");
        let toml = dir.join("krell.toml");
        let lock = dir.join("krell.lock");
        let leaf = dir.join("leaf.krl");
        let mid = dir.join("mid.krl");
        let main = dir.join("main.krl");
        let unrelated = dir.join("other.krl");

        fs::write(&toml, "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n").unwrap();
        fs::write(&leaf, "pub fun val() -> int { return 1 }\n").unwrap();
        fs::write(
            &mid,
            "import \"leaf.krl\" as l\npub fun get() -> int { return l.val() }\n",
        )
        .unwrap();
        let main_src = "import \"mid.krl\" as m\nfun main() { say(m.get()) }\n";
        fs::write(&main, main_src).unwrap();
        let other_src = "fun main() { say(1) }\n";
        fs::write(&unrelated, other_src).unwrap();

        let ov = HashMap::new();
        let k_main_0 = compute_module_key(&main, main_src, &ov, &mut HashSet::new()).unwrap();
        let k_other_0 =
            compute_module_key(&unrelated, other_src, &ov, &mut HashSet::new()).unwrap();

        // Editing leaf changes main's transitive key, NOT unrelated's key.
        fs::write(&leaf, "pub fun val() -> int { return 2 }\n").unwrap();
        let k_main_1 = compute_module_key(&main, main_src, &ov, &mut HashSet::new()).unwrap();
        let k_other_1 =
            compute_module_key(&unrelated, other_src, &ov, &mut HashSet::new()).unwrap();
        assert_ne!(k_main_0, k_main_1);
        assert_eq!(k_other_0, k_other_1);

        // Editing krell.toml invalidates keys.
        fs::write(&toml, "[package]\nname = \"demo\"\nversion = \"0.2.0\"\n").unwrap();
        let k_main_2 = compute_module_key(&main, main_src, &ov, &mut HashSet::new()).unwrap();
        assert_ne!(k_main_1, k_main_2);

        // Adding/changing krell.lock invalidates keys.
        fs::write(&lock, "version = 1\n").unwrap();
        let k_main_3 = compute_module_key(&main, main_src, &ov, &mut HashSet::new()).unwrap();
        assert_ne!(k_main_2, k_main_3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_import_returns_none_never_stale() {
        let dir = temp_dir("missing");
        let main = dir.join("main.krl");
        let src = "import \"deleted.krl\" as d\nfun main() { say(d.x()) }\n";
        fs::write(&main, src).unwrap();

        let key = compute_module_key(&main, src, &HashMap::new(), &mut HashSet::new());
        assert!(key.is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
