//! How an option is edited: with a switch, a list, a slider, a text field. A schema says so directly; without one it is
//! read from the value and from what the comment says: "(1 = yes)", "0..1", "F1..F12", "auto, en, ru".
use crate::{Entry, OptionMeta, Value, value::float_text};

/// The most positions a slider can have, and the most entries of a list.
pub const MAX_POSITIONS: usize = 256;
pub const MAX_CHOICES: usize = 32;
/// The game's text box.
pub const MAX_TEXT: usize = 35;

#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    /// The values that stand for off and on.
    Switch(Value, Value),
    /// What is shown, and the value written for it.
    Choice(Vec<(String, Value)>),
    /// The same for the positions of a slider, in ascending order.
    Slider(Vec<(String, Value)>),
    Text,
    /// Three numbers from 0 to 1.
    Color,
    /// Can only be changed in the file.
    Fixed,
}

pub fn control(entry: &Entry, comment: &str, meta: &OptionMeta) -> Control {
    let choices = meta.choice_list();
    if !choices.is_empty() {
        return list(with_current(choices, &entry.value));
    }
    if meta.kind.as_deref() == Some("color") {
        return if matches!(&entry.value, Value::Numbers { items, .. } if items.len() == 3) { Control::Color } else { Control::Fixed };
    }
    match &entry.value {
        Value::Bool(_) => Control::Switch(Value::Bool(false), Value::Bool(true)),
        Value::Str(s) => text(s, comment),
        Value::Int(_) | Value::Float(_) => number(entry, comment, meta),
        Value::Numbers { .. } | Value::Other(_) => Control::Fixed,
    }
}

fn list(items: Vec<(String, Value)>) -> Control {
    match items.len() {
        0 | 1 => Control::Fixed,
        n if n <= MAX_CHOICES => Control::Choice(items),
        _ => Control::Slider(items.into_iter().take(MAX_POSITIONS).collect()),
    }
}

/// The value in the file must be among the choices, or opening the page would show a wrong one.
fn with_current(mut choices: Vec<(String, Value)>, current: &Value) -> Vec<(String, Value)> {
    let same = |v: &Value| match (v, current) {
        (Value::Str(a), Value::Str(b)) => a.eq_ignore_ascii_case(b),
        (a, b) => a == b || as_number(a).is_some() && as_number(a) == as_number(b),
    };
    if !choices.iter().any(|(_, v)| same(v)) {
        choices.push((current.to_text(), current.clone()));
    }
    choices
}

fn text(value: &str, comment: &str) -> Control {
    let named = named_choices(value, comment);
    if named.len() > 2 {
        return list(named.into_iter().map(|n| (crate::label(&n), Value::Str(n))).collect());
    }
    for (off, on) in [("no", "yes"), ("off", "on")] {
        if value.eq_ignore_ascii_case(off) || value.eq_ignore_ascii_case(on) {
            let styled = |word: &str| {
                let first = value.chars().next().is_some_and(char::is_uppercase);
                let all = value.chars().all(char::is_uppercase);
                Value::Str(match (first, all) {
                    (true, true) => word.to_uppercase(),
                    (true, false) => word[..1].to_uppercase() + &word[1..],
                    _ => word.to_owned(),
                })
            };
            return Control::Switch(styled(off), styled(on));
        }
    }
    let is_key = |s: &str| s.len() <= 3 && s.starts_with(['F', 'f']) && s[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n));
    let lower = comment.to_lowercase();
    if is_key(value) || lower.contains("f1..f12") || lower.contains("f1-f12") || lower.contains("f1 to f12") {
        let mut keys: Vec<(String, Value)> = (1..=12).map(|n| (format!("F{n}"), Value::Str(format!("F{n}")))).collect();
        if let Some(none) = ["none", "off", "disabled"].into_iter().find(|w| words(&lower).any(|x| x == *w)) {
            keys.push(("None".into(), Value::Str(none.into())));
        }
        if !value.is_empty() {
            keys = with_current(keys, &Value::Str(value.to_owned()));
        }
        return Control::Choice(keys);
    }
    if named.len() == 2 {
        return list(named.into_iter().map(|n| (crate::label(&n), Value::Str(n))).collect());
    }
    if value.chars().count() > MAX_TEXT || value.chars().any(char::is_control) { Control::Fixed } else { Control::Text }
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty())
}

/// Lists of words in the comment that have the current value in them: "auto (Windows language), en, ru",
/// "can be either 'linear' or 'curve'".
fn named_choices(value: &str, comment: &str) -> Vec<String> {
    if value.is_empty() || value.contains(char::is_whitespace) {
        return Vec::new();
    }
    // One per line, in quotes: "ui" - before the game draws its menus.
    let quoted: Vec<String> = comment
        .lines()
        .filter_map(|l| l.trim_start_matches(|c: char| c == '-' || c == '*' || c.is_whitespace()).strip_prefix('"')?.split_once('"'))
        .map(|(name, _)| name.to_owned())
        .collect();
    if quoted.len() >= 2 && quoted.iter().any(|n| n == value) {
        return quoted;
    }
    // Without what stands in brackets, and with one kind of separator.
    let mut flat = String::new();
    let mut depth = 0;
    for c in comment.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            _ if depth > 0 => {}
            '\n' => flat.push(' '),
            '|' | '/' => flat.push(','),
            _ => flat.push(c),
        }
    }
    let flat = flat.replace(" or ", ",").replace(" and ", ",");
    for part in flat.split(['.', ':', ';', '=']) {
        let items: Vec<&str> = part.split(',').map(str::trim).filter(|i| !i.is_empty()).collect();
        // The first item may end a sentence: "can be either 'linear'", so only its last word counts.
        let mut names: Vec<String> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let word = if i == 0 { item.rsplit(char::is_whitespace).next().unwrap_or(item) } else { item };
            let word = word.trim_matches(|c| "\"'`".contains(c));
            if word.is_empty() || word.contains(char::is_whitespace) || word.parse::<f64>().is_ok() {
                names.clear();
                break;
            }
            names.push(word.to_owned());
        }
        if names.len() >= 2 && names.iter().any(|n| n == value) {
            return names;
        }
    }
    Vec::new()
}

fn as_number(value: &Value) -> Option<f64> {
    match value {
        Value::Int(i) => Some(*i as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
}

fn number(entry: &Entry, comment: &str, meta: &OptionMeta) -> Control {
    let Some(now) = as_number(&entry.value) else { return Control::Fixed };
    let whole = matches!(entry.value, Value::Int(_));
    if let (Some(min), Some(max)) = (meta.min, meta.max) {
        let default = meta.default.as_ref().and_then(|d| d.as_float().or_else(|| d.as_integer().map(|i| i as f64)));
        return slider(min, max, meta.step, whole, &[Some(now), default], &[]);
    }
    let named = numbered_choices(comment);
    let is_named = |v: f64| named.iter().any(|(n, _)| *n == v);
    if whole && (now == 0.0 || now == 1.0) && is_switch(&entry.key, comment, &named) {
        return Control::Switch(Value::Int(0), Value::Int(1));
    }
    if whole && named.len() >= 2 && is_named(now) {
        return list(named.into_iter().map(|(n, label)| (label, Value::Int(n as i64))).collect());
    }
    if let Some((min, max)) = range(comment, now) {
        return slider(min, max, None, whole, &[Some(now)], &named);
    }
    let (min, max) = guess(&entry.key, now, whole);
    slider(min, max, None, whole, &[Some(now)], &named)
}

/// "1 = 4 MB   2 = 16 MB", "0 = off, 1 = on", or one per line.
fn numbered_choices(comment: &str) -> Vec<(f64, String)> {
    let mut found: Vec<(f64, String)> = Vec::new();
    for line in comment.lines() {
        let mut marks: Vec<(usize, usize, f64)> = Vec::new();
        let bytes = line.as_bytes();
        for (at, _) in line.match_indices(['=', ':']) {
            let before = line[..at].trim_end();
            let digits = before.bytes().rev().take_while(|b| b.is_ascii_digit() || *b == b'.' || *b == b'-').count();
            let start = before.len() - digits;
            let alone = start == 0 || !(bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
            // A colon is only a list item at the start of a line: "Note 2: ..." is not one.
            if digits == 0 || !alone || (bytes[at] == b':' && start != 0) {
                continue;
            }
            if let Ok(n) = before[start..].parse::<f64>() {
                marks.push((start, at + 1, n));
            }
        }
        for (i, (_, from, n)) in marks.iter().enumerate() {
            let end = marks.get(i + 1).map_or(line.len(), |m| m.0);
            let mut label = &line[*from..end];
            label = label.trim_start();
            for stop in ["  ", ")", ". ", "; "] {
                label = label.split(stop).next().unwrap_or(label);
            }
            let label = label.trim().trim_end_matches([',', ';', '.', '(']).trim();
            if !label.is_empty() && !found.iter().any(|(m, _)| m == n) {
                found.push((*n, capital(label)));
            }
        }
    }
    found
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Whether 0 and 1 mean off and on here, or are just small numbers.
fn is_switch(key: &str, comment: &str, named: &[(f64, String)]) -> bool {
    const YES_NO: [&str; 10] = ["yes", "no", "on", "off", "true", "false", "enable", "enabled", "disable", "disabled"];
    if named.iter().any(|(n, _)| *n != 0.0 && *n != 1.0) {
        return false;
    }
    let first = |label: &str| words(&label.to_lowercase()).next().map(str::to_owned).unwrap_or_default();
    if named.iter().any(|(_, l)| YES_NO.contains(&first(l).as_str())) && (named.len() == 2 || named.iter().any(|(n, _)| *n == 1.0)) {
        return true;
    }
    if named.len() == 2 {
        return false; // Two named states that aren't yes and no are a list.
    }
    let lower = comment.to_lowercase().replace('\n', " ");
    let says = |list: &[&str]| list.iter().any(|w| lower.contains(w));
    let label = crate::label(key).to_lowercase();
    let key_has = |list: &[&str]| words(&label).any(|w| list.contains(&w));
    if says(&["number of", "how many", "amount of", "in seconds", "in pixels", "in metres", "in meters"])
        || key_has(&["count", "number", "size", "seconds", "ms", "limit", "level", "margin", "percent", "multiplier", "scale",
            "speed", "distance", "index", "id", "version", "rows", "duration", "delay", "amount", "factor", "radius", "width", "height"])
    {
        return false;
    }
    says(&["set to 0", "set to 1", "set this to 0", "set this to 1", "0 to disable", "1 to enable", "by default", "enable", "disable",
        "whether", "turn on", "turn off", "turns", "switch", "off,", "on,"])
        || key_has(&["enable", "enabled", "disable", "disabled", "show", "hide", "skip", "use", "allow", "is", "has", "no", "toggle",
            "remember", "log", "debug", "auto", "fix", "remove", "lock", "unlock", "active", "on", "only", "force"])
}

/// Limits named in the comment that have the current value between them.
fn range(comment: &str, now: f64) -> Option<(f64, f64)> {
    let lower = comment.to_lowercase().replace('\n', " ");
    let mut numbers: Vec<(usize, usize, f64)> = Vec::new();
    let bytes = lower.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let starts = bytes[at].is_ascii_digit()
            || (bytes[at] == b'-' && bytes.get(at + 1).is_some_and(u8::is_ascii_digit) && (at == 0 || !bytes[at - 1].is_ascii_alphanumeric()));
        if !starts || (at > 0 && (bytes[at - 1].is_ascii_alphabetic() || bytes[at - 1] == b'_')) {
            at += 1;
            continue;
        }
        let mut end = at + 1;
        while end < bytes.len() && (bytes[end].is_ascii_digit() || (bytes[end] == b'.' && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) && !lower[at..end].contains('.'))) {
            end += 1;
        }
        if let Ok(n) = lower[at..end].parse() {
            numbers.push((at, end, n));
        }
        at = end;
    }
    let fits = |a: f64, b: f64| (a < b && a <= now && now <= b).then_some((a, b));
    for pair in numbers.windows(2) {
        let ((from, end, a), (next, _, b)) = (pair[0], pair[1]);
        let between = lower[end..next].trim();
        let before = lower[..from].trim_end();
        let linked = matches!(between, ".." | "..." | "\u{2013}" | "\u{2014}" | "-" | "to" | "through" | "until" | "up to")
            || (between == "and" && before.ends_with("between"));
        if linked && let Some(found) = fits(a, b) {
            return Some(found);
        }
    }
    let after = |names: &[&str]| {
        names.iter().find_map(|name| {
            let at = lower.find(name)? + name.len();
            let (start, _, n) = numbers.iter().find(|(s, ..)| *s >= at)?;
            (start - at <= 6).then_some(*n)
        })
    };
    fits(after(&["minimum", "min"])?, after(&["maximum", "max"])?)
}

/// Sensible limits for a number nobody described: up to four times what it is now.
fn guess(key: &str, now: f64, whole: bool) -> (f64, f64) {
    let label = crate::label(key).to_lowercase();
    let has = |list: &[&str]| words(&label).any(|w| list.contains(&w));
    if (0.0..=100.0).contains(&now) && has(&["percent", "percentage", "pct"]) {
        return (0.0, 100.0);
    }
    if now == 0.0 {
        return (0.0, if whole { 100.0 } else { 10.0 });
    }
    let top = round_up(now.abs() * 4.0);
    if now < 0.0 { (-top, top) } else { (0.0, top) }
}

/// The next number that starts with 1, 2 or 5 and otherwise has only zeros, or with 3, 4, 6 or 8.
fn round_up(n: f64) -> f64 {
    let ten = 10f64.powf(n.log10().floor());
    [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0].into_iter().map(|m| m * ten).find(|m| *m >= n * 0.999_999).unwrap_or(n)
}

/// Even steps from `min` to `max`, with the given values among them.
fn slider(min: f64, max: f64, step: Option<f64>, whole: bool, also: &[Option<f64>], named: &[(f64, String)]) -> Control {
    if !(min < max) {
        return Control::Text;
    }
    let most = (MAX_POSITIONS - 8) as f64;
    // About a hundred steps, on numbers that read well.
    let mut step = step.filter(|s| *s > 0.0).unwrap_or_else(|| {
        let rough = (max - min) / 100.0;
        let ten = 10f64.powf(rough.log10().floor());
        [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * ten).find(|m| *m >= rough * 0.999).unwrap_or(rough)
    });
    if whole {
        step = step.max(1.0).round();
    }
    while (max - min) / step > most {
        step *= 2.0;
    }
    let decimals = (0..=9).find(|d| (step * 10f64.powi(*d) - (step * 10f64.powi(*d)).round()).abs() < 1e-6).unwrap_or(9);
    let tidy = |v: f64| {
        let scale = 10f64.powi(decimals.max(0));
        (v * scale).round() / scale
    };
    let count = ((max - min) / step + 1e-6).floor() as usize;
    let mut positions: Vec<f64> = (0..=count).map(|i| tidy(min + step * i as f64)).collect();
    positions.push(max);
    positions.extend(also.iter().flatten());
    positions.sort_by(f64::total_cmp);
    positions.dedup_by(|a, b| (*a - *b).abs() < step * 1e-6);
    let items = positions
        .into_iter()
        .map(|v| {
            let value = if whole { Value::Int(v.round() as i64) } else { Value::Float(v) };
            let mut label = if whole { value.to_text() } else { shown(v, decimals as usize) };
            if let Some((_, name)) = named.iter().find(|(n, _)| *n == v) {
                label = format!("{label} ({})", name.to_lowercase());
            }
            (label.chars().take(64).collect(), value)
        })
        .collect();
    Control::Slider(items)
}

/// With as many decimals as the steps have, or more if the number needs them.
fn shown(v: f64, decimals: usize) -> String {
    let exact = float_text(v);
    let short = format!("{v:.decimals$}");
    if short.parse() == Ok(v) || exact.len() > 12 { short } else { exact }
}

/// Whether the values are numbers that rise, after at most two named ones at the start: "game", "display", 40, 50, 72.
/// Such a list can be a slider.
pub fn counts_up(items: &[(String, Value)]) -> bool {
    let number = |v: &Value| match v {
        Value::Str(s) => s.trim().parse::<f64>().ok(),
        other => as_number(other),
    };
    let numbers: Vec<Option<f64>> = items.iter().map(|i| number(&i.1)).collect();
    let named = numbers.iter().take_while(|n| n.is_none()).count();
    let rising = &numbers[named..];
    named <= 2 && rising.len() >= 2 && rising.iter().all(Option::is_some) && rising.windows(2).all(|w| w[0] < w[1])
}

/// Whether two values are the same setting: numbers may differ by what the steps of a slider add up to, and texts by
/// their case.
pub fn same(a: &Value, b: &Value) -> bool {
    match (as_number(a), as_number(b), a, b) {
        (Some(x), Some(y), ..) => (x - y).abs() <= 1e-6 * x.abs().max(y.abs()).max(1.0),
        (.., Value::Str(x), Value::Str(y)) => x.eq_ignore_ascii_case(y),
        _ => a == b,
    }
}

/// Which position of a list or slider the value has.
pub fn position(items: &[(String, Value)], value: &Value) -> Option<usize> {
    items.iter().position(|(_, v)| v == value).or_else(|| match value {
        Value::Str(s) => items.iter().position(|(_, v)| matches!(v, Value::Str(x) if x.eq_ignore_ascii_case(s))),
        _ => {
            let now = as_number(value)?;
            let distance = |v: &Value| as_number(v).map_or(f64::INFINITY, |n| (n - now).abs());
            (0..items.len()).min_by(|a, b| distance(&items[*a].1).total_cmp(&distance(&items[*b].1)))
        }
    })
}
