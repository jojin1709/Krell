//! Minimal `krell.toml` project manifest loader (zero extra dependencies).

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub entry: String,
}

/// Parse a minimal `krell.toml` containing a `[package]` section.
pub fn parse_manifest(src: &str) -> Result<Manifest, String> {
    let mut section = String::new();
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut entry: Option<String> = None;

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
        if section != "package" {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!(
                "krell.toml line {line_no}: expected `key = \"value\"`"
            ));
        };
        let key = k.trim();
        let val = v.trim();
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
    }

    Ok(Manifest {
        name: name.unwrap_or_else(|| "app".to_string()),
        version: version.unwrap_or_else(|| "0.1.0".to_string()),
        entry: entry.unwrap_or_else(|| "main.krl".to_string()),
    })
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
"#;
        let m = parse_manifest(src).expect("valid manifest");
        assert_eq!(m.name, "demo");
        assert_eq!(m.version, "0.2.0");
        assert_eq!(m.entry, "src/main.krl");
    }

    #[test]
    fn rejects_unquoted_value() {
        let err = parse_manifest("[package]\nname = demo\n").unwrap_err();
        assert!(err.contains("double-quoted"));
    }
}
