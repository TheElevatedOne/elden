//! With `ELDEN_LIGHTS=1`: looks at every lamp that the game hands to the card, in every frame, for values that are no numbers.
//! The renderer keeps them in two lists: 1024 lamps of 208 bytes that shine everywhere, and 1024 of 192 with a cone.
use std::{
    collections::HashMap,
    ffi::c_void,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
    time::Instant,
};

use elden_common::{hook, log};
use windows::{
    Win32::Graphics::Direct3D12::*,
    core::Interface,
};

const LISTS: [(u64, usize, &str); 2] = [(212_992, 208, "lamp"), (196_608, 192, "spot")];

static COPY_BUFFER: AtomicUsize = AtomicUsize::new(0);
static COPY_ALL: AtomicUsize = AtomicUsize::new(0);
static LOOKED: AtomicU64 = AtomicU64::new(0);
static LAMPS: AtomicU64 = AtomicU64::new(0);
/// Copies that were recorded, by command list. The game may still write to what they copy until the list is submitted.
static WAITING: LazyLock<Mutex<HashMap<usize, Vec<(ID3D12Resource, ID3D12Resource, u64, u64)>>>> = LazyLock::new(Default::default);
static TOLD: LazyLock<Mutex<HashMap<(usize, usize), Instant>>> = LazyLock::new(Default::default);

/// # Safety
/// Both are live resources.
unsafe fn remember(list: usize, to: usize, from: usize, at: u64, size: u64) {
    unsafe {
        let (to, from) = (to as *mut c_void, from as *mut c_void);
        let (Some(to), Some(from)) = (ID3D12Resource::from_raw_borrowed(&to), ID3D12Resource::from_raw_borrowed(&from)) else { return };
        let width = to.GetDesc().Width;
        if LISTS.iter().any(|l| l.0 == width) {
            let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
            waiting.entry(list).or_default().push((to.clone(), from.clone(), at, size));
        }
    }
}

/// Right before the card gets these lists.
pub fn submitted(lists: &[Option<ID3D12CommandList>]) {
    if COPY_BUFFER.load(Relaxed) == 0 {
        return;
    }
    for list in lists.iter().flatten() {
        let copies = WAITING.lock().unwrap_or_else(|e| e.into_inner()).remove(&(list.as_raw() as usize));
        for (to, from, at, size) in copies.into_iter().flatten() {
            // SAFETY: kept alive since the copy was recorded.
            unsafe { look(&to, &from, at, size) };
        }
    }
}

/// # Safety
/// Both are live resources, and nobody writes to the part that is read.
unsafe fn look(to: &ID3D12Resource, from: &ID3D12Resource, at: u64, size: u64) {
    unsafe {
        let width = to.GetDesc().Width;
        let Some((kind, (_, stride, name))) = LISTS.iter().enumerate().find(|(_, l)| l.0 == width) else { return };
        let mut data = std::ptr::null_mut();
        if from.Map(0, None, Some(&mut data)).is_err() || data.is_null() {
            return;
        }
        let bytes = std::slice::from_raw_parts(data.cast::<u8>().add(at as usize), size.min(width) as usize);
        let lamps: Vec<Vec<f32>> = bytes
            .chunks_exact(*stride)
            .map(|lamp| lamp.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
            .collect();
        // Other things of the same size are copied too. A list of lamps has places, sizes and small whole numbers for the kind.
        let type_at = [16, 32][kind];
        let real = |v: &Vec<f32>| v[..3].iter().all(|x| x.abs() < 1e5) && (0.01..5000.0).contains(&v[3]) && (0.0..16.0).contains(&v[type_at]) && v[type_at].fract() == 0.0;
        let count = lamps.iter().filter(|v| real(v)).count();
        if lamps.is_empty() || bytes.len() % stride != 0 || count * 10 < lamps.len() * 8 {
            from.Unmap(0, None);
            return;
        }
        LAMPS.fetch_add(count as u64, Relaxed);
        if LOOKED.fetch_add(1, Relaxed) % 3000 == 0 {
            log!("{} {name}s, the first: {:?}", lamps.len(), &lamps[0][..20]);
        }
        LAST.lock().unwrap_or_else(|e| e.into_inner())[kind] = lamps.len();
        for (i, values) in lamps.iter().enumerate() {
            let odd = values[..12].iter().any(|v| !v.is_finite()) || values[4..7].iter().chain(&values[8..11]).any(|v| *v < 0.0 || *v > 1e7);
            if odd {
                *FRAMES.lock().unwrap_or_else(|e| e.into_inner()).entry((kind, i)).or_default() += 1;
                let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
                let last = told.get(&(kind, i));
                if last.is_none_or(|t| t.elapsed().as_secs() > 5) {
                    told.insert((kind, i), Instant::now());
                    log!("odd {name} {i} of {}: {:?}", lamps.len(), &values[..20]);
                }
            }
        }
        from.Unmap(0, None);
    }
}

unsafe extern "system" fn copy_buffer(list: usize, to: usize, to_at: u64, from: usize, at: u64, size: u64) {
    // SAFETY: the game's own arguments.
    unsafe {
        remember(list, to, from, at, size);
        let theirs: unsafe extern "system" fn(usize, usize, u64, usize, u64, u64) = std::mem::transmute(COPY_BUFFER.load(Relaxed));
        theirs(list, to, to_at, from, at, size);
    }
}

unsafe extern "system" fn copy_all(list: usize, to: usize, from: usize) {
    // SAFETY: as above.
    unsafe {
        remember(list, to, from, 0, u64::MAX);
        let theirs: unsafe extern "system" fn(usize, usize, usize) = std::mem::transmute(COPY_ALL.load(Relaxed));
        theirs(list, to, from);
    }
}

/// How many lamps the last list had, and how many frames each place in the lists had something odd in it.
static LAST: Mutex<[usize; 2]> = Mutex::new([0; 2]);
static FRAMES: LazyLock<Mutex<HashMap<(usize, usize), u32>>> = LazyLock::new(Default::default);

pub fn report() -> String {
    let mut frames: Vec<_> = std::mem::take(&mut *FRAMES.lock().unwrap_or_else(|e| e.into_inner())).into_iter().collect();
    frames.sort_unstable();
    log!("odd frames since the last report: {frames:?}, lists now {:?}", LAST.lock());
    format!("looked {} times at {} lamps, {} places were odd", LOOKED.load(Relaxed), LAMPS.load(Relaxed), TOLD.lock().map_or(0, |t| t.len()))
}

pub fn device(device: &ID3D12Device) {
    if std::env::var_os("ELDEN_LIGHTS").is_none() || COPY_BUFFER.load(Relaxed) != 0 {
        return;
    }
    // SAFETY: plain calls; the indices are those of ID3D12GraphicsCommandList.
    unsafe {
        let made = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).and_then(|a: ID3D12CommandAllocator| {
            let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None)?;
            l.Close()?;
            Ok((a, l))
        });
        let Ok((_allocator, list)) = made else { return log!("lamps: no command list") };
        let l = list.as_raw();
        for (index, detour, was) in [(15, copy_buffer as *const () as usize, &COPY_BUFFER), (17, copy_all as *const () as usize, &COPY_ALL)] {
            was.store(l.cast::<*const usize>().read().add(index).read(), Relaxed);
            hook::method(l, index, detour);
        }
    }
    log!("watching the lamps");
}
