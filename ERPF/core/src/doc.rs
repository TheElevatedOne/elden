//! A mod's config file, TOML or INI, as a flat list of options. Writing it back keeps everything
//! the options page didn't change: comments, order, spacing.

use toml_edit::{DocumentMut, Item, Table};

use crate::{
    ini::Ini,
    value::{Value, float_text},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Toml,
    Ini,
}

impl Format {
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "toml" => Some(Self::Toml),
            "ini" | "cfg" => Some(Self::Ini),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// Table names joined with dots for TOML, the section name for INI. Empty for keys before the
    /// first section.
    pub section: String,
    pub key: String,
    pub value: Value,
    /// The comment lines right above the key.
    pub comment: String,
    /// The banner it stands below, for INI files that use those instead of sections.
    pub group: String,
    /// Directly below the key before it, without a comment or an empty line between them.
    pub adjacent: bool,
}

#[derive(Clone, Debug)]
pub struct Section {
    pub name: String,
    pub comment: String,
}

pub struct Doc {
    pub format: Format,
    inner: Inner,
    pub entries: Vec<Entry>,
    /// In file order. Only sections that hold at least one option.
    pub sections: Vec<Section>,
    /// The comment block at the top of the file, if it isn't a key's comment.
    pub header: String,
    /// Banner titles with their text.
    pub groups: Vec<(String, String)>,
}

enum Inner {
    Toml { doc: DocumentMut, paths: Vec<Vec<String>> },
    Ini(Ini),
}

impl Doc {
    pub fn parse(text: &str, format: Format) -> Result<Self, String> {
        let header = header_comment(text);
        match format {
            Format::Toml => {
                let doc = text.parse::<DocumentMut>().map_err(|e| e.to_string())?;
                let mut walk = TomlWalk::default();
                walk.table(doc.as_table(), &mut Vec::new());
                let sections = walk.sections.into_iter().filter(|s| walk.entries.iter().any(|e| e.section == s.name)).collect();
                Ok(Self {
                    format,
                    inner: Inner::Toml { doc, paths: walk.paths },
                    entries: walk.entries,
                    sections,
                    header,
                    groups: Vec::new(),
                })
            }
            Format::Ini => {
                let ini = Ini::parse(text);
                let entries = ini
                    .entries
                    .iter()
                    .map(|e| Entry {
                        section: e.section.clone(),
                        key: e.key.clone(),
                        value: e.value.clone(),
                        comment: e.comment.clone(),
                        group: e.group.clone(),
                        adjacent: e.adjacent,
                    })
                    .collect::<Vec<_>>();
                let mut sections: Vec<Section> = Vec::new();
                for entry in &entries {
                    if !sections.iter().any(|s| s.name == entry.section) {
                        let comment = ini
                            .section_comments
                            .iter()
                            .find(|(name, _)| *name == entry.section)
                            .map(|(_, c)| c.clone())
                            .unwrap_or_default();
                        sections.push(Section { name: entry.section.clone(), comment });
                    }
                }
                let groups = ini.groups.clone();
                Ok(Self { format, inner: Inner::Ini(ini), entries, sections, header, groups })
            }
        }
    }

    /// Changes an option. The value must have the type the option already has. Returns false if
    /// the file can't hold it, and then nothing changes.
    pub fn set(&mut self, index: usize, value: &Value) -> bool {
        let Some(entry) = self.entries.get(index) else { return false };
        if std::mem::discriminant(&entry.value) != std::mem::discriminant(value) {
            return false;
        }
        let ok = match &mut self.inner {
            Inner::Ini(ini) => ini.set(index, value),
            Inner::Toml { doc, paths } => {
                set_toml(doc.as_table_mut(), &paths[index], &entry.key, value)
            }
        };
        if ok {
            self.entries[index].value = value.clone();
        }
        ok
    }

    pub fn find(&self, section: &str, key: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.section == section && e.key == key)
    }

    pub fn to_text(&self) -> String {
        match &self.inner {
            Inner::Toml { doc, .. } => doc.to_string(),
            Inner::Ini(ini) => ini.to_text(),
        }
    }
}

#[derive(Default)]
struct TomlWalk {
    entries: Vec<Entry>,
    paths: Vec<Vec<String>>,
    sections: Vec<Section>,
}

impl TomlWalk {
    fn table(&mut self, table: &Table, path: &mut Vec<String>) {
        let name = path.join(".");
        if !self.sections.iter().any(|s| s.name == name) {
            let comment = table.decor().prefix().and_then(|p| p.as_str()).map(comment_lines);
            self.sections.push(Section { name: name.clone(), comment: comment.unwrap_or_default() });
        }
        for (key, item) in table.iter() {
            let Item::Value(value) = item else { continue };
            let prefix = table.key(key).and_then(|k| k.leaf_decor().prefix()).and_then(|p| p.as_str()).unwrap_or_default();
            self.entries.push(Entry {
                section: name.clone(),
                key: key.to_owned(),
                value: from_toml(value),
                comment: comment_lines(prefix),
                group: String::new(),
                adjacent: prefix.trim().is_empty() && !prefix.contains('\n') && self.sections.last().is_some_and(|s| s.name == name)
                    && self.entries.last().is_some_and(|e| e.section == name),
            });
            self.paths.push(path.clone());
        }
        // Sub-tables after this table's own keys, as they're written after them in the file.
        for (key, item) in table.iter() {
            if let Item::Table(sub) = item {
                path.push(key.to_owned());
                self.table(sub, path);
                path.pop();
            }
        }
    }
}

fn from_toml(value: &toml_edit::Value) -> Value {
    use toml_edit::Value as V;
    match value {
        V::Boolean(b) => Value::Bool(*b.value()),
        V::Integer(i) => Value::Int(*i.value()),
        V::Float(f) => Value::Float(*f.value()),
        V::String(s) => Value::Str(s.value().clone()),
        V::Array(array) if !array.is_empty() => {
            let mut items = Vec::new();
            let mut floats = false;
            for item in array.iter() {
                match item {
                    V::Integer(i) => items.push(*i.value() as f64),
                    V::Float(f) => {
                        floats = true;
                        items.push(*f.value());
                    }
                    _ => return Value::Other(value.to_string().trim().to_owned()),
                }
            }
            Value::Numbers { items, floats }
        }
        _ => Value::Other(value.to_string().trim().to_owned()),
    }
}

fn set_toml(root: &mut Table, path: &[String], key: &str, value: &Value) -> bool {
    let mut table = root;
    for name in path {
        match table.get_mut(name).and_then(Item::as_table_mut) {
            Some(t) => table = t,
            None => return false,
        }
    }
    let Some(Item::Value(old)) = table.get_mut(key) else { return false };
    let decor = old.decor().clone();
    let new = match (value, &mut *old) {
        (Value::Numbers { items, floats }, toml_edit::Value::Array(array)) => {
            if array.len() != items.len() {
                return false;
            }
            // Element by element, so each keeps its own spacing.
            for (slot, n) in array.iter_mut().zip(items) {
                let element_decor = slot.decor().clone();
                *slot = if *floats { (*n).into() } else { (*n as i64).into() };
                *slot.decor_mut() = element_decor;
            }
            return true;
        }
        (Value::Bool(b), _) => toml_edit::Value::from(*b),
        (Value::Int(i), _) => toml_edit::Value::from(*i),
        (Value::Float(f), _) => {
            // Same as from(f), but never writes "1" for 1.0 on any toml_edit version.
            match float_text(*f).parse::<toml_edit::Value>() {
                Ok(v) => v,
                Err(_) => return false,
            }
        }
        (Value::Str(s), _) => toml_edit::Value::from(s.as_str()),
        _ => return false,
    };
    *old = new;
    *old.decor_mut() = decor;
    true
}

/// The comment lines at the end of a decor prefix: the block right above a key or table, with
/// `#` and one space removed. A blank line ends a block.
fn comment_lines(prefix: &str) -> String {
    let mut block: Vec<&str> = Vec::new();
    for line in prefix.lines() {
        let line = line.trim();
        match line.strip_prefix('#') {
            Some(text) => block.push(text.strip_prefix(' ').unwrap_or(text).trim_end()),
            None if line.is_empty() => block.clear(),
            None => {}
        }
    }
    block.join("\n")
}

/// The comment block that opens the file, when a blank line or section header follows it.
fn header_comment(text: &str) -> String {
    let text = text.trim_start_matches('\u{feff}');
    let mut block = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(c) = line.strip_prefix(['#', ';']) {
            block.push(c.strip_prefix(' ').unwrap_or(c).trim_end());
        } else if line.is_empty() || line.starts_with('[') {
            break;
        } else {
            // Directly followed by a key: it's that key's comment.
            return String::new();
        }
    }
    block.join("\n")
}
