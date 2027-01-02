//! Mod Options in the game's own settings: a page for each mod, made of the game's own switches, lists, sliders and text fields.
use std::{
    borrow::Cow,
    sync::{
        Mutex, OnceLock,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant},
};

use elden_common::log;
use erpf_core::{
    Control, Page, Row, Value,
    hint::{self, MAX_TEXT},
    page,
};

use crate::{
    erui::{self, Changed, Menu},
    mods::Mod,
};

/// A change is written when nothing else has changed for this long: a slider reports every step.
const QUIET: Duration = Duration::from_millis(250);
/// How long ERPF waits for mods that are loaded after it. ERNativeUI closes its menu 5 seconds after it got ready.
const LATE_MODS: Duration = Duration::from_millis(3000);
const CONNECTED_AT_ONCE: Duration = Duration::from_millis(200);
/// How often files are checked for changes from outside.
const REFRESH: Duration = Duration::from_secs(2);

/// What the row of the presets shows while the mod's values are those of none of them.
const CUSTOM: &str = "Custom";

enum Action {
    Edit { section: String, key: String, control: Control },
    Undo,
    Defaults,
    /// The row that switches between the mod's presets. Its first position stands for values that none of them has.
    Presets,
}

/// The values of a mod's options, to put them back later.
type Values = Vec<(String, String, Value)>;

struct Line {
    owner: usize,
    action: Action,
    row: erui::Row,
}

static CHANGES: OnceLock<Mutex<Sender<(usize, Changed)>>> = OnceLock::new();

fn changed(row: usize, change: Changed) {
    if let Some(changes) = CHANGES.get() {
        let _ = changes.lock().unwrap_or_else(|e| e.into_inner()).send((row, change));
    }
}

/// Builds the pages and then stays here to take care of changes.
/// `find` gives the mods. It runs after ERNativeUI has answered, and gets the time until which it may wait for mods that
/// are loaded after ERPF.
pub fn run(module: usize, find: impl FnOnce(Instant) -> Vec<Mod>) -> Result<(), String> {
    let (send, receive) = channel();
    let _ = CHANGES.set(Mutex::new(send));
    let start = Instant::now();
    let menu = erui::connect(module, changed)?;
    // ERNativeUI takes pages for 5 seconds from the moment it is ready, and ERPF's open page keeps it from closing earlier.
    // Had ERPF to wait for it, that moment is now. Otherwise it was ready before ERPF was loaded: under Elden Mod Loader
    // about a second before.
    let ready = if start.elapsed() > CONNECTED_AT_ONCE { Instant::now() } else { start };
    log!("ERNativeUI answered after {} ms", start.elapsed().as_millis());
    let mut mods = find(ready + LATE_MODS);
    let lines = build(&menu, &mods).inspect_err(|_| menu.give_up())?;
    menu.show()?;
    log!("Mod Options is in the menu: {} mods, {} rows", mods.len(), lines.len());
    serve(&menu, &mut mods, &lines, &receive);
    Ok(())
}

fn build(menu: &Menu, mods: &[Mod]) -> Result<Vec<Line>, String> {
    let mut lines = Vec::new();
    let top = menu.page(menu.root(), "Mod Options", "Settings of the installed mods.")?;
    if mods.is_empty() {
        menu.button(top, "No settings found", "None of the loaded mods has a settings file.", None)?;
    }
    for (owner, m) in mods.iter().enumerate() {
        let layout = page::build(&m.name, &m.about, &m.doc, &m.schema);
        let help = if layout.help.is_empty() { format!("Settings of {}.", m.name) } else { page::fit(&layout.help, "") };
        let page = menu.page(top, &m.name, &help)?;
        if !m.schema.presets.is_empty() {
            // One row that is switched with left and right, like the game's own Quality Settings: no page of buttons.
            let mut options = Vec::new();
            options_of(&layout, m, &mut options);
            let names: Vec<&str> = [CUSTOM].into_iter().chain(m.schema.presets.iter().map(|p| &*p.name)).collect();
            let help = page::fit("Sets all options of this mod at once.", "Custom stands for your own values.");
            match menu.selector(page, "Preset", &help, &names, preset_now(m, options.iter().copied()), lines.len()) {
                Ok(row) => lines.push(Line { owner, action: Action::Presets, row }),
                Err(e) => log!("{} has no row for its presets: {e}", m.name),
            }
        }
        add(menu, page, &layout, owner, m, &mut lines)?;
        if m.doc.entries.iter().any(|e| m.default_value(&e.section, &e.key).is_some()) {
            let row = menu.button(page, "Restore Defaults", "Sets all options of this mod to their defaults.", Some(lines.len()))?;
            lines.push(Line { owner, action: Action::Defaults, row });
        }
        let row = menu.button(page, "Undo Changes", "Puts this mod's settings back to how they were when the game started.", Some(lines.len()))?;
        lines.push(Line { owner, action: Action::Undo, row });
    }
    Ok(lines)
}

fn add(menu: &Menu, page: erui::Page, layout: &Page, owner: usize, m: &Mod, lines: &mut Vec<Line>) -> Result<(), String> {
    for row in &layout.rows {
        let (entry, label, help, control) = match row {
            Row::Page(below) => {
                let help = if below.help.is_empty() { format!("{} settings of {}.", below.title, m.name) } else { page::fit(&below.help, "") };
                let child = menu.page(page, &below.title, &help)?;
                add(menu, child, below, owner, m, lines)?;
                continue;
            }
            Row::Option { entry, label, help, control } => (&m.doc.entries[*entry], label, help, control),
        };
        let control = in_row(control);
        let control = &*control;
        let number = lines.len();
        let note = match control {
            Control::Fixed => "Can only be changed in the file.",
            _ if m.needs_restart(&entry.section, &entry.key) => "Needs a restart.",
            _ => "",
        };
        let help = page::fit(help, note);
        let at = position_of(control, &entry.value);
        let names = |items: &'_ [(String, Value)]| items.iter().map(|i| i.0.clone()).collect::<Vec<_>>();
        let made = match control {
            Control::Switch(..) => menu.toggle(page, label, &help, at == 1, number),
            Control::Choice(items) => {
                let names = names(items);
                let names = names.iter().map(String::as_str).collect::<Vec<_>>();
                // Values that count upwards are easy to step through, so they stay in the row even if they are many.
                if items.len() <= MOST_IN_ROW && hint::counts_up(items) { menu.selector(page, label, &help, &names, at, number) } else { menu.choice(page, label, &help, &names, at, number) }
            }
            Control::Slider(items) => {
                let names = names(items);
                menu.slider(page, label, &help, &names.iter().map(String::as_str).collect::<Vec<_>>(), at, number)
            }
            Control::Text => menu.text(page, label, &help, &entry.value.to_text(), MAX_TEXT, number),
            Control::Color => menu.color(page, label, &help, color_of(&entry.value), number),
            Control::Fixed => {
                if let Err(e) = menu.button(page, label, &help, None) {
                    log!("{} {}: {e}", m.name, entry.key);
                }
                continue;
            }
        };
        // One that can't be shown must not take all the others with it.
        let row = match made {
            Ok(row) => row,
            Err(e) => {
                log!("{} {} isn't in the menu: {e}", m.name, entry.key);
                continue;
            }
        };
        let action = Action::Edit { section: entry.section.clone(), key: entry.key.clone(), control: control.clone() };
        lines.push(Line { owner, action, row });
    }
    Ok(())
}

/// What fits next to a slider: "As the display" is cut to "As the d".
const SLIDER_LABEL: usize = 6;
/// The most choices ERNativeUI takes for a row that is switched with left and right.
const MOST_IN_ROW: usize = 32;

/// A long list whose values count upwards becomes a slider if its names are short: it is moved in the row itself, where
/// a list has to be opened.
fn in_row(control: &Control) -> Cow<'_, Control> {
    match control {
        Control::Choice(items) if items.len() > erui::IN_ROW && hint::counts_up(items) && items.iter().all(|i| i.0.chars().count() <= SLIDER_LABEL) => {
            Cow::Owned(Control::Slider(items.clone()))
        }
        _ => Cow::Borrowed(control),
    }
}

/// The options of a page and of those below it that get a row to change them.
fn options_of<'a>(layout: &'a Page, m: &'a Mod, out: &mut Vec<(&'a str, &'a str)>) {
    for row in &layout.rows {
        match row {
            Row::Page(below) => options_of(below, m, out),
            Row::Option { entry, control, .. } if !matches!(control, Control::Fixed) => {
                let e = &m.doc.entries[*entry];
                out.push((&e.section, &e.key));
            }
            Row::Option { .. } => {}
        }
    }
}

fn options_in(lines: &[Line], owner: usize) -> impl Iterator<Item = (&str, &str)> + Clone {
    lines.iter().filter(move |l| l.owner == owner).filter_map(|l| match &l.action {
        Action::Edit { section, key, .. } => Some((&**section, &**key)),
        _ => None,
    })
}

/// Where the row of the presets has to stand: at the first preset that has just the values the mod has now, counted
/// from 1, or at 0 if there is none.
fn preset_now<'a>(m: &Mod, options: impl Iterator<Item = (&'a str, &'a str)> + Clone) -> usize {
    let fits = |preset: usize| {
        let mut any = false;
        let all = options.clone().all(|(section, key)| match (m.preset_value(preset, section, key), m.value(section, key)) {
            (Some(wanted), Some(now)) => {
                any = true;
                hint::same(&wanted, now)
            }
            _ => true,
        });
        all && any
    };
    (0..m.schema.presets.len()).find(|preset| fits(*preset)).map_or(0, |preset| preset + 1)
}

fn position_of(control: &Control, value: &Value) -> usize {
    match control {
        Control::Switch(_, on) => usize::from(value == on || matches!((value, on), (Value::Str(a), Value::Str(b)) if a.eq_ignore_ascii_case(b))),
        Control::Choice(items) | Control::Slider(items) => hint::position(items, value).unwrap_or(0),
        _ => 0,
    }
}

fn color_of(value: &Value) -> [u8; 3] {
    match value {
        Value::Numbers { items, .. } if items.len() == 3 => [0, 1, 2].map(|i| (items[i].clamp(0.0, 1.0) * 255.0).round() as u8),
        _ => [0; 3],
    }
}

/// The value for what the player did.
fn value_for(control: &Control, change: Changed) -> Option<Value> {
    Some(match (control, change) {
        (Control::Switch(off, on), Changed::Position(p)) => if p == 0 { off.clone() } else { on.clone() },
        (Control::Choice(items) | Control::Slider(items), Changed::Position(p)) => items.get(p)?.1.clone(),
        (Control::Text, Changed::Text(t)) => Value::Str(t),
        (Control::Color, Changed::Color(c)) => {
            Value::Numbers { items: c.iter().map(|v| (f64::from(*v) / 255.0 * 1000.0).round() / 1000.0).collect(), floats: true }
        }
        _ => return None,
    })
}

fn show(menu: &Menu, line: &Line, value: &Value) {
    let Action::Edit { control, .. } = &line.action else { return };
    match control {
        Control::Switch(..) | Control::Choice(_) => menu.set_position(line.row, false, position_of(control, value)),
        Control::Slider(_) => menu.set_position(line.row, true, position_of(control, value)),
        Control::Text => menu.set_text(line.row, &value.to_text()),
        Control::Color => menu.set_color(line.row, color_of(value)),
        Control::Fixed => {}
    }
}

fn serve(menu: &Menu, mods: &mut [Mod], lines: &[Line], changes: &Receiver<(usize, Changed)>) {
    let mut waiting = false;
    // What each mod had before the player took one of its presets, so that Custom brings it back.
    let mut own: Vec<Option<Values>> = mods.iter().map(|_| None).collect();
    loop {
        match changes.recv_timeout(if waiting { QUIET } else { REFRESH }) {
            Ok((number, change)) => {
                let Some(line) = lines.get(number) else { continue };
                let owner = line.owner;
                let m = &mut mods[owner];
                match (&line.action, change) {
                    (Action::Edit { section, key, control }, change) => {
                        if let Some(value) = value_for(control, change) {
                            m.set(section, key, &value);
                            show_preset(menu, m, owner, lines);
                        }
                    }
                    (Action::Presets, Changed::Position(0)) => {
                        // Without values of the player's own there is nothing to go back to: the row returns to its preset.
                        match own[owner].clone() {
                            Some(values) => put_back(menu, m, owner, lines, |_, s, k| values.iter().find(|v| v.0 == s && v.1 == k).map(|v| v.2.clone())),
                            None => show_preset(menu, m, owner, lines),
                        }
                    }
                    (Action::Presets, Changed::Position(position)) if position <= m.schema.presets.len() => {
                        if preset_now(m, options_in(lines, owner)) == 0 {
                            own[owner] = Some(options_in(lines, owner).filter_map(|(s, k)| Some((s.to_owned(), k.to_owned(), m.value(s, k)?.clone()))).collect());
                        }
                        put_back(menu, m, owner, lines, |m, s, k| m.preset_value(position - 1, s, k));
                    }
                    // Both change everything at once, so the player is asked first. The answer comes as a change of its own.
                    (Action::Undo | Action::Defaults, Changed::Pressed) if menu.ask(&question(&line.action, m), number) => continue,
                    (Action::Undo, Changed::Pressed | Changed::Answer(true)) => put_back(menu, m, owner, lines, |m, s, k| m.start_value(s, k).cloned()),
                    (Action::Defaults, Changed::Pressed | Changed::Answer(true)) => put_back(menu, m, owner, lines, |m, s, k| m.default_value(s, k)),
                    _ => continue,
                }
                waiting = true;
            }
            Err(RecvTimeoutError::Timeout) if waiting => {
                waiting = false;
                mods.iter_mut().for_each(Mod::save);
            }
            Err(RecvTimeoutError::Timeout) => {
                for (owner, m) in mods.iter_mut().enumerate() {
                    if m.refresh() {
                        log!("{} was changed outside the menu", m.config.display());
                        show_all(menu, m, owner, lines);
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn put_back(menu: &Menu, m: &mut Mod, owner: usize, lines: &[Line], value: impl Fn(&Mod, &str, &str) -> Option<Value>) {
    for line in lines.iter().filter(|l| l.owner == owner) {
        if let Action::Edit { section, key, .. } = &line.action && let Some(v) = value(m, section, key) {
            m.set(section, key, &v);
        }
    }
    show_all(menu, m, owner, lines);
}

fn show_all(menu: &Menu, m: &Mod, owner: usize, lines: &[Line]) {
    for line in lines.iter().filter(|l| l.owner == owner) {
        if let Action::Edit { section, key, .. } = &line.action && let Some(v) = m.value(section, key) {
            show(menu, line, v);
        }
    }
    show_preset(menu, m, owner, lines);
}

/// Puts the row of the presets where the mod's values are now.
fn show_preset(menu: &Menu, m: &Mod, owner: usize, lines: &[Line]) {
    if let Some(line) = lines.iter().find(|l| l.owner == owner && matches!(l.action, Action::Presets)) {
        menu.set_position(line.row, false, preset_now(m, options_in(lines, owner)));
    }
}

fn question(action: &Action, m: &Mod) -> String {
    match action {
        Action::Defaults => format!("Set all options of {} to their defaults?", m.name),
        _ => format!("Put the settings of {} back to how they were when the game started?", m.name),
    }
}
