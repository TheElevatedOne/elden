//! An INI file edited in place: only the value text of a changed key is rewritten, so comments,
//! spacing, key order, quotes and line endings stay as they were.

use crate::value::{Value, float_text};

pub struct Ini {
    lines: Vec<String>,
    crlf: bool,
    bom: bool,
    trailing_newline: bool,
    pub entries: Vec<IniEntry>,
    /// Comment lines above each section header, by section name.
    pub section_comments: Vec<(String, String)>,
    /// Titles between lines of `=====` or `-----`, with the text that follows the title.
    pub groups: Vec<(String, String)>,
}

pub struct IniEntry {
    pub section: String,
    /// The banner above it, empty if there is none. Files without sections often use these instead.
    pub group: String,
    /// Directly below the key before it, without an empty line between them.
    pub adjacent: bool,
    pub key: String,
    pub value: Value,
    pub comment: String,
    line: usize,
    /// Byte range of the value text in the line, without quotes.
    start: usize,
    end: usize,
    quoted: bool,
}

impl Ini {
    pub fn parse(text: &str) -> Self {
        let bom = text.starts_with('\u{feff}');
        let text = text.trim_start_matches('\u{feff}');
        let crlf = text.contains("\r\n");
        let trailing_newline = text.ends_with('\n');
        let lines: Vec<String> =
            text.lines().map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned()).collect();

        let mut entries = Vec::new();
        let mut section_comments = Vec::new();
        let mut section = String::new();
        let mut comment: Vec<&str> = Vec::new();
        let mut groups: Vec<(String, String)> = Vec::new();
        let mut group = String::new();
        let mut adjacent = false;
        for (index, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                if let Some(banner) = banner(&comment) {
                    group = banner.0.clone();
                    groups.push(banner);
                }
                comment.clear();
                adjacent = false;
            } else if let Some(c) = trimmed.strip_prefix([';', '#']) {
                comment.push(c.trim());
            } else if trimmed.starts_with('[') && trimmed.contains(']') {
                section = trimmed[1..trimmed.find(']').unwrap_or(trimmed.len())].trim().to_owned();
                section_comments.push((section.clone(), comment.join("\n")));
                group.clear();
                adjacent = false;
                comment.clear();
            } else if let Some(eq) = line.find('=') {
                let key = line[..eq].trim().to_owned();
                let (start, end, quoted) = value_range(line, eq + 1);
                let raw = &line[start..end];
                let value = if quoted { Value::Str(raw.to_owned()) } else { Value::from_ini(raw) };
                if let Some(banner) = banner(&comment) {
                    group = banner.0.clone();
                    groups.push(banner);
                    comment.clear();
                }
                entries.push(IniEntry {
                    section: section.clone(),
                    group: group.clone(),
                    adjacent: adjacent && comment.is_empty(),
                    key,
                    value,
                    comment: comment.join("\n"),
                    line: index,
                    start,
                    end,
                    quoted,
                });
                adjacent = true;
                comment.clear();
            } else {
                comment.clear();
            }
        }
        Self { lines, crlf, bom, trailing_newline, entries, section_comments, groups }
    }

    /// Changes an entry's value. Returns false for values INI can't hold.
    pub fn set(&mut self, index: usize, value: &Value) -> bool {
        let Some(entry) = self.entries.get_mut(index) else { return false };
        let text = match value {
            Value::Bool(b) => bool_text(*b, &self.lines[entry.line][entry.start..entry.end]),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => float_text(*f),
            Value::Str(s) => {
                if s.contains(['\r', '\n']) || (entry.quoted && s.contains(['"', '\''])) {
                    return false;
                }
                s.clone()
            }
            Value::Numbers { .. } | Value::Other(_) => return false,
        };
        let line = &mut self.lines[entry.line];
        line.replace_range(entry.start..entry.end, &text);
        // Each entry has a line of its own, so no other entry's range moves.
        entry.end = entry.start + text.len();
        entry.value = value.clone();
        true
    }

    pub fn to_text(&self) -> String {
        let newline = if self.crlf { "\r\n" } else { "\n" };
        let mut text = String::new();
        if self.bom {
            text.push('\u{feff}');
        }
        text.push_str(&self.lines.join(newline));
        if self.trailing_newline {
            text.push_str(newline);
        }
        text
    }
}

/// A title set off by lines of the same character, either `===== Title =====` or on a line of its own between two of
/// them, and the rest of the block as its text.
fn banner(comment: &[&str]) -> Option<(String, String)> {
    let rule = |l: &str| l.len() >= 5 && l.chars().all(|c| "=-*#~_".contains(c));
    if let [line] = comment {
        let title = line.trim_matches(|c| "=-*#~ ".contains(c));
        let framed = line.starts_with(['=', '-', '*', '#', '~']) && line.len() >= title.len() + 6;
        return (framed && !title.is_empty()).then(|| (sentence_case(title), String::new()));
    }
    let first = comment.iter().position(|l| !l.is_empty())?;
    if !rule(comment[first]) {
        return None;
    }
    let mut rest = comment[first + 1..].iter().filter(|l| !rule(l)).skip_while(|l| l.is_empty());
    let title = sentence_case(rest.next()?);
    let text: Vec<&str> = rest.copied().collect();
    Some((title, text.join("\n").trim().to_owned()))
}

/// "HOW FAR BACK" becomes "How far back"; anything with a lower case letter stays.
fn sentence_case(title: &str) -> String {
    let title = title.trim().trim_end_matches(':');
    if title.chars().any(char::is_lowercase) || title.len() <= 4 {
        return title.to_owned();
    }
    let mut chars = title.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect()).unwrap_or_default()
}

/// The value after `=`: whitespace trimmed, quotes removed, and an inline comment left out when a
/// space comes before its `;` or `#`.
fn value_range(line: &str, from: usize) -> (usize, usize, bool) {
    let rest = &line[from..];
    let lead = rest.len() - rest.trim_start().len();
    let start = from + lead;
    let body = &line[start..];
    if let Some(quote @ ('"' | '\'')) = body.chars().next() {
        if let Some(close) = body[1..].find(quote) {
            return (start + 1, start + 1 + close, true);
        }
    }
    let mut end = body.len();
    for (i, c) in body.char_indices() {
        if (c == ';' || c == '#') && i > 0 && body[..i].ends_with([' ', '\t']) {
            end = i;
            break;
        }
    }
    let end = start + body[..end].trim_end().len();
    (start, end, false)
}

/// Writes a bool in the style the file already uses: true, True or TRUE.
fn bool_text(value: bool, old: &str) -> String {
    let text = if value { "true" } else { "false" };
    if old.chars().all(|c| c.is_ascii_uppercase()) && !old.is_empty() {
        text.to_ascii_uppercase()
    } else if old.starts_with(|c: char| c.is_ascii_uppercase()) {
        let mut s = text.to_owned();
        s[..1].make_ascii_uppercase();
        s
    } else {
        text.to_owned()
    }
}
