//! Optional descriptions of a mod's options: labels, ranges, choices and which options need a
//! restart. A mod returns one from its `EldenOptions_Schema` export, and anyone can put one next to
//! a mod's DLL as `<dll name>.options.toml`. The file's keys win over the export's.
//!
//! ```toml
//! Name = "Better LOD"
//! Config = "ERBetterLod.toml"     # relative to the DLL
//! Restart = false                 # default for every option
//!
//! [Section.Lod]
//! Label = "Level of detail"
//!
//! [Option.Lod.ModelLodScale]      # Option.<section>.<key>; Option.<key> for keys outside sections
//! Label = "Model LOD"
//! Min = 0.25
//! Max = 8.0
//! Step = 0.05
//! ```

use serde::Deserialize;
use toml::{Table, Value};

#[derive(Default, Clone, Debug)]
pub struct Schema {
    pub name: Option<String>,
    pub description: Option<String>,
    /// Config file path relative to the DLL's folder.
    pub config: Option<String>,
    pub restart: Option<bool>,
    pub hidden: bool,
    pub presets: Vec<Preset>,
    table: Table,
}

/// Sets many options at once.
#[derive(Clone, Debug)]
pub struct Preset {
    pub name: String,
    pub description: String,
    values: Table,
}

impl Preset {
    /// The value for an option of the same type as `like`, if the preset has one for it.
    pub fn value(&self, section: &str, key: &str, like: &crate::Value) -> Option<crate::Value> {
        let table = split_section(section).into_iter().try_fold(&self.values, |table, name| table.get(name)?.as_table())?;
        convert(like, table.get(key)?)
    }
}

fn presets(table: &Table) -> Vec<Preset> {
    let text = |t: &Table, key: &str| t.get(key).and_then(Value::as_str).map(str::to_owned);
    let all = table.get("Preset").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_table);
    all.filter_map(|t| {
        let values = t.get("Values")?.as_table()?.clone();
        Some(Preset { name: text(t, "Name")?, description: text(t, "Description").unwrap_or_default(), values })
    })
    .collect()
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default, rename_all = "PascalCase")]
pub struct OptionMeta {
    pub label: Option<String>,
    pub description: Option<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub choices: Vec<toml::Value>,
    pub choice_labels: Vec<String>,
    pub restart: Option<bool>,
    pub hidden: bool,
    /// "color" for an array of 3 or 4 numbers from 0 to 1.
    pub kind: Option<String>,
    pub default: Option<toml::Value>,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default, rename_all = "PascalCase")]
pub struct SectionMeta {
    pub label: Option<String>,
    pub description: Option<String>,
    pub hidden: bool,
}

impl Schema {
    /// Parses the schemas in order; keys in later ones replace keys in earlier ones.
    pub fn parse(sources: &[&str]) -> Result<Self, String> {
        let mut table = Table::new();
        for source in sources {
            let parsed = source.parse::<Table>().map_err(|e| e.to_string())?;
            merge(&mut table, parsed);
        }
        let text = |key: &str| table.get(key).and_then(Value::as_str).map(str::to_owned);
        Ok(Self {
            name: text("Name"),
            description: text("Description"),
            config: text("Config"),
            restart: table.get("Restart").and_then(Value::as_bool),
            hidden: table.get("Hidden").and_then(Value::as_bool).unwrap_or(false),
            presets: presets(&table),
            table,
        })
    }

    pub fn option(&self, section: &str, key: &str) -> OptionMeta {
        let mut path = split_section(section);
        path.push(key);
        self.lookup("Option", &path)
            .and_then(|t| Value::Table(t.clone()).try_into().ok())
            .unwrap_or_default()
    }

    pub fn section(&self, section: &str) -> SectionMeta {
        self.lookup("Section", &split_section(section))
            .and_then(|t| Value::Table(t.clone()).try_into().ok())
            .unwrap_or_default()
    }

    fn lookup(&self, root: &str, path: &[&str]) -> Option<&Table> {
        let mut table = self.table.get(root)?.as_table()?;
        for name in path {
            table = table.get(*name)?.as_table()?;
        }
        Some(table)
    }
}

fn split_section(section: &str) -> Vec<&str> {
    if section.is_empty() { Vec::new() } else { section.split('.').collect() }
}

fn merge(into: &mut Table, from: Table) {
    for (key, value) in from {
        match (into.get_mut(&key), value) {
            (Some(Value::Table(a)), Value::Table(b)) => merge(a, b),
            (_, value) => {
                into.insert(key, value);
            }
        }
    }
}

impl OptionMeta {
    /// The labels to show for `Choices`, and the values written for them.
    pub fn choice_list(&self) -> Vec<(String, crate::Value)> {
        self.choices
            .iter()
            .enumerate()
            .filter_map(|(i, choice)| {
                let value = match choice {
                    Value::String(s) => crate::Value::Str(s.clone()),
                    Value::Integer(n) => crate::Value::Int(*n),
                    Value::Float(f) => crate::Value::Float(*f),
                    Value::Boolean(b) => crate::Value::Bool(*b),
                    _ => return None,
                };
                let label = self.choice_labels.get(i).cloned().unwrap_or_else(|| value.to_text());
                Some((label, value))
            })
            .collect()
    }

    /// The schema's default for an option of the same type as `like`.
    pub fn default_value(&self, like: &crate::Value) -> Option<crate::Value> {
        convert(like, self.default.as_ref()?)
    }
}

/// A value of the schema as one of the same type as `like`.
fn convert(like: &crate::Value, from: &Value) -> Option<crate::Value> {
    use crate::Value as V;
    Some(match (like, from) {
        (V::Bool(_), Value::Boolean(b)) => V::Bool(*b),
        (V::Int(_), Value::Integer(n)) => V::Int(*n),
        (V::Float(_), Value::Float(f)) => V::Float(*f),
        (V::Float(_), Value::Integer(n)) => V::Float(*n as f64),
        (V::Str(_), Value::String(s)) => V::Str(s.clone()),
        (V::Numbers { items, floats }, Value::Array(array)) => {
            let numbers: Option<Vec<f64>> =
                array.iter().map(|v| v.as_float().or_else(|| v.as_integer().map(|n| n as f64))).collect();
            let numbers = numbers?;
            if numbers.len() != items.len() {
                return None;
            }
            V::Numbers { items: numbers, floats: *floats }
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value as V;

    #[test]
    fn presets_set_options_of_their_type() {
        let text = r#"
            [[Preset]]
            Name = "Original"
            Description = "As the game is."
            [Preset.Values.Distance]
            Objects = 1
            [Preset.Values.Lens]
            Vignette = true
            [[Preset]]
            Name = "Nothing"
            [Preset.Values]
        "#;
        let schema = Schema::parse(&[text]).unwrap();
        let [original, nothing] = &schema.presets[..] else { panic!("{:?}", schema.presets) };
        assert_eq!((original.name.as_str(), original.description.as_str()), ("Original", "As the game is."));
        assert_eq!(original.value("Distance", "Objects", &V::Float(2.0)), Some(V::Float(1.0)));
        assert_eq!(original.value("Lens", "Vignette", &V::Bool(false)), Some(V::Bool(true)));
        assert_eq!(original.value("Lens", "Vignette", &V::Str("no".into())), None);
        assert_eq!(original.value("Lens", "Other", &V::Bool(false)), None);
        assert_eq!(nothing.value("Lens", "Vignette", &V::Bool(false)), None);
    }
}
