//! The engine tells the card that every triangle may have holes. So whenever a ray touches one, the card stops and asks the shader
//! what is there, for a wall just as for a leaf. The engine knows better: each material says whether it has holes, and only those
//! with holes get their textures for that. Here the card gets to know it too, and goes through solid things without asking.
use std::{
    mem::transmute,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

use elden_common::{hook, log, pattern};

/// Makes the parts of a model that rays can meet.
const MODEL: &str = "40 55 53 56 57 41 54 41 55 41 56 41 57 48 8D AC 24 F8 FE FF FF 48 81 EC 18 02 00 00";
/// Makes a part whose corners are worked out anew in each frame from one that stands still.
const BENDING: &str = "48 89 5C 24 08 57 48 81 EC 90 00 00 00 49 8B 01 41 B8 08 00 00 00 48 8B 09";

static MADE: AtomicUsize = AtomicUsize::new(0);
static BENT: AtomicUsize = AtomicUsize::new(0);

/// In a model: a list for each level of detail, with the parts in it, and all materials.
const LEVELS: usize = 0x28;
const MATERIALS: usize = 0x40;
/// In a part: what the card gets to know about its triangles, and the number of its material.
const TRIANGLES: usize = 0;
const MATERIAL: usize = 0x50;
/// Whether the engine leaves it out for a reason of its own.
const LEFT_OUT: usize = 0x57;
/// In its triangles: the flags for the card, and how many corners they have.
const FLAGS: usize = 0x34;
const CORNERS: usize = 0xBC;
const SOLID: u32 = 1;
/// In a material: the groups it belongs to, a bit for each.
const GROUPS: usize = 8;
/// In a description of a material: from which alpha on there is something, 0 for one without holes.
const HOLES: usize = 0x7C;

unsafe fn at<T: Copy>(address: usize) -> T {
    // SAFETY: as the caller says.
    unsafe { (address as *const T).read() }
}

/// Calls a function without further arguments of an object.
unsafe fn ask(object: usize, number: usize) -> usize {
    // SAFETY: as the caller says.
    unsafe {
        let function: unsafe extern "system" fn(usize) -> usize = transmute(at::<usize>(at::<usize>(object) + number * 8));
        function(object)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// Nothing can be seen through it.
    Solid,
    /// Rays go through it as if it weren't there: the many layers of fur, for example.
    Unseen,
    /// The shader has to look.
    Unsure,
}

/// The number of a virtual function that finds a material, that says whether rays leave it out, and that describes it.
const FIND: usize = 4;
const IS_UNSEEN: usize = 8;
const DESCRIBE: usize = 11;

unsafe fn kind(materials: usize, part: usize) -> Kind {
    // SAFETY: the calls that the engine makes to find the same out.
    unsafe {
        let find: unsafe extern "system" fn(usize, u16) -> usize = transmute(at::<usize>(at::<usize>(materials) + FIND * 8));
        let material = find(materials, at(part + MATERIAL));
        if material == 0 {
            return Kind::Unsure;
        }
        let description = ask(material, DESCRIBE);
        if description == 0 {
            return Kind::Unsure;
        }
        if ask(material, IS_UNSEEN) & 0xFF != 0 {
            return Kind::Unseen;
        }
        // Clothes, for example, belong to a group that is only shown on some of those who wear them.
        let always = at::<[u64; 2]>(material + GROUPS) == [u64::MAX; 2] && at::<u8>(part + LEFT_OUT) == 0;
        if always && at::<i32>(description + HOLES) == 0 { Kind::Solid } else { Kind::Unsure }
    }
}

/// Goes through the parts of a model that have triangles.
unsafe fn mark(model: usize) {
    // SAFETY: a model that the engine has just made; it goes through it in the same way.
    unsafe {
        let materials = at::<usize>(model + MATERIALS);
        if materials == 0 {
            return;
        }
        let test = super::test(20, 0.0) as u32;
        for level in (at::<usize>(model + LEVELS)..at::<usize>(model + LEVELS + 8)).step_by(0x20) {
            let parts = (at::<usize>(level + 8)..at::<usize>(level + 0x10)).step_by(8).map(|p| at::<usize>(p));
            let parts: Vec<_> = parts.filter(|p| *p != 0 && at::<usize>(*p) != 0).map(|p| (p, kind(materials, p))).collect();
            // The card may not like something without a single triangle.
            let any = parts.iter().any(|(_, kind)| *kind != Kind::Unseen);
            for (part, kind) in parts {
                #[cfg(feature = "rig")]
                count::see(part, kind, materials);
                let triangles = at::<usize>(part + TRIANGLES);
                match kind {
                    Kind::Solid if test & 1 == 0 => ((triangles + FLAGS) as *mut u32).write(at::<u32>(triangles + FLAGS) | SOLID),
                    Kind::Unseen if test & 2 == 0 && any => ((triangles + CORNERS) as *mut u32).write(0),
                    _ => {}
                }
            }
        }
    }
}

type Make = unsafe extern "system" fn(usize, usize, usize, usize, usize, usize, usize) -> usize;

unsafe extern "system" fn make(model: usize, a: usize, b: usize, c: usize, d: usize, e: usize, f: usize) -> usize {
    // SAFETY: the original with its own arguments, and what it has made.
    unsafe {
        let result = transmute::<usize, Make>(MADE.load(Relaxed))(model, a, b, c, d, e, f);
        mark(model);
        result
    }
}

type Bend = unsafe extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize, usize) -> usize;

unsafe extern "system" fn bend(part: usize, a: usize, b: usize, still: usize, c: usize, d: usize, e: usize, f: usize, g: usize) -> usize {
    // SAFETY: the original with its own arguments; both parts have triangles if it says so.
    unsafe {
        let result = transmute::<usize, Bend>(BENT.load(Relaxed))(part, a, b, still, c, d, e, f, g);
        if result & 0xFF != 0 {
            let (still, own) = (at::<usize>(still + TRIANGLES), at::<usize>(part + TRIANGLES));
            ((own + FLAGS) as *mut u32).write(at::<u32>(own + FLAGS) | at::<u32>(still + FLAGS) & SOLID);
            if at::<u32>(still + CORNERS) == 0 {
                ((own + CORNERS) as *mut u32).write(0);
            }
        }
        result
    }
}

pub fn follow() {
    let (Some(model), Some(bending)) = (
        pattern::find_function("the things that rays meet", MODEL),
        pattern::find_function("bending things that rays meet", BENDING),
    ) else {
        return;
    };
    // SAFETY: the two functions with as many arguments as they take.
    let hooked = unsafe {
        hook::function_into(model, make as *const () as usize, &MADE)
            .and_then(|_| hook::function_into(bending, bend as *const () as usize, &BENT))
    };
    if let Err(e) = hooked {
        log!("rays: everything may have holes: {e}");
    }
}

/// How many triangles there are of each kind.
#[cfg(feature = "rig")]
mod count {
    use super::*;
    use std::{collections::BTreeMap, sync::Mutex};

    static KINDS: Mutex<BTreeMap<(String, String), (usize, usize)>> = Mutex::new(BTreeMap::new());
    static ALL: AtomicUsize = AtomicUsize::new(0);

    pub unsafe fn see(part: usize, sort: Kind, materials: usize) {
        // SAFETY: as in `is_solid`; the name is a string of the standard library.
        unsafe {
            let find: unsafe extern "system" fn(usize, u16) -> usize = transmute(at::<usize>(at::<usize>(materials) + 4 * 8));
            let material = find(materials, at(part + MATERIAL));
            let mut name = String::from("nothing");
            let mut mode = -1;
            let mut rest = String::new();
            if material != 0 {
                let description = ask(material, 11);
                let (a, b) = (at::<u64>(material + 8), at::<u64>(material + 16));
                rest = format!("hidden {} left out {} groups {a:x} {b:x}", ask(material, 8) & 0xFF, at::<u8>(part + 0x57));
                if description != 0 {
                    mode = at::<i32>(description + HOLES);
                    let text = description + 0x50;
                    let text = if at::<usize>(text + 0x18) > 7 { at::<usize>(text) } else { text };
                    let letters = std::slice::from_raw_parts(text as *const u16, (0..200).take_while(|i| at::<u16>(text + i * 2) != 0).count());
                    name = String::from_utf16_lossy(letters);
                }
            }
            let triangles = at::<u32>(at::<usize>(part + TRIANGLES) + CORNERS) as usize / 3;
            let mut kinds = KINDS.lock().unwrap_or_else(|e| e.into_inner());
            let kind = kinds.entry((format!("{sort:?}"), format!("{mode} {rest} {name}"))).or_default();
            kind.0 += 1;
            kind.1 += triangles;
            if ALL.fetch_add(1, Relaxed) % 4000 == 3999 {
                let mut all: Vec<_> = kinds.iter().collect();
                all.sort_by_key(|(_, (_, triangles))| std::cmp::Reverse(*triangles));
                for ((sort, name), (n, triangles)) in all.into_iter().take(60) {
                    log!("rays: {sort} {triangles} triangles in {n} parts of {name}");
                }
            }
        }
    }
}
