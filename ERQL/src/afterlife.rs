//! Keeps the game's shadow maps for a while after it has deleted them. When their size changes, the game goes on drawing into an
//! old one for some frames, more of them while it loads, and doesn't wait for that with deleting it. A graphics card that draws
//! into memory that is gone hangs.
use std::sync::{Mutex, PoisonError, atomic::Ordering::Relaxed};

use windows::{Win32::Graphics::Direct3D12::*, core::Interface};

use crate::gpu;

/// For this many frames after the game's last hold on one is gone.
const LONGER: u64 = 120;
/// Smaller ones belong to lamps and to the picture. The game keeps their sizes.
const LARGE: u64 = 4096 * 2048;

struct Kept {
    map: ID3D12Resource,
    /// The last frame in which it was the game's as well.
    owned: u64,
}

static KEPT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

/// The game makes a view of a texture that it draws into.
pub fn see(texture: &ID3D12Resource, desc: &D3D12_RESOURCE_DESC) {
    if !desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL) || desc.Width * u64::from(desc.Height) < LARGE {
        return;
    }
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.iter().all(|k| k.map != *texture) {
        kept.push(Kept { map: texture.clone(), owned: gpu::FRAME.load(Relaxed) });
    }
}

/// Once per frame.
pub fn tidy() {
    let now = gpu::FRAME.load(Relaxed);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    kept.retain_mut(|k| {
        // How many hold on to it, this clone included, tells the end of the clone.
        let others = {
            let raw = k.map.clone().into_raw();
            // SAFETY: gives back the reference that was just taken.
            let left = unsafe { (Interface::vtable(&k.map).base__.base__.base__.base__.Release)(raw) };
            left - 1
        };
        if others > 0 {
            k.owned = now;
        }
        now <= k.owned + LONGER
    });
}
