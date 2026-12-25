//! A trial with `ELDEN_MASK=1` and the command `mask PERCENT`: fills the left part of each shadow map with the nearest depth before
//! anything is drawn, so that the card throws away everything there. Shows how much time the unseen part costs.
use std::{
    collections::HashMap,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed},
    },
};

use elden_common::{hook, log};
use windows::{
    Win32::{Foundation::RECT, Graphics::Direct3D12::*},
    core::Interface,
};

pub static PERCENT: AtomicU32 = AtomicU32::new(0);
/// `skip N`: draws into depth maps that are left out. 1: views of 8192, 2: of 4096, 4: of 2048 and less.
pub static SKIP: AtomicU32 = AtomicU32::new(0);
static DRAW: AtomicUsize = AtomicUsize::new(0);
static SKIPPED: AtomicU32 = AtomicU32::new(0);
static TARGETS: AtomicUsize = AtomicUsize::new(0);
static VIEWPORTS: AtomicUsize = AtomicUsize::new(0);
/// The depth map that each list draws into, if it draws into nothing else.
static DEPTH: LazyLock<Mutex<HashMap<usize, usize>>> = LazyLock::new(Default::default);

unsafe extern "system" fn set_targets(list: usize, count: u32, targets: usize, one: i32, depth: *const D3D12_CPU_DESCRIPTOR_HANDLE) {
    // SAFETY: the game's own arguments.
    unsafe {
        let theirs: unsafe extern "system" fn(usize, u32, usize, i32, *const D3D12_CPU_DESCRIPTOR_HANDLE) = std::mem::transmute(TARGETS.load(Relaxed));
        theirs(list, count, targets, one, depth);
        let mut all = DEPTH.lock().unwrap_or_else(|e| e.into_inner());
        if count == 0 && !depth.is_null() { all.insert(list, (*depth).ptr) } else { all.remove(&list) };
        if count != 0 {
            LEFT_OUT.set((list, false));
        }
    }
}

thread_local! {
    /// The list that this thread writes, and whether its draws are left out.
    static LEFT_OUT: std::cell::Cell<(usize, bool)> = const { std::cell::Cell::new((0, false)) };
}

unsafe extern "system" fn draw_indexed(list: usize, a: u32, b: u32, c: u32, d: i32, e: u32) {
    let (whose, out) = LEFT_OUT.get();
    if out && whose == list {
        SKIPPED.fetch_add(1, Relaxed);
        return;
    }
    // SAFETY: as above.
    unsafe {
        let theirs: unsafe extern "system" fn(usize, u32, u32, u32, i32, u32) = std::mem::transmute(DRAW.load(Relaxed));
        theirs(list, a, b, c, d, e);
    }
}

pub fn skipped() -> u32 {
    SKIPPED.swap(0, Relaxed)
}

unsafe extern "system" fn set_viewports(list: usize, count: u32, views: *const D3D12_VIEWPORT) {
    // SAFETY: as above.
    unsafe {
        let theirs: unsafe extern "system" fn(usize, u32, *const D3D12_VIEWPORT) = std::mem::transmute(VIEWPORTS.load(Relaxed));
        theirs(list, count, views);
        let skip = SKIP.load(Relaxed);
        if skip != 0 && count == 1 {
            let kind = match (*views).Width as u32 {
                5000.. => 1,
                3000.. => 2,
                _ => 4,
            };
            let shadow = DEPTH.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&list) && (*views).Width == (*views).Height;
            LEFT_OUT.set((list, shadow && skip & kind != 0));
        } else {
            LEFT_OUT.set((list, false));
        }
        let percent = PERCENT.load(Relaxed);
        if percent == 0 || count != 1 {
            return;
        }
        let v = &*views;
        if v.Width != v.Height || v.Width < 2048.0 {
            return;
        }
        let Some(depth) = DEPTH.lock().unwrap_or_else(|e| e.into_inner()).get(&list).copied() else { return };
        let raw = list as *mut std::ffi::c_void;
        let Some(commands) = ID3D12GraphicsCommandList::from_raw_borrowed(&raw) else { return };
        let (x, y, w, h) = (v.TopLeftX as i32, v.TopLeftY as i32, v.Width as i32, v.Height as i32);
        // As strips, like the real thing would need them.
        let rects: Vec<RECT> = (0..32)
            .map(|i| RECT { left: x, top: y + h * i / 32, right: x + w * percent as i32 / 100, bottom: y + h * (i + 1) / 32 })
            .collect();
        commands.ClearDepthStencilView(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: depth }, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, Some(&rects));
    }
}

pub fn device(device: &ID3D12Device) {
    if std::env::var_os("ELDEN_MASK").is_none() || TARGETS.load(Relaxed) != 0 {
        return;
    }
    // SAFETY: plain calls; the indices are those of ID3D12GraphicsCommandList.
    unsafe {
        let made = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).and_then(|a: ID3D12CommandAllocator| {
            let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None)?;
            l.Close()?;
            Ok((a, l))
        });
        let Ok((_allocator, list)) = made else { return log!("mask: no command list") };
        let l = list.as_raw();
        for (index, detour, was) in [
            (46, set_targets as *const () as usize, &TARGETS),
            (21, set_viewports as *const () as usize, &VIEWPORTS),
            (13, draw_indexed as *const () as usize, &DRAW),
        ] {
            was.store(l.cast::<*const usize>().read().add(index).read(), Relaxed);
            hook::method(l, index, detour);
        }
    }
    log!("shadow maps can be masked");
}
