//! Empties the textures that AMD's library makes for itself. Direct3D promises that new ones are empty, but Proton leaves
//! that out for this game, to save time. FSR goes on from the brightness that it finds in them, whatever that is, and may
//! never get away from it: the picture stays black.
use std::{
    cell::RefCell,
    ffi::c_void,
    mem::transmute,
    sync::{
        Once,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

use elden_common::hook;
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{Direct3D12::*, Dxgi::Common::*},
    },
    core::{GUID, HRESULT, Interface},
};

use crate::gpu;

/// Places in the function table of `ID3D12Device`.
const CREATE_COMMITTED: usize = 27;
const CREATE_PLACED: usize = 29;

/// The new textures and buffers that shaders write to, and the state each begins in.
pub struct Made(Vec<(ID3D12Resource, D3D12_RESOURCE_STATES)>);
// SAFETY: Direct3D 12 objects can be used from any thread.
unsafe impl Send for Made {}

type CommittedFn = unsafe extern "system" fn(
    *mut c_void, *const c_void, i32, *const D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATES, *const c_void, *const GUID, *mut *mut c_void,
) -> HRESULT;
type PlacedFn = unsafe extern "system" fn(
    *mut c_void, *mut c_void, u64, *const D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATES, *const c_void, *const GUID, *mut *mut c_void,
) -> HRESULT;

static ORIGINALS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

thread_local! {
    static MADE: RefCell<Option<Made>> = const { RefCell::new(None) };
}

/// Notices everything that is made on this thread meanwhile.
pub fn collect<R>(device: &ID3D12Device, work: impl FnOnce() -> R) -> (R, Made) {
    static HOOKED: Once = Once::new();
    HOOKED.call_once(|| {
        let hooks = [(CREATE_COMMITTED, on_committed as *const () as usize), (CREATE_PLACED, on_placed as *const () as usize)];
        for (i, (index, detour)) in hooks.into_iter().enumerate() {
            // SAFETY: the device's own table, which is longer than that. The original is there before anyone can need it.
            unsafe {
                ORIGINALS[i].store(device.as_raw().cast::<*const usize>().read().add(index).read(), Relaxed);
                hook::method(device.as_raw(), index, detour);
            }
        }
    });
    MADE.with(|m| *m.borrow_mut() = Some(Made(Vec::new())));
    let result = work();
    (result, MADE.with(|m| m.borrow_mut().take()).unwrap_or(Made(Vec::new())))
}

/// # Safety
/// `out` is what a successful call has filled with a resource, or null.
unsafe fn notice(result: HRESULT, state: D3D12_RESOURCE_STATES, out: *mut *mut c_void) {
    MADE.with(|m| {
        let Ok(mut made) = m.try_borrow_mut() else { return };
        let Some(made) = made.as_mut().filter(|_| result.is_ok() && !out.is_null()) else { return };
        // SAFETY: as promised.
        unsafe {
            let Some(object) = windows::core::IUnknown::from_raw_borrowed(&*out) else { return };
            let Ok(resource) = object.cast::<ID3D12Resource>() else { return };
            if resource.GetDesc().Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS) {
                made.0.push((resource, state));
            }
        }
    });
}

unsafe extern "system" fn on_committed(
    this: *mut c_void, heap: *const c_void, flags: i32, desc: *const D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES,
    clear: *const c_void, kind: *const GUID, out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: the original with its own arguments.
    unsafe {
        let original: CommittedFn = transmute(ORIGINALS[0].load(Relaxed));
        let result = original(this, heap, flags, desc, state, clear, kind, out);
        notice(result, state, out);
        result
    }
}

unsafe extern "system" fn on_placed(
    this: *mut c_void, heap: *mut c_void, offset: u64, desc: *const D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES,
    clear: *const c_void, kind: *const GUID, out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: the original with its own arguments.
    unsafe {
        let original: PlacedFn = transmute(ORIGINALS[1].load(Relaxed));
        let result = original(this, heap, offset, desc, state, clear, kind, out);
        notice(result, state, out);
        result
    }
}

/// Fills all of them with zeros. What this returns has to live until the card is done with the list.
pub fn clear(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, made: &Made) -> windows::core::Result<[ID3D12DescriptorHeap; 2]> {
    const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    // SAFETY: live resources in the states that they were made in, and descriptions that fit them.
    unsafe {
        let descs: Vec<_> = made.0.iter().map(|(r, _)| r.GetDesc()).collect();
        let count = descs.iter().map(|d| u32::from(d.MipLevels.max(1))).sum::<u32>().max(1);
        let heap = |flags| {
            device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: count,
                Flags: flags,
                NodeMask: 0,
            })
        };
        let heaps = [heap(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE)?, heap(D3D12_DESCRIPTOR_HEAP_FLAG_NONE)?];
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        list.SetDescriptorHeaps(&[Some(heaps[0].clone())]);
        let turn = |list: &ID3D12GraphicsCommandList, back: bool| {
            let barriers: Vec<_> = made
                .0
                .iter()
                .filter(|(_, state)| *state != WRITE)
                .map(|(r, state)| if back { gpu::transition(r, WRITE, *state) } else { gpu::transition(r, *state, WRITE) })
                .collect();
            if !barriers.is_empty() {
                list.ResourceBarrier(&barriers);
            }
        };
        turn(list, false);
        let mut place = 0;
        for ((resource, _), desc) in made.0.iter().zip(&descs) {
            for level in 0..u32::from(desc.MipLevels.max(1)) {
                let mut view = D3D12_UNORDERED_ACCESS_VIEW_DESC { Format: desc.Format, ..Default::default() };
                if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
                    view.Format = DXGI_FORMAT_R32_TYPELESS;
                    view.ViewDimension = D3D12_UAV_DIMENSION_BUFFER;
                    view.Anonymous.Buffer =
                        D3D12_BUFFER_UAV { NumElements: (desc.Width / 4) as u32, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() };
                } else if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
                    view.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE3D;
                    view.Anonymous.Texture3D = D3D12_TEX3D_UAV { MipSlice: level, FirstWSlice: 0, WSize: u32::MAX };
                } else if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D {
                    view.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2DARRAY;
                    view.Anonymous.Texture2DArray =
                        D3D12_TEX2D_ARRAY_UAV { MipSlice: level, FirstArraySlice: 0, ArraySize: u32::from(desc.DepthOrArraySize), PlaneSlice: 0 };
                } else {
                    view.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE1D;
                    view.Anonymous.Texture1D = D3D12_TEX1D_UAV { MipSlice: level };
                }
                let seen = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: heaps[0].GetGPUDescriptorHandleForHeapStart().ptr + (place * step) as u64 };
                let [first, second] =
                    [&heaps[0], &heaps[1]].map(|h| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: h.GetCPUDescriptorHandleForHeapStart().ptr + place * step });
                device.CreateUnorderedAccessView(resource, None, Some(&view), first);
                device.CreateUnorderedAccessView(resource, None, Some(&view), second);
                list.ClearUnorderedAccessViewUint(seen, second, resource, &[0; 4], &[] as &[RECT]);
                place += 1;
            }
        }
        // The clearing has to be over before anything else is done with them.
        list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() }]);
        turn(list, true);
        Ok(heaps)
    }
}

impl Made {
    /// Another one that nobody has written to yet, in the state for writing.
    pub fn add(&mut self, resource: &ID3D12Resource) {
        self.0.push((resource.clone(), D3D12_RESOURCE_STATE_UNORDERED_ACCESS));
    }

    /// For the log of the test rig.
    #[cfg(feature = "rig")]
    pub fn tell(&self) {
        for (r, state) in &self.0 {
            // SAFETY: a live resource.
            let d = unsafe { r.GetDesc() };
            elden_common::log!("made: {}x{}x{} levels {} format {} kind {} state {:x}", d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, d.Format.0, d.Dimension.0, state.0);
        }
    }
}
