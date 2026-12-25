//! `watch NAME LINES RVA WHAT...`: writes down values each time the game comes past an address, with the number of the
//! frame and the thread, into `watch-NAME.txt`. WHAT is a chain: a register, offsets that are followed as pointers, and
//! at last `OFFSET:KIND` with KIND 1, 2, 4, 8 (whole), i (signed) or f. `r8.8.14:4` is the number at `[r8+8]+14`.
//! `r8:8` is the register itself. Eight addresses can be watched in one run, each keeps its hook until the game ends.
use std::{
    fmt::Write as _,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    time::Duration,
};

use elden_common::{hook, hook::Registers, memory, module};
use windows::Win32::System::Threading::GetCurrentThreadId;

pub static FRAME: AtomicU32 = AtomicU32::new(0);

#[derive(Clone)]
struct Value {
    register: usize,
    offsets: Vec<usize>,
    kind: char,
}

struct Slot {
    at: usize,
    values: Vec<Value>,
    lines: usize,
    out: String,
}

static ON: [AtomicBool; 8] = [const { AtomicBool::new(false) }; 8];
static SLOTS: [Mutex<Option<Slot>>; 8] = [const { Mutex::new(None) }; 8];

const NAMES: [&str; 16] =
    ["r15", "r14", "r13", "r12", "r11", "r10", "r9", "r8", "rdi", "rsi", "rbp", "rbx", "rdx", "rcx", "rax", "flags"];

fn parse(text: &str) -> Option<Value> {
    let (chain, kind) = text.split_once(':')?;
    let mut parts = chain.split('.');
    let register = parts.next().and_then(|r| NAMES.iter().position(|n| *n == r))?;
    let offsets = parts.map(|p| usize::from_str_radix(p, 16)).collect::<Result<_, _>>().ok()?;
    Some(Value { register, offsets, kind: kind.chars().next()? })
}

fn show(v: &Value, r: &Registers, out: &mut String) {
    let all = [r.r15, r.r14, r.r13, r.r12, r.r11, r.r10, r.r9, r.r8, r.rdi, r.rsi, r.rbp, r.rbx, r.rdx, r.rcx, r.rax, r.flags];
    let mut at = all[v.register] as usize;
    let Some((last, before)) = v.offsets.split_last() else {
        let _ = write!(out, " {at:x}");
        return;
    };
    for o in before {
        match memory::read::<usize>(at + o) {
            Some(p) => at = p,
            None => return out.push_str(" -"),
        }
    }
    let at = at + last;
    let _ = match v.kind {
        '1' => memory::read::<u8>(at).map(|n| write!(out, " {n}")),
        '2' => memory::read::<u16>(at).map(|n| write!(out, " {n}")),
        '4' => memory::read::<u32>(at).map(|n| write!(out, " {n:x}")),
        'i' => memory::read::<i32>(at).map(|n| write!(out, " {n}")),
        'f' => memory::read::<f32>(at).map(|n| write!(out, " {n:.4}")),
        _ => memory::read::<u64>(at).map(|n| write!(out, " {n:x}")),
    }
    .unwrap_or_else(|| write!(out, " -"));
}

unsafe extern "system" fn seen<const N: usize>(registers: &mut Registers) {
    if !ON[N].load(Relaxed) {
        return;
    }
    let mut slot = SLOTS[N].lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = slot.as_mut() else { return };
    // SAFETY: a plain call.
    let _ = write!(s.out, "{} {}", FRAME.load(Relaxed), unsafe { GetCurrentThreadId() });
    for v in &s.values {
        show(v, registers, &mut s.out);
    }
    s.out.push('\n');
    s.lines -= 1;
    if s.lines == 0 {
        ON[N].store(false, Relaxed);
    }
}

const SEEN: [unsafe extern "system" fn(&mut Registers); 8] =
    [seen::<0>, seen::<1>, seen::<2>, seen::<3>, seen::<4>, seen::<5>, seen::<6>, seen::<7>];

pub fn command(words: &[&str]) -> Result<String, String> {
    let [name, lines, rva, what @ ..] = words else { return Err("watch NAME LINES RVA WHAT...".into()) };
    let lines: usize = lines.parse().map_err(|_| "how many lines?")?;
    let at = module::game().base + usize::from_str_radix(rva, 16).map_err(|_| "RVA?")?;
    let values: Vec<Value> = what.iter().map(|w| parse(w).ok_or(format!("{w}?"))).collect::<Result<_, _>>()?;
    let mut mine = None;
    for (i, slot) in SLOTS.iter().enumerate() {
        let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = slot.is_none();
        if fresh || slot.as_ref().is_some_and(|s| s.at == at) {
            *slot = Some(Slot { at, values, lines, out: String::new() });
            mine = Some((i, fresh));
            break;
        }
    }
    let (i, fresh) = mine.ok_or("all eight are in use")?;
    if fresh {
        // SAFETY: only used on places that were looked at before.
        unsafe { hook::place(at, SEEN[i]) }?;
    }
    ON[i].store(true, Relaxed);
    for _ in 0..80 {
        std::thread::sleep(Duration::from_millis(50));
        if !ON[i].load(Relaxed) {
            break;
        }
    }
    ON[i].store(false, Relaxed);
    let slot = SLOTS[i].lock().unwrap_or_else(|e| e.into_inner());
    let out = &slot.as_ref().ok_or("gone")?.out;
    std::fs::write(crate::io::folder().join(format!("watch-{name}.txt")), out).map_err(|e| e.to_string())?;
    Ok(format!("{} lines", out.lines().count()))
}
