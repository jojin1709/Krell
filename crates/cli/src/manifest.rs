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
        }
    }

    Ok(Manifest {
        name: name.unwrap_or_else(|| "app".to_string()),
        version: version.unwrap_or_else(|| "0.1.0".to_string()),
        entry: entry.unwrap_or_else(|| "main.krl".to_string()),
        dependencies,
    })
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
    let cache_root = manifest_dir.join(".krell").join("deps");
    let dest = cache_root.join(dep_name);
    if dest.is_dir() {
        return find_dep_entry_in_dir(&dest);
    }
    fs::create_dir_all(&cache_root).ok()?;
    let mut cmd = std::process::Command::new("git");
    cmd.arg("clone");
    if rev.is_none() {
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
    if let Some(r) = rev {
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
}
