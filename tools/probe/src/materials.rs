//! `materials NAME`: what the game's materials choose in one second, when something is drawn into a depth map: the
//! material's name, its threshold for holes, and the first texture.
use std::{
    collections::HashMap,
    fmt::Write as _,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};

use elden_common::{hook, memory, rtti};

static ON: AtomicBool = AtomicBool::new(false);
static BEGIN_WAS: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
struct Row {
    count: u32,
    texture: usize,
    about: String,
}

/// What the states for depth and stencil hold, by their place.
static DEPTHS: LazyLock<Mutex<HashMap<usize, String>>> = LazyLock::new(Default::default);

static ROWS: LazyLock<Mutex<HashMap<(usize, usize), Row>>> = LazyLock::new(Default::default);

fn wide(at: usize) -> String {
    let long = memory::read::<usize>(at + 0x18).unwrap_or(0) >= 8;
    let text = if long { memory::read::<usize>(at).unwrap_or(0) } else { at };
    let letters: Vec<u16> = (0..200).map_while(|i| memory::read::<u16>(text + i * 2).filter(|c| *c != 0)).collect();
    String::from_utf16_lossy(&letters)
}

unsafe extern "system" fn begin(material: usize, layout: u32, context: usize, d: usize) -> usize {
    // SAFETY: the game's own function with its own arguments.
    let r = unsafe {
        let was: unsafe extern "system" fn(usize, u32, usize, usize) -> usize = std::mem::transmute(BEGIN_WAS.load(Relaxed));
        was(material, layout, context, d)
    };
    if r & 0xFF != 0 && ON.load(Relaxed) && memory::read::<u32>(context + 0x20) == Some(2) {
        let state = memory::read::<usize>(context + 8).and_then(memory::read::<usize>).unwrap_or(0);
        let word = |at: usize| memory::read::<usize>(at).unwrap_or(0);
        let pixel = word(state + 0xC38);
        let mut rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
        let row = rows.entry((material, pixel)).or_default();
        row.count += 1;
        if row.count == 1 {
            let data = word(material + 0xA8);
            let mut about = format!(
                "ref {:x} flags {:x} ctx {:x} mask {:x} kind {:x} dither {:x}/{:x}",
                memory::read::<u32>(data + 0x7C).unwrap_or(0),
                memory::read::<u32>(material + 0x28).unwrap_or(0),
                memory::read::<u32>(context + 0x2E0).unwrap_or(0),
                memory::read::<u8>(context + 0x4E).unwrap_or(0),
                memory::read::<u8>(material + 0x24).unwrap_or(0),
                memory::read::<u32>(context + 0x440).unwrap_or(0),
                memory::read::<u8>(context + 0x436).unwrap_or(0),
            );
            row.texture = word(state + 0x870);
            let _ = write!(about, " tex {:x} {}", row.texture, wide(material + 0x40));
            let class = |at: usize| rtti::class_of(at).unwrap_or_default();
            let table = (word(material + 0xC0), word(material + 0xC8));
            let _ = write!(about, " | textures {} floats", (table.1 - table.0) / 0x20);
            let (from, to) = (word(material + 0x490), word(material + 0x498));
            for at in (from..to.min(from + 64)).step_by(4) {
                let _ = write!(about, " {}", memory::read::<f32>(at).unwrap_or(-1.0));
            }
            let _ = write!(about, " at {}", memory::read::<u32>(material + 0x4AC).unwrap_or(0));
            let size = |srv: usize| memory::read::<[u16; 4]>(word(srv + 8) + 0x40).unwrap_or_default();
            let _ = write!(about, " size {:?} | {} ", size(row.texture), class(pixel));
            let name: Vec<u16> = (0..64).map_while(|i| memory::read::<u16>(word(pixel + 0x30) + i * 2).filter(|c| *c != 0)).collect();
            let _ = write!(about, "{} {}", memory::read::<u32>(pixel + 0x38).unwrap_or(0), String::from_utf16_lossy(&name));
            for i in 1..(table.1 - table.0) / 0x20 {
                let slot = memory::read::<u32>(table.0 + i * 0x20).unwrap_or(0) as usize;
                let _ = write!(about, " t{slot} {:?}", size(word(state + 0x870 + slot * 8)));
            }
            // The state for depth and stencil that the material chose, in the order of the engine.
            let depth = word(word(context + 0x108) + 0x28);
            let _ = write!(about, " | depth {depth:x} ctx188 {:x} mat81 {:x} ctx190 {:x}", memory::read::<u32>(context + 0x188).unwrap_or(0),
                memory::read::<u8>(data + 0x81).unwrap_or(0), memory::read::<u32>(context + 0x190).unwrap_or(0));
            DEPTHS.lock().unwrap_or_else(|e| e.into_inner()).entry(depth).or_insert_with(|| {
                let words: Vec<String> = (0..0x60).step_by(4).map(|i| format!("{:x}", memory::read::<u32>(depth + i).unwrap_or(0xDEAD))).collect();
                format!("{} {}", class(depth), words.join(" "))
            });
            row.about = about;
        }
    }
    r
}

pub fn command(words: &[&str]) -> Result<String, String> {
    let name = words.first().copied().unwrap_or("materials");
    if BEGIN_WAS.load(Relaxed) == 0 {
        let table = rtti::vtable("GXFLV::GXFlverMaterial").ok_or("no such class")?;
        BEGIN_WAS.store(memory::read::<usize>(table + 8).ok_or("no table")?, Relaxed);
        // SAFETY: the table holds functions; this one has the arguments as above in this version of the game.
        unsafe { hook::table_entry(table, 1, begin as *const () as usize) };
    }
    ROWS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    ON.store(true, Relaxed);
    std::thread::sleep(Duration::from_secs(1));
    ON.store(false, Relaxed);
    let rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
    let mut list: Vec<_> = rows.iter().collect();
    list.sort_by_key(|(_, r)| std::cmp::Reverse(r.count));
    let mut out = String::new();
    for ((material, pixel), row) in &list {
        let _ = writeln!(out, "{:6} {} {material:x} {}", row.count, if *pixel == 0 { "solid" } else { "holes" }, row.about);
    }
    for (at, words) in DEPTHS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        let _ = writeln!(out, "DEPTH {at:x} {words}");
    }
    let path = crate::io::folder().join(format!("materials-{name}.txt"));
    std::fs::write(&path, &out).map_err(|e| e.to_string())?;
    let holes = list.iter().filter(|((_, p), _)| *p != 0).count();
    Ok(format!("{} materials, {holes} with holes", list.len()))
}
