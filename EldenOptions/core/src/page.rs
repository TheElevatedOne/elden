//! Lays a config out as pages of the options menu: a page for the mod, one below it for each larger section.
use crate::{
    Doc, Entry, Schema,
    hint::{self, Control},
    label,
};

#[derive(Debug)]
pub struct Page {
    pub title: String,
    pub help: String,
    pub rows: Vec<Row>,
}

#[derive(Debug)]
pub enum Row {
    Option { entry: usize, label: String, help: String, control: Control },
    Page(Page),
}

/// Sections with fewer options than this are put on the mod's own page.
const OWN_PAGE: usize = 3;
/// About what fits below the game's settings.
const HELP: usize = 104;

pub fn build(name: &str, about: &str, doc: &Doc, schema: &Schema) -> Page {
    let mut page = Page { title: name.to_owned(), help: flatten(about), rows: Vec::new() };
    // Entries of the same section and banner, in the order of the file.
    let mut parts: Vec<(&str, &str, Vec<usize>)> = Vec::new();
    for (i, e) in doc.entries.iter().enumerate() {
        if schema.option(&e.section, &e.key).hidden || schema.section(&e.section).hidden || is_internal(&e.key) {
            continue;
        }
        match parts.iter_mut().find(|(s, g, _)| *s == e.section && *g == e.group) {
            Some(part) => part.2.push(i),
            None => parts.push((&e.section, &e.group, vec![i])),
        }
    }
    // Keys that several sections have only make sense with the section's name in front.
    let mut keys: Vec<String> = parts.iter().filter(|p| !p.0.is_empty()).flat_map(|p| p.2.iter().map(|i| label(&doc.entries[*i].key))).collect();
    keys.sort();
    let repeated: Vec<String> = keys.windows(2).filter(|w| w[0] == w[1]).map(|w| w[0].clone()).collect();
    let total: usize = parts.iter().map(|p| p.2.len()).sum();
    let single = parts.len() == 1;
    for (section, group, entries) in parts {
        let meta = schema.section(section);
        let named = |s: &str| if s.is_empty() { "General".to_owned() } else { label(s.rsplit('.').next().unwrap_or(s)) };
        let title = if group.is_empty() { meta.label.clone().unwrap_or_else(|| named(section)) } else { group.to_owned() };
        let direct = single || section.is_empty() && group.is_empty() || entries.len() < OWN_PAGE || total <= OWN_PAGE * 2;
        let rows = entries.iter().map(|i| row(*i, doc, schema, &title, direct, &repeated)).collect::<Vec<_>>();
        if direct {
            page.rows.extend(rows);
            continue;
        }
        let text = meta.description.clone().unwrap_or_else(|| {
            let of_group = doc.groups.iter().find(|(n, _)| n == group && !n.is_empty()).map(|(_, t)| t.clone());
            of_group.unwrap_or_else(|| doc.sections.iter().find(|s| s.name == section).map(|s| s.comment.clone()).unwrap_or_default())
        });
        page.rows.push(Row::Page(Page { title, help: flatten(&text), rows }));
    }
    page
}

fn row(index: usize, doc: &Doc, schema: &Schema, section: &str, direct: bool, repeated: &[String]) -> Row {
    let e = &doc.entries[index];
    let meta = schema.option(&e.section, &e.key);
    let comment = comment_of(index, doc);
    let control = hint::control(e, &comment, &meta);
    let key = label(&e.key);
    let generic = ["Value", "Enabled", "Enable", "Active", "On", "Mode"].contains(&key.as_str());
    let name = meta.label.clone().unwrap_or_else(|| match (&*key, direct && !e.section.is_empty()) {
        ("Value", true) => section.to_owned(),
        (_, true) if (generic && doc.sections.len() > 1) || repeated.contains(&key) => format!("{section}: {key}"),
        _ => key,
    });
    let help = meta.description.clone().unwrap_or(comment);
    Row::Option { entry: index, label: name, help: flatten(&help), control }
}

/// Its own comment, or that of the keys it stands directly below, if they belong together: bulky_multiplier and
/// bulky_engage.
fn comment_of(index: usize, doc: &Doc) -> String {
    let e = &doc.entries[index];
    let mut at = index;
    while doc.entries[at].comment.is_empty() && doc.entries[at].adjacent && at > 0 && related(e, &doc.entries[at - 1]) {
        at -= 1;
    }
    doc.entries[at].comment.clone()
}

fn related(a: &Entry, b: &Entry) -> bool {
    let first = |e: &Entry| label(&e.key).split(' ').next().map(str::to_lowercase).unwrap_or_default();
    a.section == b.section && a.group == b.group && first(a) == first(b) && first(a).len() >= 3
}

/// Numbers a mod keeps for itself.
fn is_internal(key: &str) -> bool {
    matches!(label(key).to_lowercase().as_str(), "version" | "config version" | "schema version" | "file version")
}

/// One line of text without rulers and without what the row shows itself: "(1 = yes)", "1 = low  2 = high".
fn flatten(text: &str) -> String {
    let numbered = |l: &str| l.split_whitespace().collect::<Vec<_>>().windows(2).filter(|w| w[1] == "=" && w[0].parse::<i64>().is_ok()).count();
    let mut out = String::new();
    for line in text.lines().map(str::trim) {
        if line.chars().all(|c| "=-*#~_".contains(c)) || (numbered(line) > 1 && line.starts_with(|c: char| c.is_ascii_digit())) {
            continue;
        }
        out.push_str(line);
        out.push(' ');
    }
    for known in ["(1 = yes)", "(1 = on)", "(0 = off)", "(0 = no)"] {
        out = out.replace(known, "");
    }
    let flat = out.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.replace(" .", ".").replace(" ,", ",")
}

/// Help for the game's single line: as many whole sentences as fit, and the note always.
pub fn fit(text: &str, note: &str) -> String {
    let room = if note.is_empty() { HELP } else { HELP - note.chars().count() - 1 };
    let mut out = String::new();
    for sentence in text.split_inclusive(". ") {
        if out.chars().count() + sentence.trim_end().chars().count() > room {
            break;
        }
        out.push_str(sentence);
    }
    let mut out = out.trim_end().to_owned();
    if out.is_empty() && !text.is_empty() {
        let cut: String = text.chars().take(room - 1).collect();
        out = format!("{}\u{2026}", cut.rsplit_once(' ').map_or(&*cut, |c| c.0).trim_end_matches([',', ';', ':', '.']));
    }
    if !note.is_empty() {
        if !out.is_empty() {
            out.push_str(if out.ends_with(['.', '!', '?', '\u{2026}']) { " " } else { ". " });
        }
        out.push_str(note);
    }
    out
}

/// How the file's first comment writes the mod's name: "Better Camera - settings" for bettercamera.dll.
pub fn name_from(header: &str, stem: &str) -> Option<String> {
    if stem.starts_with("ER") && stem.chars().nth(2).is_some_and(char::is_uppercase) {
        return Some(stem.to_owned());
    }
    let squash = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let wanted = squash(stem);
    let line = header.lines().find(|l| !l.trim().is_empty())?;
    (1..=line.len()).filter(|i| line.is_char_boundary(*i)).map(|i| line[..i].trim()).find(|p| squash(p) == wanted).map(str::to_owned)
}

/// Whether the file says that the mod notices changes by itself.
pub fn reloads_itself(header: &str) -> bool {
    let lower = header.to_lowercase();
    lower.contains("live reload") || lower.contains("while the game is running") || lower.contains("reloaded automatically")
}
