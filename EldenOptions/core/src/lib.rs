//! The parts of EldenOptions that don't touch the game: reading and writing mod configs, schemas
//! and labels.

pub mod doc;
pub mod hint;
pub mod ini;
pub mod page;
pub mod schema;
pub mod value;

pub use doc::{Doc, Entry, Format, Section};
pub use hint::Control;
pub use page::{Page, Row};
pub use schema::{OptionMeta, Schema, SectionMeta};
pub use value::Value;

/// A readable label for a config key: "ModelLodScale" and "model_lod_scale" become
/// "Model LOD Scale", "FPSLimit" becomes "FPS Limit".
pub fn label(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' || c == '-' || c == ' ' || c == '.' {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            continue;
        }
        let prev = i.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(i + 1).copied();
        let boundary = c.is_uppercase()
            && prev.is_some_and(|p| {
                p.is_lowercase()
                    || p.is_ascii_digit()
                    || (p.is_uppercase() && next.is_some_and(|n| n.is_lowercase()))
            });
        if boundary && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        word.push(c);
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
        .into_iter()
        .map(|w| {
            const SHORT: [&str; 14] = ["FOV", "FPS", "UI", "HUD", "HP", "FP", "ID", "IDs", "LOD", "FSR", "AO", "GI", "ms", "HDR"];
            if let Some(known) = SHORT.iter().find(|s| s.eq_ignore_ascii_case(&w)) {
                return (*known).to_owned();
            }
            let mut c = w.chars();
            match c.next() {
                Some(first) => first.to_uppercase().chain(c).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOML: &str = "# Example config.\n# Second line.\n\n[General]\n# Turns it on.\nEnabled = true # trailing\nName = 'x'\n\n[Scale]\n# How far.\nDistance = 2.0\nCount = 3\nColor = [1.0, 0.5, 0.0]\nList = [\"a\", \"b\"]\n\n[Scale.Inner]\nDeep = 1\n";

    #[test]
    fn labels() {
        assert_eq!(label("ModelLodScale"), "Model LOD Scale");
        assert_eq!(label("model_lod_scale"), "Model LOD Scale");
        assert_eq!(label("FPSLimit"), "FPS Limit");
        assert_eq!(label("fov"), "FOV");
        assert_eq!(label("HalfResInput"), "Half Res Input");
        assert_eq!(label("x2Speed"), "X2 Speed");
    }

    #[test]
    fn toml_reads_options_and_comments() {
        let doc = Doc::parse(TOML, Format::Toml).unwrap();
        assert_eq!(doc.header, "Example config.\nSecond line.");
        let keys: Vec<_> = doc.entries.iter().map(|e| format!("{}/{}", e.section, e.key)).collect();
        assert_eq!(
            keys,
            ["General/Enabled", "General/Name", "Scale/Distance", "Scale/Count", "Scale/Color", "Scale/List", "Scale.Inner/Deep"]
        );
        assert_eq!(doc.entries[0].comment, "Turns it on.");
        assert_eq!(doc.entries[0].value, Value::Bool(true));
        assert_eq!(doc.entries[2].comment, "How far.");
        assert_eq!(doc.entries[4].value, Value::Numbers { items: vec![1.0, 0.5, 0.0], floats: true });
        assert!(matches!(doc.entries[5].value, Value::Other(_)));
        let sections: Vec<_> = doc.sections.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(sections, ["General", "Scale", "Scale.Inner"]);
    }

    #[test]
    fn toml_writes_only_the_changed_value() {
        let mut doc = Doc::parse(TOML, Format::Toml).unwrap();
        assert!(doc.set(0, &Value::Bool(false)));
        assert!(doc.set(2, &Value::Float(3.0)));
        assert!(doc.set(4, &Value::Numbers { items: vec![0.25, 0.5, 1.0], floats: true }));
        assert!(doc.set(6, &Value::Int(7)));
        // Type changes and uneditable values are refused.
        assert!(!doc.set(3, &Value::Float(1.5)));
        assert!(!doc.set(5, &Value::Other("[]".into())));
        let expected = TOML
            .replace("Enabled = true # trailing", "Enabled = false # trailing")
            .replace("Distance = 2.0", "Distance = 3.0")
            .replace("[1.0, 0.5, 0.0]", "[0.25, 0.5, 1.0]")
            .replace("Deep = 1", "Deep = 7");
        assert_eq!(doc.to_text(), expected);
        let again = Doc::parse(&doc.to_text(), Format::Toml).unwrap();
        assert_eq!(again.entries[2].value, Value::Float(3.0));
    }

    const INI: &str = "; Mod settings\r\n\r\n[Main]\r\n; Speed of things\r\nspeed = 1.5\r\nEnabled=True\r\nname = \"hello\" ; comment\r\nlevel = 3 ; max 10\r\npath = C:\\Games;x\r\n\r\n[Other]\r\nflag = FALSE\r\n";

    #[test]
    fn ini_reads_types_and_comments() {
        let doc = Doc::parse(INI, Format::Ini).unwrap();
        assert_eq!(doc.header, "Mod settings");
        let e = &doc.entries;
        assert_eq!(e[0].value, Value::Float(1.5));
        assert_eq!(e[0].comment, "Speed of things");
        assert_eq!(e[1].value, Value::Bool(true));
        assert_eq!(e[2].value, Value::Str("hello".into()));
        assert_eq!(e[3].value, Value::Int(3));
        // No space before the ';', so it's part of the value.
        assert_eq!(e[4].value, Value::Str("C:\\Games;x".into()));
        assert_eq!(e[5].section, "Other");
        assert_eq!(e[5].value, Value::Bool(false));
    }

    #[test]
    fn ini_writes_in_place() {
        let mut doc = Doc::parse(INI, Format::Ini).unwrap();
        assert!(doc.set(0, &Value::Float(2.0)));
        assert!(doc.set(1, &Value::Bool(false)));
        assert!(doc.set(2, &Value::Str("bye".into())));
        assert!(doc.set(3, &Value::Int(10)));
        assert!(doc.set(5, &Value::Bool(true)));
        assert!(!doc.set(2, &Value::Str("a\nb".into())));
        let expected = INI
            .replace("speed = 1.5", "speed = 2.0")
            .replace("Enabled=True", "Enabled=False")
            .replace("\"hello\"", "\"bye\"")
            .replace("level = 3 ;", "level = 10 ;")
            .replace("flag = FALSE", "flag = TRUE");
        assert_eq!(doc.to_text(), expected);
    }

    #[test]
    fn schema_merges_and_looks_up() {
        let export = "Name = \"Mod\"\nRestart = false\n[Option.Scale.Distance]\nMin = 0.5\nMax = 4.0\n[Option.Root]\nLabel = \"Root key\"\n";
        let sidecar = "[Option.Scale.Distance]\nMax = 8.0\nRestart = true\n[Section.Scale]\nLabel = \"Scaling\"\n";
        let schema = Schema::parse(&[export, sidecar]).unwrap();
        assert_eq!(schema.name.as_deref(), Some("Mod"));
        assert_eq!(schema.restart, Some(false));
        let meta = schema.option("Scale", "Distance");
        assert_eq!((meta.min, meta.max, meta.restart), (Some(0.5), Some(8.0), Some(true)));
        assert_eq!(schema.option("", "Root").label.as_deref(), Some("Root key"));
        assert_eq!(schema.section("Scale").label.as_deref(), Some("Scaling"));
        assert!(schema.option("Scale", "Missing").label.is_none());
    }

    #[test]
    fn schema_choices_and_defaults() {
        let schema = Schema::parse(&["[Option.General.Mode]\nChoices = [\"ui\", \"present\"]\nChoiceLabels = [\"Before HUD\"]\nDefault = \"ui\"\n[Option.General.Scale]\nDefault = 2\n"]).unwrap();
        let mode = schema.option("General", "Mode");
        let choices = mode.choice_list();
        assert_eq!(choices[0], ("Before HUD".into(), Value::Str("ui".into())));
        assert_eq!(choices[1], ("present".into(), Value::Str("present".into())));
        assert_eq!(mode.default_value(&Value::Str(String::new())), Some(Value::Str("ui".into())));
        let scale = schema.option("General", "Scale");
        assert_eq!(scale.default_value(&Value::Float(0.0)), Some(Value::Float(2.0)));
        assert_eq!(scale.default_value(&Value::Bool(false)), None);
    }
}
