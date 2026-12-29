//! Minimal `krell.toml` project manifest loader (zero extra dependencies).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub entry: String,
    pub dependencies: HashMap<String, PathBuf>,
}

/// Parse a minimal `krell.toml` containing `[package]` and optional `[dependencies]`.
pub fn parse_manifest(src: &str) -> Result<Manifest, String> {
    let mut section = String::new();
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut entry: Option<String> = None;
    let mut dependencies: HashMap<String, PathBuf> = HashMap::new();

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
            let Some(unquoted) = val.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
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
            let dep_path = if let Some(unquoted) =
                val.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
            {
                unquoted.to_string()
            } else if let Some(inner) = val.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                let mut found = None;
                for pair in inner.split(',') {
                    if let Some((pk, pv)) = pair.split_once('=') {
                        if pk.trim() == "path" {
                            if let Some(p) = pv
                                .trim()
                                .strip_prefix('"')
                                .and_then(|s| s.strip_suffix('"'))
                            {
                                found = Some(p.to_string());
                            }
                        }
                    }
                }
                found.ok_or_else(|| {
                    format!(
                        "krell.toml line {line_no}: dependency `{key}` must specify `path = \"...\"`"
                    )
                })?
            } else {
                return Err(format!(
                    "krell.toml line {line_no}: dependency `{key}` must be `\"path\"` or `{{ path = \"...\" }}`"
                ));
            };
            dependencies.insert(key.to_string(), PathBuf::from(dep_path));
        }
    }

    Ok(Manifest {
        name: name.unwrap_or_else(|| "app".to_string()),
        version: version.unwrap_or_else(|| "0.1.0".to_string()),
        entry: entry.unwrap_or_else(|| "main.krl".to_string()),
        dependencies,
    })
}

/// Search upward from `start_dir` for the nearest `krell.toml` and resolve a local dependency.
pub fn resolve_dependency_entry(dep_name: &str, start_dir: &Path) -> Option<PathBuf> {
    let mut cur = fs::canonicalize(start_dir).unwrap_or_else(|_| start_dir.to_path_buf());
    loop {
        let manifest_path = cur.join("krell.toml");
        if manifest_path.is_file() {
            let src = fs::read_to_string(&manifest_path).ok()?;
            let manifest = parse_manifest(&src).ok()?;
            let rel = manifest.dependencies.get(dep_name)?;
            let dep_dir = cur.join(rel);
            if dep_dir.is_file() {
                return Some(dep_dir);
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
            return None;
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
            m.dependencies.get("math_lib").map(|p| p.as_path()),
            Some(Path::new("../math_lib"))
        );
        assert_eq!(
            m.dependencies.get("util").map(|p| p.as_path()),
            Some(Path::new("../util.krl"))
        );
    }

    #[test]
    fn rejects_unquoted_value() {
        let err = parse_manifest("[package]\nname = demo\n").unwrap_err();
        assert!(err.contains("double-quoted"));
    }
}
