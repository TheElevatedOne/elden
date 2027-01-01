//! `slow MS`: the graphics card needs that long for every frame, one after the other, as a weak card does. What the game has
//! handed over waits for it, so that Direct3D holds the game back in Present as it does with a real one. Nothing is compared, so
//! that the game itself stays as fast as it is.
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering::Relaxed},
        mpsc::{Sender, channel},
    },
    time::{Duration, Instant},
};

use elden_common::log;
use windows::{
    Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12CommandQueue, ID3D12Device, ID3D12Fence},
    core::Interface,
};

static MS: AtomicU32 = AtomicU32::new(0);
static CARD: Mutex<Option<Card>> = Mutex::new(None);

struct Card {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    frames: Sender<(u64, Instant)>,
    /// The frame that is handed over, and when it will be done.
    number: u64,
    due: Instant,
    /// Nothing of this frame is handed over yet.
    fresh: bool,
}

pub fn order(ms: u32) -> String {
    MS.store(ms, Relaxed);
    format!("every frame takes the card {ms} ms")
}

/// Before the lists go to a queue. All of a frame waits, so that its end is seen as late as with a card that works on it.
pub fn before_execute(queue: &ID3D12CommandQueue) {
    let ms = MS.load(Relaxed);
    let mut card = CARD.lock().unwrap_or_else(|e| e.into_inner());
    if ms == 0 || !crate::gpu::is_games(queue) {
        return;
    }
    if card.is_none() {
        *card = begin(queue).inspect_err(|e| log!("slow: {e}")).ok();
    }
    let Some(card) = card.as_mut().filter(|c| c.fresh && &c.queue == queue) else { return };
    card.fresh = false;
    card.number += 1;
    card.due = card.due.max(Instant::now()) + Duration::from_millis(ms as u64);
    // SAFETY: plain call. The thread lets it go on.
    if unsafe { card.queue.Wait(&card.fence, card.number) }.is_ok() {
        let _ = card.frames.send((card.number, card.due));
    }
}

pub fn before_present() {
    if let Some(card) = CARD.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        card.fresh = true;
    }
}

fn begin(queue: &ID3D12CommandQueue) -> windows::core::Result<Card> {
    // SAFETY: plain calls.
    let fence: ID3D12Fence = unsafe {
        let mut device: Option<ID3D12Device> = None;
        queue.GetDevice(&mut device)?;
        device.ok_or_else(windows::core::Error::empty)?.CreateFence(0, D3D12_FENCE_FLAG_NONE)?
    };
    let (frames, all) = channel::<(u64, Instant)>();
    let done = fence.as_raw() as usize;
    std::thread::spawn(move || {
        for (number, due) in all {
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            let raw = done as *mut std::ffi::c_void;
            // SAFETY: the card above lives as long as the game.
            if let Some(fence) = unsafe { ID3D12Fence::from_raw_borrowed(&raw) } {
                // SAFETY: plain call.
                let _ = unsafe { fence.Signal(number) };
            }
        }
    });
    Ok(Card { queue: queue.clone(), fence, frames, number: 0, due: Instant::now(), fresh: true })
}
