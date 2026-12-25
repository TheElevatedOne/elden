//! How long the graphics card works on each kind of step of a recorded frame: a time stamp whenever another kind begins.
use std::{
    collections::BTreeMap,
    ffi::c_void,
    fmt::Write as _,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
};

use elden_common::{d3d12, log};
use windows::{
    Win32::Graphics::{Direct3D12::*, Dxgi::Common::*},
    core::Interface,
};

const STAMPS: u32 = 16384;

struct Stamps {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    waited: u64,
    /// The spans of the frame: the stamps at both ends, and what was done between them.
    spans: Vec<(u32, u32, String)>,
}
// SAFETY: Direct3D 12 objects can be used from any thread, and the mutex keeps two from doing it at once.
unsafe impl Send for Stamps {}

static ALL: Mutex<Option<Stamps>> = Mutex::new(None);
static NEXT: AtomicU32 = AtomicU32::new(0);

fn all() -> MutexGuard<'static, Option<Stamps>> {
    ALL.lock().unwrap_or_else(|e| e.into_inner())
}

fn make(device: &ID3D12Device) -> windows::core::Result<Stamps> {
    // SAFETY: plain calls with complete descriptions.
    unsafe {
        let mut heap = None;
        device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: STAMPS, NodeMask: 0 }, &mut heap)?;
        let mut back = None;
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: STAMPS as u64 * 8,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut back,
        )?;
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
        list.Close()?;
        let empty = windows::core::Error::empty;
        Ok(Stamps {
            heap: heap.ok_or_else(empty)?,
            back: back.ok_or_else(empty)?,
            allocator,
            list,
            fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
            waited: 0,
            spans: Vec::new(),
        })
    }
}

pub fn start(device: &ID3D12Device) {
    match make(device) {
        Ok(stamps) => *all() = Some(stamps),
        Err(e) => log!("no time stamps for passes: {e}"),
    }
}

/// Writes a time stamp into a list that is being recorded.
pub fn stamp(list: usize) -> Option<u32> {
    let index = NEXT.fetch_add(1, Relaxed) % STAMPS;
    let raw = list as *mut c_void;
    let guard = all();
    // SAFETY: the list that the game is recording on this thread.
    unsafe { ID3D12GraphicsCommandList::from_raw_borrowed(&raw)?.EndQuery(&guard.as_ref()?.heap, D3D12_QUERY_TYPE_TIMESTAMP, index) };
    Some(index)
}

/// What a command counts as; nothing for those that don't matter by themselves.
pub fn group(text: &str) -> Option<String> {
    // Without the mark of its pipeline.
    let text = if text.starts_with('<') { text.split_once("> ").map_or(text, |t| t.1) } else { text };
    if text.starts_with("    ") || text.starts_with("HEAPS") || text.starts_with("BARRIER") {
        return None;
    }
    if text.starts_with("AS ") || text.starts_with("RAYS") {
        return Some(text.split_whitespace().take(if text.starts_with("AS") { 3 } else { 2 }).collect::<Vec<_>>().join(" "));
    }
    let first = text.split_whitespace().next()?;
    if text.contains("rt=[") && !text.contains(" draw 3x") && !text.contains(" draw 4x") {
        let targets = text.split("rt=[").nth(1).map_or(0, |t| t.split(']').next().unwrap_or("").split_whitespace().count());
        // Shadows: which map, and how much of it.
        if targets == 0 && let Some(map) = text.split("ds=").nth(1) {
            let map: Vec<_> = map.split_whitespace().filter(|w| w.starts_with('#') || w.contains('x')).take(2).collect();
            // The name of the first shader, which also says whether there is a second one.
            let shader = text.split(".vpo").next().unwrap_or(text).rsplit(['\\', '/']).next().unwrap_or("");
            let holes = if text.contains("(no pixel shader)") { "solid" } else { "with holes" };
            return Some(format!("things into 0 targets, depth {} {holes} {shader}", map.join(" ")));
        }
        return Some(format!("things into {targets} targets"));
    }
    Some(first.rsplit(['\\', '/']).next().unwrap_or(first).to_owned())
}

/// The marks of a list that is submitted in the frame.
pub fn add(marks: &[(u32, String)]) {
    if let Some(a) = all().as_mut() {
        a.spans.extend(marks.windows(2).filter(|w| !w[0].1.is_empty()).map(|w| (w[0].0, w[1].0, w[0].1.clone())));
    }
}

fn read(a: &mut Stamps, queue: &ID3D12CommandQueue) -> windows::core::Result<Vec<u64>> {
    // SAFETY: own objects that aren't in use: the last report waited for the card.
    unsafe {
        a.allocator.Reset()?;
        a.list.Reset(&a.allocator, None)?;
        a.list.ResolveQueryData(&a.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, STAMPS, &a.back, 0);
        a.list.Close()?;
        d3d12::execute_quietly(queue, &[Some(a.list.cast::<ID3D12CommandList>()?)]);
        a.waited += 1;
        queue.Signal(&a.fence, a.waited)?;
        let begun = std::time::Instant::now();
        while a.fence.GetCompletedValue() < a.waited && begun.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let mut data = std::ptr::null_mut();
        a.back.Map(0, None, Some(&mut data))?;
        let stamps = std::slice::from_raw_parts(data.cast::<u64>(), STAMPS as usize).to_vec();
        a.back.Unmap(0, None);
        Ok(stamps)
    }
}

/// Reads the stamps once the card is done with the frame, and adds them up.
pub fn report() -> String {
    let mut guard = all();
    let (Some(a), Some(queue)) = (guard.as_mut(), crate::gpu::queue()) else { return String::new() };
    let spans = std::mem::take(&mut a.spans);
    let stamps = match read(a, &queue) {
        Ok(stamps) => stamps,
        Err(e) => return format!("no time stamps: {e}\n"),
    };
    // SAFETY: a plain call.
    let per_ms = unsafe { queue.GetTimestampFrequency() }.unwrap_or(1).max(1) as f64 / 1000.0;
    let mut groups: BTreeMap<&str, (f64, u32)> = BTreeMap::new();
    let (mut first, mut last) = (u64::MAX, 0);
    for (from, to, name) in &spans {
        let (from, to) = (stamps[*from as usize], stamps[*to as usize]);
        first = first.min(from);
        last = last.max(to);
        let g = groups.entry(name).or_default();
        g.0 += to.saturating_sub(from) as f64 / per_ms;
        g.1 += 1;
    }
    let mut rows: Vec<_> = groups.into_iter().collect();
    rows.sort_by(|a, b| b.1.0.total_cmp(&a.1.0));
    let mut out = format!("TIME {:8.3} ms from the first to the last stamp, {} spans\n", last.saturating_sub(first) as f64 / per_ms, spans.len());
    for (name, (ms, count)) in rows {
        let _ = writeln!(out, "TIME {ms:8.3} ms {count:5} times {name}");
    }
    out
}
