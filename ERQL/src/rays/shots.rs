//! For the test rig: with `Test.W 12` the shadows of the next 12 frames go into files, as the rays leave them for the game's smoothing and as
//! that made them, so that frames can be compared (work/helpers/rays/flicker.py). A file begins with width, height and bytes per row.
use std::{
    fs::File,
    io::Write,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
};

use elden_common::log;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

use super::{buffer, lock};
use crate::{gpu, settings::test};

const PIXEL: u32 = 8;

struct Shot {
    name: &'static str,
    frame: u64,
    size: [u32; 2],
    row: u32,
    back: ID3D12Resource,
}

static SHOTS: Mutex<Vec<Shot>> = Mutex::new(Vec::new());
/// What the setting said last, and how many frames are left of that.
static ASKED: AtomicU32 = AtomicU32::new(0);
static LEFT: AtomicU32 = AtomicU32::new(0);

/// At the beginning of a frame's rays: whether this frame is written down. Also writes the files of those that the card is done with.
pub fn next_frame() {
    let asked = test(22, 0.0) as u32;
    if asked != ASKED.swap(asked, Relaxed) {
        LEFT.store(asked, Relaxed);
    } else if LEFT.load(Relaxed) > 0 {
        LEFT.fetch_sub(1, Relaxed);
    }
    let mut shots = lock(&SHOTS);
    let now = gpu::FRAME.load(Relaxed);
    while shots.first().is_some_and(|s| s.frame + gpu::BEHIND < now) {
        let shot = shots.remove(0);
        if let Err(e) = write(&shot) {
            log!("the picture of {}: {e}", shot.name);
        }
    }
}

pub fn wanted() -> bool {
    LEFT.load(Relaxed) > 0
}

fn write(shot: &Shot) -> std::io::Result<()> {
    let folder = std::env::var("ELDEN_PROBE").map_err(std::io::Error::other)?;
    let length = (shot.row * shot.size[1]) as usize;
    let mut at = std::ptr::null_mut();
    // SAFETY: a buffer to read from, of that length, which the card is done with.
    let bytes = unsafe {
        shot.back.Map(0, None, Some(&mut at))?;
        std::slice::from_raw_parts(at.cast::<u8>(), length)
    };
    let mut file = File::create(format!("{folder}/shadow-{:06}-{}.f16", shot.frame, shot.name))?;
    for number in [shot.size[0], shot.size[1], shot.row] {
        file.write_all(&number.to_le_bytes())?;
    }
    file.write_all(bytes)
}

/// Copies a texture with four half floats per pixel, `size` of it, that is ready for shaders to write to.
///
/// # Safety
/// An open list.
pub unsafe fn take(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, texture: &ID3D12Resource, size: [u32; 2], name: &'static str) {
    let row = (size[0] * PIXEL).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
    let bytes = u64::from(row * size[1]);
    let Ok(back) = buffer(device, bytes, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST) else { return };
    // SAFETY: two borrowed pointers that aren't released; the buffer has room for all rows.
    unsafe {
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&back),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R16G16B16A16_FLOAT, Width: size[0], Height: size[1], Depth: 1, RowPitch: row },
                },
            },
        };
        list.ResourceBarrier(&[gpu::transition(texture, super::WRITE, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        let part = D3D12_BOX { left: 0, top: 0, front: 0, right: size[0], bottom: size[1], back: 1 };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&part));
        list.ResourceBarrier(&[gpu::transition(texture, D3D12_RESOURCE_STATE_COPY_SOURCE, super::WRITE)]);
    }
    lock(&SHOTS).push(Shot { name, frame: gpu::FRAME.load(Relaxed), size, row, back });
}
