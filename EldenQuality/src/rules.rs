//! Only in builds for the test rig: tells the test DLL what a shader is about to read or write, and that checks it against
//! the rules of Direct3D 12.
use std::sync::OnceLock;

use windows::{
    Win32::{
        Graphics::Direct3D12::*,
        System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
    },
    core::{Interface, s, w},
};

type Needs = unsafe extern "system" fn(usize, usize, i32);
type Rays = unsafe extern "system" fn(usize, u64, u64, u32, u64);

/// Own shaders in this list go through this table of the game's, and through the scene whose view is at the last address.
pub fn rays(list: usize, table: u64, stride: u64, count: u32, scene: u64) {
    static CHECK: OnceLock<Option<Rays>> = OnceLock::new();
    // SAFETY: the test DLL exports this function with these arguments and stays loaded.
    let check = CHECK.get_or_init(|| unsafe {
        let probe = GetModuleHandleW(w!("probe.dll")).ok()?;
        GetProcAddress(probe, s!("elden_rays")).map(|f| std::mem::transmute(f))
    });
    if let Some(check) = check {
        // SAFETY: only notes the numbers.
        unsafe { check(list, table, stride, count, scene) };
    }
}

pub fn needs(list: &ID3D12GraphicsCommandList, things: &[&ID3D12Resource], state: D3D12_RESOURCE_STATES) {
    needs_at(list.as_raw() as usize, things, state);
}

pub fn needs_at(list: usize, things: &[&ID3D12Resource], state: D3D12_RESOURCE_STATES) {
    static CHECK: OnceLock<Option<Needs>> = OnceLock::new();
    // SAFETY: the test DLL exports this function with these arguments and stays loaded.
    let check = CHECK.get_or_init(|| unsafe {
        let probe = GetModuleHandleW(w!("probe.dll")).ok()?;
        GetProcAddress(probe, s!("elden_needs")).map(|f| std::mem::transmute(f))
    });
    if let Some(check) = check {
        for thing in things {
            // SAFETY: only compares the addresses.
            unsafe { check(list, thing.as_raw() as usize, state.0) };
        }
    }
}
