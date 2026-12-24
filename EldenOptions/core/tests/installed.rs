//! Runs over copies of real configs: every option is changed once, and only its value may differ in the file.
//! ELDEN_MODS names a folder of installed mods; without one these tests do nothing.
use std::{fs, path::PathBuf};

use eldenoptions_core::{Control, Doc, Format, Page, Row, Schema, hint, page};

fn files() -> Vec<PathBuf> {
    let Some(root) = std::env::var_os("ELDEN_MODS").map(PathBuf::from) else { return Vec::new() };
    let mut found = Vec::new();
    let mut folders = vec![root];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "ini" || e == "toml") && !path.to_string_lossy().contains("locales") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

fn options(page: &Page, depth: usize, seen: &mut Vec<(usize, Control)>, print: bool) {
    for row in &page.rows {
        match row {
            Row::Page(p) => {
                if print {
                    println!("{:depth$}> {} | {}", "", p.title, p.help);
                }
                options(p, depth + 2, seen, print);
            }
            Row::Option { entry, label, help, control } => {
                if print {
                    let kind = match control {
                        Control::Choice(c) => format!("choice {:?}", c.iter().map(|c| &c.0).collect::<Vec<_>>()),
                        Control::Slider(c) => format!("slider {} .. {} ({})", c[0].0, c[c.len() - 1].0, c.len()),
                        other => format!("{other:?}"),
                    };
                    println!("{:depth$}{label}: {kind} | {help}", "");
                }
                seen.push((*entry, control.clone()));
            }
        }
    }
}

#[test]
fn changes_touch_only_their_value() {
    let print = std::env::var_os("ELDEN_SHOW").is_some();
    for path in files() {
        let text = fs::read_to_string(&path).unwrap();
        let format = Format::from_extension(&path.extension().unwrap().to_string_lossy()).unwrap();
        let doc = Doc::parse(&text, format).unwrap();
        assert_eq!(doc.to_text(), text, "{} changes without a change", path.display());
        let page = page::build("Mod", &doc.header, &doc, &Schema::default());
        if print {
            println!("== {} ({} options)", path.display(), doc.entries.len());
        }
        let mut seen = Vec::new();
        options(&page, 2, &mut seen, print);
        for (entry, control) in seen {
            let before = doc.entries[entry].value.clone();
            let other = match &control {
                Control::Switch(a, b) => Some(if *a == before { b.clone() } else { a.clone() }),
                Control::Choice(items) | Control::Slider(items) => {
                    let now = hint::position(items, &before).unwrap();
                    assert_eq!(items[now].1.to_text(), before.to_text(), "{} {}", path.display(), doc.entries[entry].key);
                    items.iter().map(|i| i.1.clone()).find(|v| *v != before)
                }
                Control::Text => Some(eldenoptions_core::Value::Str("other".into())),
                _ => None,
            };
            let Some(other) = other else { continue };
            let mut doc = Doc::parse(&text, format).unwrap();
            assert!(doc.set(entry, &other), "{} {}", path.display(), doc.entries[entry].key);
            let changed = doc.to_text();
            let differing: Vec<_> = text.lines().zip(changed.lines()).filter(|(a, b)| a != b).collect();
            assert_eq!(differing.len(), 1, "{} {}: {differing:?}", path.display(), doc.entries[entry].key);
            assert_eq!(text.lines().count(), changed.lines().count());
            let again = Doc::parse(&changed, format).unwrap();
            assert_eq!(again.entries[entry].value.to_text(), other.to_text(), "{}", doc.entries[entry].key);
        }
    }
}
