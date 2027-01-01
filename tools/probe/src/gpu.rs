//! How long the graphics card works on each frame: a time stamp in front of the first and behind the last command list.
use std::sync::{
    Mutex,
    atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
};

use elden_common::{d3d12, log};
use windows::{
    Win32::Graphics::{Direct3D12::*, Dxgi::{Common::*, IDXGIFactory2, IDXGISwapChain3}},
    core::Interface,
};

const SLOTS: usize = 16;

pub struct Gpu(Mutex<Option<Inner>>);
pub static GPU: Gpu = Gpu(Mutex::new(None));
/// Microseconds the card needed for the newest finished frame.
pub static FRAME_US: AtomicU64 = AtomicU64::new(0);

struct Slot {
    /// Holds the commands of the two lists.
    _allocator: ID3D12CommandAllocator,
    first: ID3D12GraphicsCommandList,
    last: ID3D12GraphicsCommandList,
    fence: u64,
}

/// How often the card had 0, 1, 2 and so on frames that weren't finished right after a frame was handed over, that one included.
pub static BEHIND: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];

/// The numbers since the last call, as text.
pub fn behind() -> String {
    let counts = BEHIND.iter().enumerate().map(|(i, n)| (i, n.swap(0, Relaxed))).filter(|(_, n)| *n > 0);
    counts.map(|(i, n)| format!("{i}:{n}")).collect::<Vec<_>>().join(" ")
}

struct Inner {
    queue: ID3D12CommandQueue,
    /// The lists write to it.
    _heap: ID3D12QueryHeap,
    readback: ID3D12Resource,
    fence: ID3D12Fence,
    slots: Vec<Slot>,
    frequency: u64,
    /// The frame being recorded; its first stamp is written with the first submission.
    frame: u64,
    begun: bool,
    read: u64,
    last_end: u64,
}
// SAFETY: Direct3D 12 objects can be used from any thread, and the mutex keeps two from doing it at once.
unsafe impl Send for Inner {}

impl Inner {
    fn new(queue: &ID3D12CommandQueue) -> windows::core::Result<Self> {
        // SAFETY: plain Direct3D calls with valid arguments.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            queue.GetDevice(&mut device)?;
            let device = device.ok_or_else(windows::core::Error::empty)?;
            let mut heap = None;
            let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: SLOTS as u32 * 2, NodeMask: 0 };
            device.CreateQueryHeap(&desc, &mut heap)?;
            let heap: ID3D12QueryHeap = heap.ok_or_else(windows::core::Error::empty)?;
            let mut readback = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: SLOTS as u64 * 16,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut readback,
            )?;
            let readback: ID3D12Resource = readback.ok_or_else(windows::core::Error::empty)?;
            let slots = (0..SLOTS as u32)
                .map(|i| {
                    let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                    let list = || device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None);
                    let first: ID3D12GraphicsCommandList = list()?;
                    first.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, i * 2);
                    first.Close()?;
                    let last: ID3D12GraphicsCommandList = list()?;
                    last.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, i * 2 + 1);
                    last.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, i * 2, 2, &readback, i as u64 * 16);
                    last.Close()?;
                    Ok(Slot { _allocator: allocator, first, last, fence: 0 })
                })
                .collect::<windows::core::Result<Vec<_>>>()?;
            Ok(Self {
                queue: queue.clone(),
                _heap: heap,
                readback,
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                slots,
                frequency: queue.GetTimestampFrequency()?.max(1),
                frame: 1,
                begun: false,
                read: 1,
                last_end: 0,
            })
        }
    }

    fn submit(&self, list: &ID3D12GraphicsCommandList) {
        if let Ok(list) = list.cast::<ID3D12CommandList>() {
            // Past the checker, which holds a lock of its own while others get to know of a submission.
            d3d12::execute_beneath(&self.queue, &[Some(list)]);
        }
    }

    fn begin(&mut self) {
        // SAFETY: plain Direct3D calls; a slot is only used again when the card is done with it.
        unsafe {
            let done = self.fence.GetCompletedValue();
            let slot = &self.slots[self.frame as usize % SLOTS];
            if self.begun || slot.fence > done {
                return;
            }
        }
        self.begun = true;
        self.submit(&self.slots[self.frame as usize % SLOTS].first);
    }

    fn end(&mut self) {
        if !self.begun {
            return;
        }
        self.begun = false;
        let index = self.frame as usize % SLOTS;
        self.submit(&self.slots[index].last);
        self.slots[index].fence = self.frame;
        // SAFETY: as above; the mapped range is inside the buffer.
        unsafe {
            let _ = self.queue.Signal(&self.fence, self.frame);
            self.frame += 1;
            let done = self.fence.GetCompletedValue();
            if done == u64::MAX {
                static TOLD: std::sync::Once = std::sync::Once::new();
                return TOLD.call_once(|| log!("THE CARD IS LOST after frame {}", self.read));
            }
            // How many whole frames the card still has in front of it, when the next one begins.
            let behind = self.frame - 1 - done.min(self.frame - 1);
            BEHIND[(behind as usize).min(BEHIND.len() - 1)].fetch_add(1, Relaxed);
            while self.read <= done {
                let at = self.read as usize % SLOTS;
                let mut data = std::ptr::null_mut();
                if self.readback.Map(0, None, Some(&mut data)).is_ok() {
                    let [start, end] = data.cast::<[u64; 2]>().add(at).read();
                    self.readback.Unmap(0, None);
                    let busy = end.saturating_sub(start.max(self.last_end));
                    self.last_end = end;
                    FRAME_US.store(busy * 1_000_000 / self.frequency, Relaxed);
                }
                self.read += 1;
            }
        }
    }
}

/// The queue that the game draws with.
pub fn queue() -> Option<ID3D12CommandQueue> {
    GPU.0.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|i| i.queue.clone())
}

/// The game's window.
pub static WINDOW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl d3d12::Listener for Gpu {
    fn device(&self, device: &ID3D12Device) {
        DEVICE.store(windows::core::Interface::as_raw(device) as usize, std::sync::atomic::Ordering::Relaxed);
        crate::lazy::device(device);
        crate::garbage::device(device);
        crate::capture::device(device);
        crate::crumbs::device(device);
        crate::lights::device(device);
        crate::shadowmask::device(device);
        crate::merge::device(device);
        crate::capture::follow_engine();
    }

    fn choose(&self, _: &IDXGIFactory2, chain: &IDXGISwapChain3, _: &ID3D12CommandQueue) -> d3d12::Choice {
        if d3d12::is_helper(chain) { d3d12::Choice::Ignore } else { d3d12::Choice::Follow }
    }

    fn swap_chain(&self, chain: &IDXGISwapChain3, queue: &ID3D12CommandQueue) {
        // SAFETY: plain call.
        if let Ok(desc) = unsafe { chain.GetDesc1() } {
            log!("swap chain {}x{} format {} buffers {} flags {:x}", desc.Width, desc.Height, desc.Format.0, desc.BufferCount, desc.Flags);
        }
        // SAFETY: as above.
        if let Ok(window) = unsafe { chain.GetHwnd() } {
            WINDOW.store(window.0 as usize, std::sync::atomic::Ordering::Relaxed);
        }
        // Only the first one is on the game's queue; AMD's swap chain has one of its own.
        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if inner.is_none() {
            match Inner::new(queue) {
                Ok(new) => {
                    *inner = Some(new);
                    crate::join::follow(queue);
                    if std::env::var_os("ELDEN_EARLY").is_some() {
                        crate::early::follow(queue);
                    }
                }
                Err(e) => log!("no graphics times: {e}"),
            }
        }
    }

    fn before_execute(&self, queue: &ID3D12CommandQueue, lists: &[Option<ID3D12CommandList>]) {
        crate::lights::submitted(lists);
        crate::capture::before_execute(lists);
        crate::capture::inflight::submitted(queue, lists);
        crate::slow::before_execute(queue);
        crate::crumbs::before_execute(queue.as_raw() as usize, lists);
        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(inner) = inner.as_mut().filter(|i| &i.queue == queue) {
            inner.begin();
        }
    }

    fn before_present(&self, _: &IDXGISwapChain3) {
        crate::world::send_focus();
        // AMD's swap chain presents on a thread of its own. The frame then ends with the beginning of the next one.
        if crate::bench::is_game_thread() {
            end_frame();
        }
        crate::capture::present();
        crate::garbage::present();
        crate::crumbs::present();
        crate::join::flush();
        crate::slow::before_present();
        crate::bench::present_begin();
    }

    fn after_present(&self, _: &IDXGISwapChain3) {
        crate::bench::present_end();
    }
}

/// Is this the queue that the game draws its picture with?
pub fn is_games(queue: &ID3D12CommandQueue) -> bool {
    GPU.0.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|i| &i.queue == queue)
}

/// When the game begins its next frame.
pub fn end_frame() {
    if let Some(inner) = GPU.0.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        inner.end();
    }
}

static DEVICE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// From now on the card counts as lost for everybody who asks (ID3D12Device::GetDeviceRemovedReason).
pub fn lose() -> Result<String, String> {
    unsafe extern "system" fn reason(_: usize) -> i32 {
        0x887A_0006u32 as i32
    }
    let device = DEVICE.load(std::sync::atomic::Ordering::Relaxed);
    if device == 0 {
        return Err("no device".into());
    }
    // SAFETY: a live device; the entry has this signature.
    unsafe { elden_common::hook::method(device as *const _, 37, reason as *const () as usize) }.map(|_| "lost".to_owned()).ok_or("not changed".to_owned())
}
