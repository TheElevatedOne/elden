//! New video memory holds whatever was there before. For runs in which the processor draws (`run.sh --cpu`), where a buffer's
//! address on the "card" is one of the game's own: with ELDEN_GARBAGE set every new buffer is filled with nonsense, so whoever
//! reads before writing shows it (`all`: everything the driver hands out, textures too). And every indirect draw and dispatch is
//! written down with the numbers it really had; with nonsense in them a graphics card would be busy for minutes.
use std::{
    collections::HashMap,
    ffi::c_void,
    mem::transmute,
    sync::{
        LazyLock, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*},
    },
    time::Duration,
};

use elden_common::{hook, log};
use windows::{
    Win32::{
        Graphics::{Direct3D12::*, Dxgi::Common::DXGI_SAMPLE_DESC},
        System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
    },
    core::{Interface, PCSTR, s, w},
};

type P = usize;
/// The byte that everything is filled with, in hexadecimal: `ELDEN_NONSENSE=FF` gives NaN and the largest numbers instead.
static NONSENSE: LazyLock<u8> = LazyLock::new(|| std::env::var("ELDEN_NONSENSE").ok().and_then(|v| u8::from_str_radix(&v, 16).ok()).unwrap_or(0x5A));
const PLACES: usize = 1 << 16;
/// Numbers of one call: at most five for drawing with indices.
const ROOM: usize = 32;

static ORIGINALS: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
static FILL: AtomicBool = AtomicBool::new(false);
static FILLED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The buffer that the numbers are copied into, as an object and as memory.
static BUFFER: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static NEXT: AtomicU32 = AtomicU32::new(0);
/// What each signature does: kind of its last argument, its offset, and the step from one call to the next.
static KINDS: LazyLock<Mutex<HashMap<P, (i32, u32, u32)>>> = LazyLock::new(Default::default);

struct Call {
    place: u32,
    frame: u32,
    kind: i32,
    most: u32,
    counted: bool,
    arguments: u64,
}
static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());
static FRAME: AtomicU32 = AtomicU32::new(0);
static TOTAL: AtomicU64 = AtomicU64::new(0);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

macro_rules! original {
    ($slot:expr, ($($type:ty),*) -> $result:ty, ($($arg:expr),*)) => {{
        // SAFETY: filled with the function of this signature before the detour went in.
        let f: unsafe extern "system" fn($($type),*) -> $result = unsafe { transmute(ORIGINALS[$slot].load(Relaxed)) };
        unsafe { f($($arg),*) }
    }};
}

/// # Safety
/// A buffer that was just made.
unsafe fn fill(out: *mut P) {
    // SAFETY: as promised. On this driver the address is one of this process, and nobody knows the buffer yet.
    unsafe {
        let raw = *out as *mut c_void;
        let Some(thing) = ID3D12Resource::from_raw_borrowed(&raw) else { return };
        let desc = thing.GetDesc();
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER {
            return;
        }
        let (mut heap, mut flags) = (D3D12_HEAP_PROPERTIES::default(), D3D12_HEAP_FLAGS::default());
        if thing.GetHeapProperties(Some(&mut heap), Some(&mut flags)).is_err() || heap.Type != D3D12_HEAP_TYPE_DEFAULT {
            return;
        }
        let at = thing.GetGPUVirtualAddress();
        if at != 0 && FILL.load(Relaxed) {
            std::ptr::write_bytes(at as *mut u8, *NONSENSE, desc.Width as usize);
            FILLED[0].fetch_add(1, Relaxed);
            FILLED[1].fetch_add(desc.Width, Relaxed);
        }
    }
}

unsafe extern "system" fn committed(device: P, heap: P, flags: i32, desc: P, state: i32, clear: P, id: P, out: *mut P) -> i32 {
    let result = original!(0, (P, P, i32, P, i32, P, P, *mut P) -> i32, (device, heap, flags, desc, state, clear, id, out));
    if result >= 0 && !out.is_null() {
        unsafe { fill(out) };
    }
    result
}

unsafe extern "system" fn placed(device: P, heap: P, at: u64, desc: P, state: i32, clear: P, id: P, out: *mut P) -> i32 {
    let result = original!(1, (P, P, u64, P, i32, P, P, *mut P) -> i32, (device, heap, at, desc, state, clear, id, out));
    if result >= 0 && !out.is_null() {
        unsafe { fill(out) };
    }
    result
}

unsafe extern "system" fn signature(device: P, desc: *const D3D12_COMMAND_SIGNATURE_DESC, root: P, id: P, out: *mut P) -> i32 {
    let result = original!(2, (P, *const D3D12_COMMAND_SIGNATURE_DESC, P, P, *mut P) -> i32, (device, desc, root, id, out));
    if result >= 0 && !out.is_null() {
        // SAFETY: the call succeeded with this description.
        unsafe {
            let arguments = std::slice::from_raw_parts((*desc).pArgumentDescs, (*desc).NumArgumentDescs as usize);
            let mut before = 0;
            for a in &arguments[..arguments.len().saturating_sub(1)] {
                before += match a.Type {
                    D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT => a.Anonymous.Constant.Num32BitValuesToSet * 4,
                    D3D12_INDIRECT_ARGUMENT_TYPE_VERTEX_BUFFER_VIEW | D3D12_INDIRECT_ARGUMENT_TYPE_INDEX_BUFFER_VIEW => 16,
                    _ => 8,
                };
            }
            lock(&KINDS).insert(*out, (arguments.last().map_or(-1, |a| a.Type.0), before, (*desc).ByteStride));
        }
    }
    result
}

unsafe extern "system" fn indirect(list: P, how: P, most: u32, arguments: P, at: u64, count: P, count_at: u64) {
    let (kind, before, step) = lock(&KINDS).get(&how).copied().unwrap_or((-1, 0, 0));
    let buffer = BUFFER[0].load(Relaxed);
    if buffer != 0 {
        for i in 0..most.min(4) {
            let place = NEXT.fetch_add(1, Relaxed) % PLACES as u32;
            // SAFETY: both buffers are alive; this driver needs no change of state for it.
            original!(4, (P, P, u64, P, u64, u64) -> (), (list, buffer, u64::from(place) * ROOM as u64, arguments, at + u64::from(before + i * step), 20.min(u64::from(step - before))));
            let raw = arguments as *mut c_void;
            let address = unsafe { ID3D12Resource::from_raw_borrowed(&raw).map_or(0, |r| r.GetGPUVirtualAddress()) };
            lock(&CALLS).push(Call { place, frame: FRAME.load(Relaxed), kind, most, counted: count != 0, arguments: address + at });
        }
    }
    original!(3, (P, P, u32, P, u64, P, u64) -> (), (list, how, most, arguments, at, count, count_at))
}

fn numbers(c: &Call) -> [u32; 5] {
    // SAFETY: the buffer stays mapped, and the place is inside of it.
    unsafe { ((BUFFER[1].load(Relaxed) + c.place as usize * ROOM) as *const [u32; 5]).read_volatile() }
}

/// Allocate, map and unmap of the Vulkan driver.
static VULKAN: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

#[repr(C)]
struct Allocation {
    kind: u32,
    next: *const Allocation,
    size: u64,
    memory: u32,
}

/// All memory comes through here before anything is placed in it, textures as well.
unsafe extern "system" fn allocate(device: P, info: *const Allocation, callbacks: P, out: *mut u64) -> i32 {
    // SAFETY: the signatures of vkAllocateMemory, vkMapMemory and vkUnmapMemory; the processor can reach all memory of this driver.
    unsafe {
        let f: unsafe extern "system" fn(P, *const Allocation, P, *mut u64) -> i32 = transmute(VULKAN[0].load(Relaxed));
        let result = f(device, info, callbacks, out);
        let mut more = (*info).next;
        while result == 0 && !more.is_null() {
            // Memory that somebody else has filled already: imported from a file, a handle or an address.
            if matches!((*more).kind, 1_000_073_000 | 1_000_074_000 | 1_000_178_000) {
                return result;
            }
            more = (*more).next;
        }
        if result == 0 {
            let map: unsafe extern "system" fn(P, u64, u64, u64, u32, *mut *mut u8) -> i32 = transmute(VULKAN[1].load(Relaxed));
            let unmap: unsafe extern "system" fn(P, u64) = transmute(VULKAN[2].load(Relaxed));
            let mut at = std::ptr::null_mut();
            if map(device, *out, 0, u64::MAX, 0, &mut at) == 0 && !at.is_null() {
                std::ptr::write_bytes(at, *NONSENSE, (*info).size as usize);
                unmap(device, *out);
                FILLED[0].fetch_add(1, Relaxed);
                FILLED[1].fetch_add((*info).size, Relaxed);
            }
        }
        result
    }
}

fn follow_memory() -> Result<(), String> {
    // SAFETY: functions of the loaded Vulkan driver, by their names.
    unsafe {
        let driver = GetModuleHandleW(w!("winevulkan.dll")).map_err(|e| e.to_string())?;
        let find = |name: PCSTR| GetProcAddress(driver, name).map(|f| f as usize).ok_or("a function of the driver is missing");
        VULKAN[1].store(find(s!("vkMapMemory"))?, Relaxed);
        VULKAN[2].store(find(s!("vkUnmapMemory"))?, Relaxed);
        hook::function_into(find(s!("vkAllocateMemory"))?, allocate as *const () as usize, &VULKAN[0])
    }
}

fn describe(c: &Call) -> String {
    let n = numbers(c);
    let (what, n) = match c.kind {
        0 => ("draw", &n[..4]),
        1 => ("draw with indices", &n[..5]),
        2 => ("dispatch", &n[..3]),
        _ => ("other", &n[..]),
    };
    format!("frame {} {what} {n:?}{} from {:x}, at most {}", c.frame, if c.counted { " counted" } else { "" }, c.arguments, c.most)
}

fn odd(c: &Call) -> bool {
    let n = numbers(c).map(u64::from);
    match c.kind {
        0 | 1 => n[0].saturating_mul(n[1]) > 30_000_000,
        2 => n[0].saturating_mul(n[1]).saturating_mul(n[2]) > 4_000_000,
        _ => false,
    }
}

/// Between two frames: looks at the numbers of those that are done.
pub fn present() {
    if BUFFER[0].load(Relaxed) == 0 {
        return;
    }
    let frame = FRAME.fetch_add(1, Relaxed) + 1;
    let mut calls = lock(&CALLS);
    let done = calls.iter().take_while(|c| c.frame + 5 < frame).count();
    for c in calls.drain(..done) {
        TOTAL.fetch_add(1, Relaxed);
        if odd(&c) {
            log!("garbage: ODD {}", describe(&c));
        }
    }
}

pub fn counts() -> String {
    let last: Vec<String> = lock(&CALLS).iter().rev().take(8).map(describe).collect();
    format!(
        "{} buffers and pieces of memory with {} MB filled, {} indirect calls\n{}",
        FILLED[0].load(Relaxed),
        FILLED[1].load(Relaxed) >> 20,
        TOTAL.load(Relaxed),
        last.join("\n")
    )
}

/// A frame that doesn't end: says what the card was told in the last ones.
fn watch() {
    let (mut seen, mut since, mut told) = (0, 0, false);
    loop {
        std::thread::sleep(Duration::from_secs(5));
        let now = FRAME.load(Relaxed);
        if now != seen {
            (seen, since, told) = (now, 0, false);
            continue;
        }
        since += 5;
        if since >= 60 && !told {
            told = true;
            let calls: Vec<String> = lock(&CALLS).iter().rev().take(60).map(|c| format!("{}{}", if odd(c) { "ODD " } else { "" }, describe(c))).collect();
            log!("garbage: frame {now} doesn't end. Told to the card last:\n{}", calls.join("\n"));
        }
    }
}

pub fn device(device: &ID3D12Device) {
    let wanted = std::env::var("ELDEN_GARBAGE").unwrap_or_default();
    if wanted.is_empty() || !crate::io::slow() || ORIGINALS[0].load(Relaxed) != 0 {
        return;
    }
    FILL.store(wanted != "0", Relaxed);
    if wanted == "all" {
        match follow_memory() {
            Ok(()) => log!("all new memory is full of {:02x}", *NONSENSE),
            Err(e) => log!("garbage: {e}"),
        }
    }
    // SAFETY: plain calls; the indices are those of ID3D12Device and ID3D12GraphicsCommandList.
    unsafe {
        let mut buffer = None::<ID3D12Resource>;
        let made = device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: (PLACES * ROOM) as u64,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut buffer,
        );
        let mut at = std::ptr::null_mut();
        if let Some(buffer) = buffer.filter(|b| made.is_ok() && b.Map(0, None, Some(&mut at)).is_ok()) {
            BUFFER[1].store(at as usize, Relaxed);
            BUFFER[0].store(buffer.into_raw() as usize, Release);
        }
        let list = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).and_then(|a: ID3D12CommandAllocator| {
            let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None)?;
            l.Close()?;
            Ok((a, l))
        });
        let Ok((_memory, list)) = list else { return log!("garbage: no command list") };
        ORIGINALS[4].store(list.as_raw().cast::<*const usize>().read().add(15).read(), Relaxed);
        for (object, index, slot, detour) in [
            (device.as_raw(), 27, 0, committed as *const () as usize),
            (device.as_raw(), 29, 1, placed as *const () as usize),
            (device.as_raw(), 41, 2, signature as *const () as usize),
            (list.as_raw(), 59, 3, indirect as *const () as usize),
        ] {
            ORIGINALS[slot].store(object.cast::<*const usize>().read().add(index).read(), Relaxed);
            hook::method(object, index, detour);
        }
    }
    std::thread::spawn(watch);
    log!("new buffers are {}", if FILL.load(Relaxed) { "full of nonsense" } else { "left alone" });
}
