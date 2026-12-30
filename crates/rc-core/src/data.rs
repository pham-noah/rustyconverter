//! YAML and TOML, which rustyfiles' table converter does not read: here they are read into a
//! plain value, and that value is written back out as JSON, YAML or TOML. JSON is the hub —
//! every format goes through the same value, so YAML to TOML is one parse and one write.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};

/// A data format this module reads and writes itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataFormat {
    Json,
    Yaml,
    Toml,
}

impl DataFormat {
    /// The extension a result gets, without the dot.
    pub fn ext(self) -> &'static str {
        match self {
            DataFormat::Json => "json",
            DataFormat::Yaml => "yaml",
            DataFormat::Toml => "toml",
        }
    }

    /// The name shown in the interface.
    pub fn label(self) -> &'static str {
        match self {
            DataFormat::Json => "JSON",
            DataFormat::Yaml => "YAML",
            DataFormat::Toml => "TOML",
        }
    }

    /// Whether a file with this extension is one this module takes as a source.
    pub fn reads(ext: &str) -> bool {
        matches!(ext, "yaml" | "yml" | "toml")
    }

    /// The format an extension names, for a file this module takes.
    pub fn own_of(ext: &str) -> Option<DataFormat> {
        match ext {
            "yaml" | "yml" => Some(DataFormat::Yaml),
            "toml" => Some(DataFormat::Toml),
            _ => None,
        }
    }
}

/// The targets to offer for a selection of YAML/TOML files: JSON, YAML and TOML, never a format
/// every file in the selection already is.
pub fn data_targets<'a>(exts: impl IntoIterator<Item = &'a str>) -> Vec<DataFormat> {
    let exts: Vec<&str> = exts.into_iter().collect();
    if exts.is_empty() {
        return Vec::new();
    }
    let mut own_all: Option<DataFormat> = None;
    let mut same = true;
    for ext in &exts {
        let Some(f) = DataFormat::own_of(ext) else { return Vec::new() };
        match own_all {
            None => own_all = Some(f),
            Some(prev) if prev == f => {}
            Some(_) => same = false,
        }
    }
    let own = if same { own_all } else { None };
    [DataFormat::Json, DataFormat::Yaml, DataFormat::Toml].into_iter().filter(|f| Some(*f) != own).collect()
}

/// Reads a YAML or TOML file into the hub value.
pub fn read_value(source: &Path) -> Result<serde_json::Value> {
    let text = std::fs::read_to_string(source).with_context(|| format!("{} cannot be read", source.display()))?;
    let ext = rf_convert::ext_of(source);
    match DataFormat::own_of(&ext) {
        Some(DataFormat::Yaml) => serde_yaml::from_str(&text).with_context(|| format!("{} is not valid YAML", source.display())),
        Some(DataFormat::Toml) => {
            let value: toml::Value = toml::from_str(&text).with_context(|| format!("{} is not valid TOML", source.display()))?;
            serde_json::to_value(value).with_context(|| format!("{} holds a value JSON cannot carry", source.display()))
        }
        _ => Err(anyhow!("{} is not a YAML or TOML file", source.display())),
    }
}

/// Writes the value out in `to`.
pub fn write_value(value: &serde_json::Value, to: DataFormat) -> Result<Vec<u8>> {
    let text = match to {
        DataFormat::Json => serde_json::to_string_pretty(value)?,
        DataFormat::Yaml => serde_yaml::to_string(value)?,
        DataFormat::Toml => toml::to_string(value).map_err(|e| anyhow!("the data does not fit TOML: {e}"))?,
    };
    Ok(text.into_bytes())
}

/// One YAML or TOML file into `to`, written beside the source.
pub fn convert_data(source: &Path, to: DataFormat) -> Result<Vec<PathBuf>> {
    let value = read_value(source)?;
    let bytes = write_value(&value, to)?;
    let dir = source.parent().ok_or_else(|| anyhow!("{} has no folder", source.display()))?;
    let name = rf_convert::target_name(source, to.ext());
    let path = rf_convert::write_new(dir, &name, &bytes).with_context(|| format!("{} cannot be written", dir.join(&name).display()))?;
    Ok(vec![path])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml_and_toml_offer_json_and_each_other() {
        assert_eq!(data_targets(["yaml"]), vec![DataFormat::Json, DataFormat::Toml]);
        assert_eq!(data_targets(["yml"]), vec![DataFormat::Json, DataFormat::Toml]);
        assert_eq!(data_targets(["toml"]), vec![DataFormat::Json, DataFormat::Yaml]);
        assert!(data_targets(["json"]).is_empty(), "JSON stays with the tables");
        assert_eq!(data_targets(["yaml", "toml"]), vec![DataFormat::Json, DataFormat::Yaml, DataFormat::Toml]);
    }

    #[test]
    fn yaml_to_json_and_toml_keep_their_values() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("config.yaml");
        std::fs::write(&source, "name: Rusty\nport: 8080\nflags:\n  - a\n  - b\n").unwrap();
        let value = read_value(&source).unwrap();
        assert_eq!(value["name"], "Rusty");
        assert_eq!(value["port"], 8080);

        let json = write_value(&value, DataFormat::Json).unwrap();
        let back: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(back, value);

        let toml_bytes = write_value(&value, DataFormat::Toml).unwrap();
        let toml_text = String::from_utf8(toml_bytes).unwrap();
        assert!(toml_text.contains("name = \"Rusty\""), "{toml_text}");
        assert!(toml_text.contains("port = 8080"), "{toml_text}");

        let out = convert_data(&source, DataFormat::Json).unwrap();
        assert_eq!(out, vec![dir.path().join("config.json")]);
        let written: serde_json::Value = serde_json::from_slice(&std::fs::read(&out[0]).unwrap()).unwrap();
        assert_eq!(written["flags"][1], "b");
    }

    #[test]
    fn toml_reads_into_json_and_a_bad_file_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("cargo.toml");
        std::fs::write(&source, "[package]\nname = \"x\"\nedition = \"2021\"\n").unwrap();
        let value = read_value(&source).unwrap();
        assert_eq!(value["package"]["name"], "x");
        let json = write_value(&value, DataFormat::Json).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&json).unwrap()["package"]["edition"], "2021");

        let bad = dir.path().join("bad.yaml");
        std::fs::write(&bad, "a: [unclosed\n").unwrap();
        assert!(read_value(&bad).is_err());
    }
}
