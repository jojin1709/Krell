//! Minimal `krell.toml` project manifest loader (zero extra dependencies).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dependency {
    Path(PathBuf),
    Git {
        url: String,
        branch: Option<String>,
        tag: Option<String>,
        rev: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub entry: String,
    pub dependencies: HashMap<String, Dependency>,
    pub link_libs: Vec<String>,
    pub link_paths: Vec<String>,
}

fn parse_string_list(val: &str, line_no: usize, key: &str) -> Result<Vec<String>, String> {
    let inner = val
        .trim()
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .ok_or_else(|| {
            format!("krell.toml line {line_no}: `{key}` must be a list of double-quoted strings")
        })?;
    let mut out = Vec::new();
    for item in inner.split(',') {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let s = unquote_str(trimmed).ok_or_else(|| {
            format!(
                "krell.toml line {line_no}: each entry in `{key}` must be a double-quoted string"
            )
        })?;
        if s.is_empty() || s.starts_with('-') || s.contains('\0') {
            return Err(format!(
                "krell.toml line {line_no}: invalid value `{s}` in `{key}`"
            ));
        }
        out.push(s.to_string());
    }
    Ok(out)
}

fn is_valid_dep_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_valid_git_url(url: &str) -> bool {
    !url.is_empty()
        && !url.starts_with('-')
        && (url.starts_with("https://")
            || url.starts_with("http://")
            || url.starts_with("file://")
            || url.starts_with("git@"))
}

fn is_valid_git_ref(r: &str) -> bool {
    !r.is_empty() && !r.starts_with('-') && !r.contains("..") && !r.contains('\0')
}

fn unquote_str(s: &str) -> Option<&str> {
    s.trim().strip_prefix('"').and_then(|v| v.strip_suffix('"'))
}

/// Parse a minimal `krell.toml` containing `[package]` and optional `[dependencies]`.
pub fn parse_manifest(src: &str) -> Result<Manifest, String> {
    let mut section = String::new();
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut entry: Option<String> = None;
    let mut dependencies: HashMap<String, Dependency> = HashMap::new();
    let mut link_libs: Vec<String> = Vec::new();
    let mut link_paths: Vec<String> = Vec::new();

    for (idx, raw) in src.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = rest.trim().to_string();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("krell.toml line {line_no}: expected `key = value`"));
        };
        let key = k.trim();
        let val = v.trim();
        if section == "package" {
            let Some(unquoted) = unquote_str(val) else {
                return Err(format!(
                    "krell.toml line {line_no}: value for `{key}` must be a double-quoted string"
                ));
            };
            match key {
                "name" => name = Some(unquoted.to_string()),
                "version" => version = Some(unquoted.to_string()),
                "entry" => entry = Some(unquoted.to_string()),
                _ => {}
            }
        } else if section == "dependencies" {
            if !is_valid_dep_name(key) {
                return Err(format!(
                    "krell.toml line {line_no}: invalid dependency name `{key}`"
                ));
            }
            let dep = if let Some(unquoted) = unquote_str(val) {
                Dependency::Path(PathBuf::from(unquoted))
            } else if let Some(inner) = val.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                let mut path_val = None;
                let mut git_val = None;
                let mut branch_val = None;
                let mut tag_val = None;
                let mut rev_val = None;
                for pair in inner.split(',') {
                    if let Some((pk, pv)) = pair.split_once('=') {
                        let Some(parsed) = unquote_str(pv) else {
                            continue;
                        };
                        match pk.trim() {
                            "path" => path_val = Some(parsed.to_string()),
                            "git" => git_val = Some(parsed.to_string()),
                            "branch" => branch_val = Some(parsed.to_string()),
                            "tag" => tag_val = Some(parsed.to_string()),
                            "rev" => rev_val = Some(parsed.to_string()),
                            _ => {}
                        }
                    }
                }
                if let Some(p) = path_val {
                    Dependency::Path(PathBuf::from(p))
                } else if let Some(url) = git_val {
                    if !is_valid_git_url(&url) {
                        return Err(format!(
                            "krell.toml line {line_no}: invalid git URL `{url}` for dependency `{key}`"
                        ));
                    }
                    for r in [&branch_val, &tag_val, &rev_val].into_iter().flatten() {
                        if !is_valid_git_ref(r) {
                            return Err(format!(
                                "krell.toml line {line_no}: invalid git ref `{r}` for dependency `{key}`"
                            ));
                        }
                    }
                    Dependency::Git {
                        url,
                        branch: branch_val,
                        tag: tag_val,
                        rev: rev_val,
                    }
                } else {
                    return Err(format!(
                        "krell.toml line {line_no}: dependency `{key}` must specify `path = \"...\"` or `git = \"...\"`"
                    ));
                }
            } else {
                return Err(format!(
                    "krell.toml line {line_no}: dependency `{key}` must be `\"path\"`, `{{ path = \"...\" }}`, or `{{ git = \"...\" }}`"
                ));
            };
            dependencies.insert(key.to_string(), dep);
        } else if section == "link" {
            match key {
                "libs" => link_libs = parse_string_list(val, line_no, "libs")?,
                "paths" => link_paths = parse_string_list(val, line_no, "paths")?,
                _ => {}
            }
        }
    }

    Ok(Manifest {
        name: name.unwrap_or_else(|| "app".to_string()),
        version: version.unwrap_or_else(|| "0.1.0".to_string()),
        entry: entry.unwrap_or_else(|| "main.krl".to_string()),
        dependencies,
        link_libs,
        link_paths,
    })
}

/// Discover `[link]` libraries and search paths from the nearest `krell.toml`
/// walking upward from `source_path`. Relative paths resolve against the
/// directory containing `krell.toml`.
pub fn load_link_config(source_path: &Path) -> (Vec<String>, Vec<PathBuf>) {
    let mut cur = if source_path.is_dir() {
        source_path.to_path_buf()
    } else {
        source_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    };
    loop {
        let candidate = cur.join("krell.toml");
        if candidate.is_file() {
            if let Ok(src) = fs::read_to_string(&candidate) {
                if let Ok(m) = parse_manifest(&src) {
                    let paths = m
                        .link_paths
                        .into_iter()
                        .map(|p| {
                            let pb = PathBuf::from(p);
                            if pb.is_absolute() {
                                pb
                            } else {
                                cur.join(pb)
                            }
                        })
                        .collect();
                    return (m.link_libs, paths);
                }
            }
            return (Vec::new(), Vec::new());
        }
        if !cur.pop() {
            break;
        }
    }
    (Vec::new(), Vec::new())
}

fn find_dep_entry_in_dir(dep_dir: &Path) -> Option<PathBuf> {
    if dep_dir.is_file() {
        return Some(dep_dir.to_path_buf());
    }
    let dep_manifest = dep_dir.join("krell.toml");
    if dep_manifest.is_file() {
        let dsrc = fs::read_to_string(&dep_manifest).ok()?;
        let dm = parse_manifest(&dsrc).ok()?;
        return Some(dep_dir.join(dm.entry));
    }
    let lib = dep_dir.join("lib.krl");
    if lib.is_file() {
        return Some(lib);
    }
    let main = dep_dir.join("main.krl");
    if main.is_file() {
        return Some(main);
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedDep {
    pub url: String,
    pub rev: String,
}

/// Parse a `krell.lock` file mapping dependency names to pinned git commits.
pub fn parse_lockfile(src: &str) -> HashMap<String, LockedDep> {
    let mut out = HashMap::new();
    let mut in_deps = false;
    for raw in src.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(sec) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            in_deps = sec.trim() == "dependencies";
            continue;
        }
        if !in_deps {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let name = k.trim();
        let Some(inner) = v.trim().strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
            continue;
        };
        let mut url = None;
        let mut rev = None;
        for pair in inner.split(',') {
            if let Some((pk, pv)) = pair.split_once('=') {
                let Some(val) = unquote_str(pv) else {
                    continue;
                };
                match pk.trim() {
                    "url" => url = Some(val.to_string()),
                    "rev" => rev = Some(val.to_string()),
                    _ => {}
                }
            }
        }
        if let (Some(url), Some(rev)) = (url, rev) {
            if is_valid_dep_name(name) && is_valid_git_url(&url) && is_valid_git_ref(&rev) {
                out.insert(name.to_string(), LockedDep { url, rev });
            }
        }
    }
    out
}

/// Format a `Manifest` deterministically into `krell.toml` syntax.
pub fn format_manifest(m: &Manifest) -> String {
    let mut out = format!(
        "[package]\nname = \"{}\"\nversion = \"{}\"\nentry = \"{}\"\n",
        m.name, m.version, m.entry
    );
    if !m.dependencies.is_empty() {
        out.push_str("\n[dependencies]\n");
        let mut keys: Vec<&String> = m.dependencies.keys().collect();
        keys.sort();
        for k in keys {
            match &m.dependencies[k] {
                Dependency::Path(p) => {
                    let s = p.to_string_lossy().replace('\\', "/");
                    out.push_str(&format!("{k} = {{ path = \"{s}\" }}\n"));
                }
                Dependency::Git {
                    url,
                    branch,
                    tag,
                    rev,
                } => {
                    let mut parts = vec![format!("git = \"{url}\"")];
                    if let Some(b) = branch {
                        parts.push(format!("branch = \"{b}\""));
                    }
                    if let Some(t) = tag {
                        parts.push(format!("tag = \"{t}\""));
                    }
                    if let Some(r) = rev {
                        parts.push(format!("rev = \"{r}\""));
                    }
                    out.push_str(&format!("{k} = {{ {} }}\n", parts.join(", ")));
                }
            }
        }
    }
    if !m.link_libs.is_empty() || !m.link_paths.is_empty() {
        out.push_str("\n[link]\n");
        if !m.link_libs.is_empty() {
            let libs: Vec<String> = m.link_libs.iter().map(|s| format!("\"{s}\"")).collect();
            out.push_str(&format!("libs = [{}]\n", libs.join(", ")));
        }
        if !m.link_paths.is_empty() {
            let paths: Vec<String> = m.link_paths.iter().map(|s| format!("\"{s}\"")).collect();
            out.push_str(&format!("paths = [{}]\n", paths.join(", ")));
        }
    }
    out
}

/// Add or update a dependency in `krell.toml` (and pin git deps in `krell.lock`).
pub fn cmd_add(
    manifest_dir: &Path,
    name: &str,
    path: Option<&str>,
    git: Option<&str>,
    branch: Option<&str>,
    tag: Option<&str>,
    rev: Option<&str>,
) -> Result<(), String> {
    if !is_valid_dep_name(name) {
        return Err(format!(
            "invalid dependency name `{name}` (use ASCII letters, digits, `_`, or `-`)"
        ));
    }
    let dep = match (path, git) {
        (Some(p), None) => {
            if p.is_empty() || p.contains('\0') {
                return Err("dependency path cannot be empty".to_string());
            }
            Dependency::Path(PathBuf::from(p))
        }
        (None, Some(url)) => {
            if !is_valid_git_url(url) {
                return Err(format!("invalid git URL `{url}`"));
            }
            for r in [branch, tag, rev].into_iter().flatten() {
                if !is_valid_git_ref(r) {
                    return Err(format!("invalid git ref `{r}`"));
                }
            }
            Dependency::Git {
                url: url.to_string(),
                branch: branch.map(str::to_string),
                tag: tag.map(str::to_string),
                rev: rev.map(str::to_string),
            }
        }
        _ => return Err("specify exactly one of `--path <dir>` or `--git <url>`".to_string()),
    };

    let manifest_path = manifest_dir.join("krell.toml");
    let mut manifest = if manifest_path.is_file() {
        let src = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("could not read {}: {e}", manifest_path.display()))?;
        parse_manifest(&src)?
    } else {
        let pkg_name = manifest_dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("app")
            .to_string();
        Manifest {
            name: pkg_name,
            version: "0.1.0".to_string(),
            entry: "main.krl".to_string(),
            dependencies: HashMap::new(),
            link_libs: Vec::new(),
            link_paths: Vec::new(),
        }
    };

    manifest.dependencies.insert(name.to_string(), dep.clone());
    fs::write(&manifest_path, format_manifest(&manifest))
        .map_err(|e| format!("could not write {}: {e}", manifest_path.display()))?;

    if let Dependency::Git {
        url,
        branch,
        tag,
        rev,
    } = dep
    {
        if fetch_git_dep(
            manifest_dir,
            name,
            &url,
            branch.as_deref(),
            tag.as_deref(),
            rev.as_deref(),
        )
        .is_none()
        {
            return Err(format!(
                "added `{name}` to krell.toml, but fetching `{url}` failed"
            ));
        }
    }
    println!("Added dependency `{name}` to {}", manifest_path.display());
    Ok(())
}

/// Update one or all git dependencies declared in `krell.toml` and refresh `krell.lock`.
pub fn cmd_update(manifest_dir: &Path, only: Option<&str>) -> Result<(), String> {
    let manifest_path = manifest_dir.join("krell.toml");
    let src = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("could not read {}: {e}", manifest_path.display()))?;
    let manifest = parse_manifest(&src)?;

    let mut targets: Vec<(&String, &Dependency)> = manifest
        .dependencies
        .iter()
        .filter(|(k, _)| only.is_none_or(|o| o == k.as_str()))
        .collect();
    targets.sort_by_key(|(k, _)| *k);

    if let Some(o) = only {
        if targets.is_empty() {
            return Err(format!("dependency `{o}` not found in krell.toml"));
        }
    }

    let mut updated = 0usize;
    for (name, dep) in targets {
        let Dependency::Git {
            url,
            branch,
            tag,
            rev,
        } = dep
        else {
            continue;
        };
        let dest = manifest_dir.join(".krell").join("deps").join(name);
        if dest.is_dir() {
            let _ = fs::remove_dir_all(&dest);
        }
        // Temporarily clear old lock entry so update resolves the latest commit for branch/tag.
        let lock_path = manifest_dir.join("krell.lock");
        if lock_path.is_file() {
            if let Ok(lsrc) = fs::read_to_string(&lock_path) {
                let mut entries = parse_lockfile(&lsrc);
                entries.remove(name);
                let _ = fs::write(&lock_path, format_lockfile(&entries));
            }
        }
        if fetch_git_dep(
            manifest_dir,
            name,
            url,
            branch.as_deref(),
            tag.as_deref(),
            rev.as_deref(),
        )
        .is_none()
        {
            return Err(format!("failed to update git dependency `{name}` ({url})"));
        }
        updated += 1;
        println!("Updated `{name}` ({url})");
    }
    if updated == 0 {
        println!("No git dependencies to update.");
    }
    Ok(())
}

/// Format a `krell.lock` file deterministically (sorted by dependency name).
pub fn format_lockfile(deps: &HashMap<String, LockedDep>) -> String {
    let mut keys: Vec<&String> = deps.keys().collect();
    keys.sort();
    let mut out =
        String::from("# Generated by Krell — pinned git dependency commits\n[dependencies]\n");
    for k in keys {
        let d = &deps[k];
        out.push_str(&format!(
            "{k} = {{ url = \"{}\", rev = \"{}\" }}\n",
            d.url, d.rev
        ));
    }
    out
}

fn read_git_head(repo_dir: &Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .current_dir(repo_dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let rev = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if is_valid_git_ref(&rev) {
        Some(rev)
    } else {
        None
    }
}

fn write_lock_entry(manifest_dir: &Path, dep_name: &str, url: &str, rev: &str) {
    let lock_path = manifest_dir.join("krell.lock");
    let mut entries = fs::read_to_string(&lock_path)
        .map(|s| parse_lockfile(&s))
        .unwrap_or_default();
    entries.insert(
        dep_name.to_string(),
        LockedDep {
            url: url.to_string(),
            rev: rev.to_string(),
        },
    );
    let _ = fs::write(&lock_path, format_lockfile(&entries));
}

fn fetch_git_dep(
    manifest_dir: &Path,
    dep_name: &str,
    url: &str,
    branch: Option<&str>,
    tag: Option<&str>,
    rev: Option<&str>,
) -> Option<PathBuf> {
    if !is_valid_dep_name(dep_name) || !is_valid_git_url(url) {
        return None;
    }
    let lock_path = manifest_dir.join("krell.lock");
    let locked_rev = fs::read_to_string(&lock_path)
        .ok()
        .and_then(|s| parse_lockfile(&s).remove(dep_name))
        .filter(|e| e.url == url)
        .map(|e| e.rev);
    let effective_rev = rev.map(|s| s.to_string()).or(locked_rev);

    let cache_root = manifest_dir.join(".krell").join("deps");
    let dest = cache_root.join(dep_name);
    if dest.is_dir() {
        if !lock_path.exists() {
            if let Some(head) = read_git_head(&dest) {
                write_lock_entry(manifest_dir, dep_name, url, &head);
            }
        }
        return find_dep_entry_in_dir(&dest);
    }
    fs::create_dir_all(&cache_root).ok()?;
    let mut cmd = std::process::Command::new("git");
    cmd.arg("clone");
    if effective_rev.is_none() {
        cmd.args(["--depth", "1"]);
        if let Some(b) = branch.or(tag) {
            if !is_valid_git_ref(b) {
                return None;
            }
            cmd.args(["--branch", b]);
        }
    }
    cmd.arg("--").arg(url).arg(&dest);
    let status = cmd.status().ok()?;
    if !status.success() {
        return None;
    }
    if let Some(r) = effective_rev.as_deref() {
        if !is_valid_git_ref(r) {
            return None;
        }
        let co = std::process::Command::new("git")
            .current_dir(&dest)
            .args(["checkout", r])
            .status()
            .ok()?;
        if !co.success() {
            return None;
        }
    }
    if let Some(head) = read_git_head(&dest) {
        write_lock_entry(manifest_dir, dep_name, url, &head);
    }
    find_dep_entry_in_dir(&dest)
}

/// Search upward from `start_dir` for the nearest `krell.toml` and resolve a local or git dependency.
pub fn resolve_dependency_entry(dep_name: &str, start_dir: &Path) -> Option<PathBuf> {
    let mut cur = fs::canonicalize(start_dir).unwrap_or_else(|_| start_dir.to_path_buf());
    loop {
        let manifest_path = cur.join("krell.toml");
        if manifest_path.is_file() {
            let src = fs::read_to_string(&manifest_path).ok()?;
            let manifest = parse_manifest(&src).ok()?;
            return match manifest.dependencies.get(dep_name)? {
                Dependency::Path(rel) => find_dep_entry_in_dir(&cur.join(rel)),
                Dependency::Git {
                    url,
                    branch,
                    tag,
                    rev,
                } => fetch_git_dep(
                    &cur,
                    dep_name,
                    url,
                    branch.as_deref(),
                    tag.as_deref(),
                    rev.as_deref(),
                ),
            };
        }
        if !cur.pop() {
            return None;
        }
    }
}

/// Resolve an explicit file argument or fall back to `krell.toml` `package.entry`.
pub fn resolve_entry(file: Option<&str>) -> Result<String, String> {
    if let Some(f) = file {
        return Ok(f.to_string());
    }
    let manifest_path = Path::new("krell.toml");
    if !manifest_path.exists() {
        return Err(
            "no source file specified and no krell.toml found in the current directory. Pass a .krl file or create a krell.toml with `krell new <name>`."
                .to_string(),
        );
    }
    let src =
        fs::read_to_string(manifest_path).map_err(|e| format!("could not read krell.toml: {e}"))?;
    let manifest = parse_manifest(&src)?;
    let entry_path = PathBuf::from(&manifest.entry);
    if !entry_path.exists() {
        return Err(format!(
            "krell.toml entry `{}` does not exist",
            manifest.entry
        ));
    }
    Ok(manifest.entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_package_manifest() {
        let src = r#"
# Project config
[package]
name = "demo"
version = "0.2.0"
entry = "src/main.krl"

[dependencies]
math_lib = { path = "../math_lib" }
util = "../util.krl"
"#;
        let m = parse_manifest(src).expect("valid manifest");
        assert_eq!(m.name, "demo");
        assert_eq!(m.version, "0.2.0");
        assert_eq!(m.entry, "src/main.krl");
        assert_eq!(
            m.dependencies.get("math_lib"),
            Some(&Dependency::Path(PathBuf::from("../math_lib")))
        );
        assert_eq!(
            m.dependencies.get("util"),
            Some(&Dependency::Path(PathBuf::from("../util.krl")))
        );
    }

    #[test]
    fn parses_git_dependencies_and_rejects_bad_urls() {
        let src = r#"
[package]
name = "demo"

[dependencies]
remote = { git = "https://github.com/jojin1709/example.git", tag = "v1.0.0" }
"#;
        let m = parse_manifest(src).expect("valid git manifest");
        assert_eq!(
            m.dependencies.get("remote"),
            Some(&Dependency::Git {
                url: "https://github.com/jojin1709/example.git".to_string(),
                branch: None,
                tag: Some("v1.0.0".to_string()),
                rev: None,
            })
        );
        let bad = "[dependencies]\nevil = { git = \"--upload-pack=sh\" }\n";
        assert!(parse_manifest(bad).is_err());
        let bad_name = "[dependencies]\n../bad = \"../x\"\n";
        assert!(parse_manifest(bad_name).is_err());
    }

    #[test]
    fn rejects_unquoted_value() {
        let err = parse_manifest("[package]\nname = demo\n").unwrap_err();
        assert!(err.contains("double-quoted"));
    }

    #[test]
    fn lockfile_round_trips_deterministically() {
        let mut map = HashMap::new();
        map.insert(
            "zeta".to_string(),
            LockedDep {
                url: "https://github.com/jojin1709/zeta.git".to_string(),
                rev: "deadbeef01234567".to_string(),
            },
        );
        map.insert(
            "alpha".to_string(),
            LockedDep {
                url: "https://github.com/jojin1709/alpha.git".to_string(),
                rev: "cafebabe89abcdef".to_string(),
            },
        );
        let text = format_lockfile(&map);
        assert!(text.find("alpha").unwrap() < text.find("zeta").unwrap());
        let parsed = parse_lockfile(&text);
        assert_eq!(parsed, map);
    }

    #[test]
    fn parses_link_section_and_rejects_bad_flags() {
        let src = r#"
[package]
name = "ffi_app"

[link]
libs = ["sqlite3", "m"]
paths = ["native/lib"]
"#;
        let m = parse_manifest(src).expect("valid link manifest");
        assert_eq!(m.link_libs, vec!["sqlite3", "m"]);
        assert_eq!(m.link_paths, vec!["native/lib"]);

        let bad = "[link]\nlibs = [\"-lfoo\"]\n";
        assert!(parse_manifest(bad).is_err());
    }

    #[test]
    fn add_and_format_manifest_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "krell_add_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        cmd_add(
            &dir,
            "math_lib",
            Some("../math_lib"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let src = fs::read_to_string(dir.join("krell.toml")).unwrap();
        let parsed = parse_manifest(&src).unwrap();
        assert_eq!(
            parsed.dependencies.get("math_lib"),
            Some(&Dependency::Path(PathBuf::from("../math_lib")))
        );
        // Reject invalid name and missing source flags.
        assert!(cmd_add(&dir, "bad/name", Some("../x"), None, None, None, None).is_err());
        assert!(cmd_add(&dir, "empty", None, None, None, None, None).is_err());
        // Update with no git deps succeeds cleanly.
        cmd_update(&dir, None).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
