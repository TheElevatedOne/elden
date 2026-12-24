//! A config value as the options page edits it.

use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    /// An array of numbers, like a colour. Arrays of anything else are `Other`.
    Numbers { items: Vec<f64>, floats: bool },
    /// Shown as text and not editable: inline tables, arrays of strings, dates.
    Other(String),
}

impl Value {
    /// The value as it would appear in the config, but with strings unquoted. This is what mods get
    /// in their change callback.
    pub fn to_text(&self) -> String {
        match self {
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => float_text(*f),
            Value::Str(s) | Value::Other(s) => s.clone(),
            Value::Numbers { items, floats } => {
                let items: Vec<_> = items
                    .iter()
                    .map(|n| if *floats { float_text(*n) } else { (*n as i64).to_string() })
                    .collect();
                format!("[{}]", items.join(", "))
            }
        }
    }

    pub fn is_editable(&self) -> bool {
        !matches!(self, Value::Other(_))
    }

    /// Infers the type of an INI value, which is always text.
    pub fn from_ini(text: &str) -> Self {
        let t = text.trim();
        if t.eq_ignore_ascii_case("true") {
            return Value::Bool(true);
        }
        if t.eq_ignore_ascii_case("false") {
            return Value::Bool(false);
        }
        if let Ok(i) = t.parse::<i64>() {
            return Value::Int(i);
        }
        // "inf" and "nan" parse as floats but are words in a config.
        if t.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '+' || c == '.') {
            if let Ok(f) = t.parse::<f64>() {
                if f.is_finite() {
                    return Value::Float(f);
                }
            }
        }
        Value::Str(t.to_owned())
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.to_text())
    }
}

/// Shortest text that reads back as the same float, always with a decimal point.
pub fn float_text(f: f64) -> String {
    let s = format!("{f:?}");
    if s.contains(['.', 'e', 'E', 'n', 'i']) { s } else { format!("{s}.0") }
}
