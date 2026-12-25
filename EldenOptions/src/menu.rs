//! Mod Options in the game's own settings: a page for each mod, made of the game's own switches, lists, sliders and text fields.
use std::{
    sync::{
        Mutex, OnceLock,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::Duration,
};

use elden_common::log;
use eldenoptions_core::{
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
/// How often files are checked for changes from outside.
const REFRESH: Duration = Duration::from_secs(2);

enum Action {
    Edit { section: String, key: String, control: Control },
    Undo,
    Defaults,
    Preset(usize),
}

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
pub fn run(module: usize, mut mods: Vec<Mod>) -> Result<(), String> {
    let (send, receive) = channel();
    let _ = CHANGES.set(Mutex::new(send));
    let menu = erui::connect(module, changed)?;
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
            let below = menu.page(page, "Presets", "Each sets all options of this mod at once.")?;
            for (i, preset) in m.schema.presets.iter().enumerate() {
                // What it does comes first; the hint is only there if both fit.
                let [help, hinted] = ["", "Reopen the mod's page to see the values."].map(|hint| page::fit(&preset.description, hint));
                let help = if hinted.starts_with(&help) { hinted } else { help };
                let row = menu.button(below, &preset.name, &help, Some(lines.len()))?;
                lines.push(Line { owner, action: Action::Preset(i), row });
            }
        }
        add(menu, page, &layout, owner, m, &mut lines)?;
        if m.doc.entries.iter().any(|e| m.default_value(&e.section, &e.key).is_some()) {
            let row = menu.button(page, "Restore Defaults", "Sets all options of this mod to their defaults. Reopen the page to see them.", Some(lines.len()))?;
            lines.push(Line { owner, action: Action::Defaults, row });
        }
        let row = menu.button(page, "Undo Changes", "Puts this mod's settings from the start of the game back. Reopen the page to see them.", Some(lines.len()))?;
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
                menu.choice(page, label, &help, &names.iter().map(String::as_str).collect::<Vec<_>>(), at, number)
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
    loop {
        match changes.recv_timeout(if waiting { QUIET } else { REFRESH }) {
            Ok((number, change)) => {
                let Some(line) = lines.get(number) else { continue };
                let m = &mut mods[line.owner];
                match &line.action {
                    Action::Edit { section, key, control } => {
                        if let Some(value) = value_for(control, change) {
                            m.set(section, key, &value);
                        }
                    }
                    Action::Undo => put_back(menu, m, line.owner, lines, |m, s, k| m.start_value(s, k).cloned()),
                    Action::Defaults => put_back(menu, m, line.owner, lines, |m, s, k| m.default_value(s, k)),
                    Action::Preset(i) => put_back(menu, m, line.owner, lines, |m, s, k| m.preset_value(*i, s, k)),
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
}
