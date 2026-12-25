//! Before the rays, the game brings the shape of everything that bends up to date: a shader works out where the corners are now,
//! and the tree of boxes that the rays go through is fitted to them. It does this for one thing after the other, and the card has
//! to finish each of these small steps before it may begin the next. None of them needs anything from another thing, so here
//! all corners are worked out at once, and then all trees.
use std::{
    cell::{Cell, RefCell},
    mem::{ManuallyDrop, transmute},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

use elden_common::{hook, log, pattern};
use windows::{Win32::Graphics::Direct3D12::*, core::Interface};

use super::{buffer, test, wanted};
use crate::lists;

/// Goes through the things that are this thread's, with the command list for them.
const LOOP: &str = "48 89 5C 24 08 48 89 74 24 10 4C 89 44 24 18 57 48 83 EC 20 48 8B 72 18";
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// Room for what the card notes down while it fits trees.
const ROOM: u64 = 8 << 20;

struct Scratch {
    device: ID3D12Device5,
    _buffer: ID3D12Resource,
    address: u64,
}
// SAFETY: Direct3D 12 objects can be used from any thread.
unsafe impl Send for Scratch {}
// SAFETY: as above.
unsafe impl Sync for Scratch {}

struct Fit {
    what: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC,
    shapes: Vec<D3D12_RAYTRACING_GEOMETRY_DESC>,
}

#[derive(Default)]
struct Gathered {
    list: usize,
    /// The state in which the corners were before, once the card has been told to wait for everything that reads them.
    opened: Option<D3D12_RESOURCE_STATES>,
    /// Corners that are done, and have yet to be made readable.
    done: Vec<D3D12_RESOURCE_BARRIER>,
    fits: Vec<Fit>,
    /// What the game wants to wait for after each fitting.
    waits: Vec<D3D12_RESOURCE_BARRIER>,
    after_fit: bool,
}

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static GATHERED: RefCell<Gathered> = RefCell::new(Gathered::default());
}

/// Whether this thread is in the middle of it.
#[inline]
pub fn on() -> bool {
    ON.get()
}

fn scratch(list: usize) -> Option<&'static Scratch> {
    static SCRATCH: OnceLock<Option<Scratch>> = OnceLock::new();
    SCRATCH
        .get_or_init(|| {
            let make = || -> windows::core::Result<Scratch> {
                let raw = list as *mut std::ffi::c_void;
                let mut device = None::<ID3D12Device5>;
                // SAFETY: the list that the game records, and plain calls with complete descriptions.
                unsafe {
                    let list = ID3D12GraphicsCommandList::from_raw_borrowed(&raw).ok_or(windows::core::Error::empty())?;
                    list.GetDevice(&mut device)?;
                    let device = device.ok_or(windows::core::Error::empty())?;
                    let (kind, flags) = (D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
                    let buffer = buffer(&device, ROOM, kind, flags, D3D12_RESOURCE_STATE_COMMON)?;
                    Ok(Scratch { address: buffer.GetGPUVirtualAddress(), _buffer: buffer, device })
                }
            };
            make().inspect_err(|e| log!("rays: no room to fit things together: {e}")).ok()
        })
        .as_ref()
}

pub fn everything() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 { UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: ManuallyDrop::new(None) }) },
    }
}

/// States before and after, and the resource, if it is a change of state.
fn change(b: &D3D12_RESOURCE_BARRIER) -> Option<(D3D12_RESOURCE_STATES, D3D12_RESOURCE_STATES, usize)> {
    (b.Type == D3D12_RESOURCE_BARRIER_TYPE_TRANSITION).then(|| {
        // SAFETY: the kind says which one it is; the pointer is only compared.
        unsafe {
            let t = &b.Anonymous.Transition;
            (t.StateBefore, t.StateAfter, transmute::<&ManuallyDrop<Option<ID3D12Resource>>, &usize>(&t.pResource).to_owned())
        }
    })
}

fn copy(b: &D3D12_RESOURCE_BARRIER) -> D3D12_RESOURCE_BARRIER {
    // SAFETY: nothing in it is counted or let go through the copy.
    unsafe { std::ptr::read(b) }
}

impl Gathered {
    /// Gives the card all that has been put off.
    fn finish(&mut self) {
        let list = self.list;
        #[cfg(feature = "rig")]
        count::see(self.fits.len(), self.done.len(), self.waits.len());
        self.opened = None;
        self.after_fit = false;
        if self.fits.is_empty() {
            if !self.done.is_empty() {
                lists::barrier_now(list, &self.done);
            }
            self.done.clear();
            return;
        }
        let Some(scratch) = scratch(list) else { return };
        self.done.push(everything());
        lists::barrier_now(list, &self.done);
        self.done.clear();
        let mut used = 0;
        for fit in &mut self.fits {
            fit.what.Inputs.Anonymous.pGeometryDescs = fit.shapes.as_ptr();
            let mut size = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
            let mut inputs = fit.what.Inputs;
            inputs.Flags &= !D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE;
            // SAFETY: a complete description, and the shapes are alive.
            unsafe { scratch.device.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut size) };
            let needed = size.UpdateScratchDataSizeInBytes.next_multiple_of(256);
            if needed <= ROOM {
                if used + needed > ROOM {
                    lists::barrier_now(list, &[everything()]);
                    used = 0;
                }
                fit.what.ScratchAccelerationStructureData = scratch.address + used;
                used += needed;
            } else {
                // The game's own room, for which this one has to be alone.
                lists::barrier_now(list, &[everything()]);
            }
            lists::build_now(list, &fit.what);
            if needed > ROOM {
                lists::barrier_now(list, &[everything()]);
            }
        }
        self.fits.clear();
        self.waits.push(everything());
        lists::barrier_now(list, &self.waits);
        self.waits.clear();
    }

    fn barriers(&mut self, list: usize, all: &[D3D12_RESOURCE_BARRIER]) {
        self.list = list;
        let after_fit = std::mem::take(&mut self.after_fit);
        if after_fit && all.iter().all(|b| b.Type == D3D12_RESOURCE_BARRIER_TYPE_UAV) {
            self.waits.extend(all.iter().map(copy));
            return;
        }
        let mut now = Vec::new();
        for b in all {
            match change(b) {
                Some((before, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, thing)) => {
                    if self.done.iter().filter_map(change).any(|(_, _, t)| t == thing) {
                        // The same corners a second time.
                        self.finish();
                    }
                    // Nothing has read them since the first wait.
                    if self.opened != Some(before) {
                        self.opened = Some(before);
                        now.push(copy(b));
                    }
                }
                Some((D3D12_RESOURCE_STATE_UNORDERED_ACCESS, _, _)) => self.done.push(copy(b)),
                _ => now.push(copy(b)),
            }
        }
        if !now.is_empty() {
            lists::barrier_now(list, &now);
        }
    }
}

pub fn barriers(list: usize, all: &[D3D12_RESOURCE_BARRIER]) {
    GATHERED.with_borrow_mut(|g| g.barriers(list, all));
}

/// Whether the building of a tree is put off.
pub fn put_off(list: usize, what: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, more: u32) -> bool {
    let inputs = &what.Inputs;
    let fits = inputs.Flags.0 & D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE.0 != 0
        && inputs.Type == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL
        && inputs.DescsLayout == D3D12_ELEMENTS_LAYOUT_ARRAY
        && more == 0
        && scratch(list).is_some();
    GATHERED.with_borrow_mut(|g| {
        g.list = list;
        if !fits {
            g.finish();
            return false;
        }
        // SAFETY: as many shapes as the game says, which are only valid during its call.
        let shapes = unsafe { std::slice::from_raw_parts(inputs.Anonymous.pGeometryDescs, inputs.NumDescs as usize) }.to_vec();
        g.fits.push(Fit { what: *what, shapes });
        g.after_fit = true;
        true
    })
}

unsafe extern "system" fn all_things(job: usize, things: usize, context: usize, next: usize) {
    // SAFETY: the original with its own arguments.
    let original = || unsafe {
        transmute::<usize, unsafe extern "system" fn(usize, usize, usize, usize)>(ORIGINAL.load(Relaxed))(job, things, context, next)
    };
    #[cfg(feature = "rig")]
    if test(19, 0.0) == 3.0 {
        return;
    }
    if !wanted() || test(19, 0.0) == 1.0 {
        return original();
    }
    ON.set(true);
    original();
    ON.set(false);
    GATHERED.with_borrow_mut(Gathered::finish);
}

pub fn follow() {
    let Some(at) = pattern::find_function("the fitting of things for rays", LOOP) else { return };
    // SAFETY: the function with these four arguments.
    if let Err(e) = unsafe { hook::function_into(at, all_things as *const () as usize, &ORIGINAL) } {
        log!("rays: things are fitted one after the other: {e}");
    }
}

/// How much is done together.
#[cfg(feature = "rig")]
mod count {
    use super::*;
    use std::sync::atomic::AtomicU32;

    static COUNTS: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];

    pub fn see(fits: usize, done: usize, waits: usize) {
        for (count, n) in COUNTS.iter().zip([usize::from(fits > 0), fits, done, waits]) {
            count.fetch_add(n as u32, Relaxed);
        }
        if COUNTS[4].fetch_add(1, Relaxed) == 5000 {
            let [groups, fits, done, waits, all] = COUNTS.each_ref().map(|c| c.swap(0, Relaxed));
            log!("rays: {fits} trees fitted in {groups} groups, {done} corners and {waits} waits put off, in {all} goes");
        }
    }
}
