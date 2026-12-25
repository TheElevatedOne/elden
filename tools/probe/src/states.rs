//! Checks the use of Direct3D 12 against its rules about states: what a list says a texture was before has to be what it is.
//! Some cards and drivers forgive mistakes there, others draw rubbish or stop. Only looks, changes nothing.
use std::collections::{BTreeMap, HashMap};

use elden_common::log;
use windows::Win32::Graphics::Direct3D12::*;

const ALL: u32 = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;

/// The states of the parts of a texture: of all of them, and of those that differ.
#[derive(Clone, Default)]
struct Parts {
    all: Option<i32>,
    each: HashMap<u32, i32>,
}

impl Parts {
    fn of(&self, part: u32) -> Option<i32> {
        if part == ALL {
            // With different ones nobody can say a single thing about all of them.
            return self.all.filter(|all| self.each.values().all(|s| s == all));
        }
        self.each.get(&part).copied().or(self.all)
    }

    fn set(&mut self, part: u32, state: i32) {
        if part == ALL {
            self.each.clear();
            self.all = Some(state);
        } else {
            self.each.insert(part, state);
        }
    }
}

/// What one list does with one thing.
#[derive(Default)]
struct Used {
    /// What it expects at its start, by part, and who says so.
    first: Vec<(u32, i32, String)>,
    /// What it reads or writes before it has said anything about the state.
    needs: Vec<(u32, i32, String)>,
    now: Parts,
}

#[derive(Default)]
pub struct States {
    things: HashMap<usize, (Parts, bool, String)>,
    lists: HashMap<usize, HashMap<usize, Used>>,
    /// Broken rules: which and by whom, how often.
    broken: BTreeMap<String, u32>,
    pub checked: u64,
}

fn name(state: i32) -> String {
    const NAMES: [(i32, &str); 18] = [
        (0x1, "constants"), (0x2, "indices"), (0x4, "target"), (0x8, "writing"), (0x10, "depth"), (0x20, "depth-read"), (0x40, "other-shaders"),
        (0x80, "pixel-shader"), (0x200, "indirect"), (0x400, "copy-to"), (0x800, "copy-from"), (0x1000, "resolve-to"), (0x2000, "resolve-from"),
        (0x400000, "rays"), (0x1000000, "shading-rate"), (0x100, "stream"), (0x10000, "video"), (0x20000, "video"),
    ];
    if state == 0 {
        return "common".into();
    }
    NAMES.iter().filter(|(bit, _)| state & bit != 0).map(|(_, name)| *name).collect::<Vec<_>>().join("+")
}

impl States {
    pub fn made(&mut self, thing: usize, state: i32, buffer: bool, text: &str) {
        self.things.insert(thing, (Parts { all: Some(state), each: HashMap::new() }, buffer, text.to_owned()));
    }

    pub fn gone(&mut self, thing: usize) {
        self.things.remove(&thing);
    }

    pub fn begin(&mut self, list: usize) {
        self.lists.insert(list, HashMap::new());
    }

    fn tell(&mut self, thing: usize, what: String, who: &str) {
        let text = self.things.get(&thing).map_or("unknown", |t| t.2.as_str());
        // Not the address, so that the same mistake counts as one.
        let text = text.split(" at ").next().unwrap_or(text);
        *self.broken.entry(format!("{what}: {text}, by {who}")).or_default() += 1;
    }

    pub fn transition(&mut self, list: usize, thing: usize, part: u32, before: i32, after: i32, who: impl FnOnce() -> String) {
        self.checked += 1;
        if before == after {
            let who = who();
            return self.tell(thing, format!("from {} to the same", name(before)), &who);
        }
        let used = self.lists.entry(list).or_default().entry(thing).or_insert_with(|| Used::default());
        match used.now.of(part) {
            Some(now) if now != before => {
                used.now.set(part, after);
                let who = who();
                self.tell(thing, format!("says {} but the same list made it {}", name(before), name(now)), &who);
            }
            Some(_) => used.now.set(part, after),
            None => {
                let mixed = part == ALL && used.now.each.values().any(|s| *s != before);
                used.first.push((part, before, String::new()));
                used.now.set(part, after);
                if mixed {
                    let who = who();
                    self.tell(thing, format!("says {} for all parts, but they differ", name(before)), &who);
                } else if let Some(first) = self.lists.get_mut(&list).and_then(|l| l.get_mut(&thing)).and_then(|u| u.first.last_mut()) {
                    first.2 = who();
                }
            }
        }
    }

    /// Something that needs a certain state: a copy.
    pub fn needs(&mut self, list: usize, thing: usize, part: u32, state: i32, who: impl FnOnce() -> String) {
        self.checked += 1;
        let used = self.lists.entry(list).or_default().entry(thing).or_default();
        let Some(now) = used.now.of(part) else {
            if used.needs.len() < 4 {
                used.needs.push((part, state, who()));
            }
            return;
        };
        // From the common state things go into the needed one by themselves.
        if now != 0 && now & state == 0 {
            let who = who();
            self.tell(thing, format!("used for {} while it is {}", name(state), name(now)), &who);
        }
    }

    pub fn execute(&mut self, list: usize) {
        let Some(used) = self.lists.remove(&list) else { return };
        for (thing, u) in used {
            let Some((parts, buffer, _)) = self.things.get_mut(&thing) else { continue };
            // Buffers are back in the common state after every submission.
            let (mut wrong, mut unfit) = (Vec::new(), Vec::new());
            if !*buffer {
                for (part, expects, who) in &u.first {
                    let is = parts.of(*part);
                    if is.is_some_and(|is| is != *expects && is != 0) {
                        wrong.push((is.unwrap_or(0), *expects, who.clone()));
                    }
                }
                for (part, needed, who) in &u.needs {
                    let is = parts.of(*part);
                    if is.is_some_and(|is| is != 0 && is & needed == 0) {
                        unfit.push((is.unwrap_or(0), *needed, who.clone()));
                    }
                }
                if let Some(all) = u.now.all {
                    parts.set(ALL, all);
                }
                for (part, state) in &u.now.each {
                    parts.set(*part, *state);
                }
            }
            for (is, needed, who) in unfit {
                self.tell(thing, format!("used for {} while the card has it as {}", name(needed), name(is)), &who);
            }
            for (is, expects, who) in wrong {
                self.tell(thing, format!("says {} but the card has it as {}", name(expects), name(is)), &who);
            }
        }
    }

    pub fn report(&mut self) {
        let mut all: Vec<_> = std::mem::take(&mut self.broken).into_iter().collect();
        all.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        log!("states: {} checked, {} different mistakes", std::mem::take(&mut self.checked), all.len());
        for (what, times) in all.iter().take(60) {
            log!("states: {times} times {what}");
        }
    }
}
