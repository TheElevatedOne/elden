//! Between the game and its window.
//!
//! The game gets this module's swap chain. It draws into textures of the mod, which go to a swap chain like the one it asked
//! for, or to AMD's while frame generation is on. So the two can change places while the game runs, and the game never
//! notices.
use std::{
    ffi::c_void,
    sync::{
        Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use elden_common::{d3d12, log, lost, module};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_NOINTERFACE, HANDLE, HWND},
        Graphics::{
            Direct3D12::*,
            Dxgi::{Common::*, *},
            Gdi::{
                DEVMODEW, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE, ENUM_REGISTRY_SETTINGS, EnumDisplaySettingsW,
                GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW, MonitorFromWindow,
            },
        },
        System::Threading::{CreateEventW, INFINITE, WaitForSingleObject},
    },
    core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, OutRef, PCWSTR, Ref, Result, implement},
};

use crate::{
    antialiasing,
    generation::{Generator, Inputs},
    gpu::{self, text},
    motion,
    settings::{FRAME_GENERATION, test},
};

/// Lists for the copies: AMD's swap chain lets the game get this many pictures ahead.
const COPIES: usize = 4;

struct Screen {
    factory: IDXGIFactory2,
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    window: HWND,
    /// What the game asked for.
    game: DXGI_SWAP_CHAIN_DESC1,
    game_fullscreen: DXGI_SWAP_CHAIN_FULLSCREEN_DESC,
    /// The mode it chose for the monitor.
    mode: Option<DXGI_MODE_DESC>,
    /// Full screen or not, if it said so while the swap chain was being changed.
    wish: Option<Fullscreen>,
    colors: Option<DXGI_COLOR_SPACE_TYPE>,
    /// What the game draws into, and which of them comes next.
    pictures: Vec<ID3D12Resource>,
    current: usize,
    /// What shows them: a plain swap chain or that of the generator. None only while it is being changed.
    chain: Option<IDXGISwapChain4>,
    generator: Option<Generator>,
    /// There won't be computed pictures anymore.
    failed: bool,
    /// How many frames ago they were switched off. The lists of a frame or two may still use the generator.
    ending: u32,
    lists: Vec<(ID3D12CommandAllocator, u64)>,
    list: ID3D12GraphicsCommandList,
    next: usize,
    fence: ID3D12Fence,
    sent: u64,
    event: HANDLE,
    /// Pictures per second of the monitor: now, and as the desktop has it.
    refresh: f64,
    desktop_rate: f64,
    last: Instant,
}

/// Whether the window has the screen for itself, and which one.
type Fullscreen = (bool, Option<IDXGIOutput>);

// SAFETY: the game uses its swap chain on one thread at a time, and everything is behind the lock.
unsafe impl Send for Screen {}

/// Only held to look at it or to change it, never while something is done to the swap chain or the window: Windows may hand
/// the window its messages meanwhile, and the game answers some of them by asking its swap chain something.
static SCREEN: Mutex<Option<Screen>> = Mutex::new(None);

fn screen() -> MutexGuard<'static, Option<Screen>> {
    SCREEN.lock().unwrap_or_else(|e| e.into_inner())
}

fn with<T>(work: impl FnOnce(&mut Screen) -> Result<T>) -> Result<T> {
    match screen().as_mut() {
        Some(screen) => work(screen),
        None => Err(E_FAIL.into()),
    }
}

/// Asks the swap chain, or tells it something.
fn ask<T>(work: impl FnOnce(&IDXGISwapChain4) -> Result<T>) -> Result<T> {
    let chain = with(|s| s.chain())?;
    work(&chain)
}

/// Whether a picture is on its way to the window. AMD's library does only one thing at a time.
static BUSY: Mutex<bool> = Mutex::new(false);
static DONE: Condvar = Condvar::new();

struct Busy;

impl Busy {
    /// None if it is busy already.
    fn begin() -> Option<Self> {
        let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        (!std::mem::replace(&mut *busy, true)).then_some(Self)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        *BUSY.lock().unwrap_or_else(|e| e.into_inner()) = false;
        DONE.notify_all();
    }
}

/// What keeps pictures from being computed, in words for the player.
static OBSTACLE: Mutex<Option<String>> = Mutex::new(None);

/// Changes it, with a line in the log if something new is in the way.
fn hinder(reason: Option<&str>) {
    let mut now = OBSTACLE.lock().unwrap_or_else(|e| e.into_inner());
    if now.as_deref() != reason {
        if let Some(reason) = reason {
            log!("no frame generation: {reason}");
        }
        *now = reason.map(str::to_owned);
    }
}

/// The swap chain that the game gets in place of its own. None if there is no use for it.
pub fn replace(factory: &IDXGIFactory2, chain: &IDXGISwapChain3, queue: &ID3D12CommandQueue) -> Option<IDXGISwapChain4> {
    const LIBRARY: &str = "amd_fidelityfx_framegeneration_dx12.dll";
    if !module::own_path().with_file_name(LIBRARY).exists() {
        hinder(Some(&format!("{LIBRARY} is missing. It belongs next to ERQL.dll")));
        return None;
    }
    let mut current = screen();
    if current.is_some() || test(3, 0.0) == 9.0 {
        return None;
    }
    match Screen::new(factory, chain, queue) {
        Ok(screen) => {
            let g = &screen.game;
            log!("the game's pictures go through the mod: {} of {}x{}, format {}", g.BufferCount, g.Width, g.Height, g.Format.0);
            *current = Some(screen);
            Some(Chain.into())
        }
        Err(e) => {
            hinder(Some(&format!("the game's swap chain can't be replaced: {}", text(e))));
            None
        }
    }
}

/// Whether computed pictures are wanted and possible.
pub fn generates() -> bool {
    screen().as_ref().is_some_and(Screen::generates)
}

/// Hands a frame's depth and motion over.
pub fn prepare(list: &ID3D12GraphicsCommandList, inputs: &Inputs) {
    with_generator(|g| g.prepare(list, inputs));
}

/// The picture is complete, except for the menus.
pub fn before_menus(list: &ID3D12GraphicsCommandList, picture: &ID3D12Resource) {
    with_generator(|g| g.keep_clean(list, picture));
}

/// For the test rig: the kept picture in place of the one with the menus.
#[cfg(feature = "rig")]
pub fn show_clean(list: &ID3D12GraphicsCommandList) {
    with_generator(|g| g.show_clean(list));
}

fn with_generator(work: impl FnOnce(&mut Generator) -> std::result::Result<(), String>) {
    let busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    // Without the limit this could wait forever, for a game that has a message and waits for this thread.
    let waited = DONE.wait_timeout_while(busy, Duration::from_millis(50), |busy| *busy);
    let (_busy, limit) = waited.unwrap_or_else(|e| e.into_inner());
    if limit.timed_out() {
        return;
    }
    if let Some(screen) = screen().as_mut().filter(|s| s.generates()) {
        if let Some(Err(e)) = screen.generator.as_mut().map(work) {
            screen.fail(&e);
        }
    }
}

/// Pictures per second of the monitor that the window is on.
fn refresh_rate(window: HWND, which: ENUM_DISPLAY_SETTINGS_MODE) -> f64 {
    let mut monitor = MONITORINFOEXW::default();
    monitor.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: structures with their sizes set; a window that is gone gives the main monitor.
    let known = unsafe {
        let handle = MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY);
        let name = GetMonitorInfoW(handle, (&raw mut monitor).cast()).as_bool().then(|| PCWSTR(monitor.szDevice.as_ptr()));
        EnumDisplaySettingsW(name.unwrap_or(PCWSTR::null()), which, &mut mode).as_bool()
    };
    if known && (30..=1000).contains(&mode.dmDisplayFrequency) { mode.dmDisplayFrequency as f64 } else { 60.0 }
}

impl Screen {
    fn new(factory: &IDXGIFactory2, chain: &IDXGISwapChain3, queue: &ID3D12CommandQueue) -> Result<Self> {
        // SAFETY: plain calls with live objects.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            queue.GetDevice(&mut device)?;
            let device = device.ok_or(E_FAIL)?;
            let kind = queue.GetDesc().Type;
            let mut lists = Vec::new();
            for _ in 0..COPIES {
                lists.push((device.CreateCommandAllocator(kind)?, 0));
            }
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &lists[0].0, None)?;
            list.Close()?;
            let window = chain.GetHwnd()?;
            let mut screen = Self {
                factory: factory.clone(),
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                device,
                queue: queue.clone(),
                window,
                game: chain.GetDesc1()?,
                game_fullscreen: DXGI_SWAP_CHAIN_FULLSCREEN_DESC { Windowed: BOOL(1), ..chain.GetFullscreenDesc()? },
                mode: None,
                wish: None,
                colors: None,
                pictures: Vec::new(),
                current: 0,
                chain: Some(chain.cast()?),
                generator: None,
                failed: false,
                ending: 0,
                lists,
                list,
                next: 0,
                sent: 0,
                event: CreateEventW(None, false, false, None)?,
                refresh: refresh_rate(window, ENUM_CURRENT_SETTINGS),
                desktop_rate: refresh_rate(window, ENUM_REGISTRY_SETTINGS),
                last: Instant::now(),
            };
            screen.make_pictures()?;
            Ok(screen)
        }
    }

    fn make_pictures(&mut self) -> Result<()> {
        self.pictures.clear();
        self.current = 0;
        for _ in 0..self.game.BufferCount {
            let mut picture = None;
            // SAFETY: a complete description. The state is the one that buffers of a swap chain have.
            unsafe {
                self.device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: self.game.Width as u64,
                        Height: self.game.Height,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: self.game.Format,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_PRESENT,
                    None,
                    &mut picture,
                )?;
            }
            self.pictures.push(picture.ok_or(E_FAIL)?);
        }
        Ok(())
    }

    fn chain(&self) -> Result<IDXGISwapChain4> {
        self.chain.clone().ok_or(E_FAIL.into())
    }

    fn generates(&self) -> bool {
        self.generator.is_some() && self.ending == 0 && !self.failed
    }

    /// The next frames go back to the plain swap chain, for good.
    fn fail(&mut self, reason: &str) {
        hinder(Some(reason));
        self.failed = true;
    }

    fn wait_for(&self, value: u64) -> Result<()> {
        // SAFETY: a live fence and event.
        unsafe {
            if self.fence.GetCompletedValue() < value {
                self.fence.SetEventOnCompletion(value, self.event)?;
                WaitForSingleObject(self.event, INFINITE);
            }
        }
        Ok(())
    }

    /// Until the card has done everything that was sent so far.
    fn idle(&mut self) {
        self.sent += 1;
        // SAFETY: a live queue and fence.
        if unsafe { self.queue.Signal(&self.fence, self.sent) }.is_ok() {
            let _ = self.wait_for(self.sent);
        }
    }

    /// The game's mode for full screen has 60 pictures per second, whatever the monitor can do. That isn't enough for
    /// computed ones.
    fn wanted_mode(&self) -> Option<DXGI_MODE_DESC> {
        let mut mode = self.mode?;
        if self.generator.is_some() {
            mode.RefreshRate = DXGI_RATIONAL { Numerator: self.desktop_rate as u32, Denominator: 1 };
        }
        Some(mode)
    }

    /// Copies the game's picture to where it is shown from.
    fn copy(&mut self) -> Result<IDXGISwapChain4> {
        let chain = self.chain()?;
        let used = self.lists[self.next].1;
        self.wait_for(used)?;
        // SAFETY: live objects of the same size and format; the allocator's commands are done.
        unsafe {
            let back: ID3D12Resource = chain.GetBuffer(chain.GetCurrentBackBufferIndex())?;
            let picture = &self.pictures[self.current];
            let allocator = &self.lists[self.next].0;
            allocator.Reset()?;
            self.list.Reset(allocator, None)?;
            const SHOWN: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_PRESENT;
            const FROM: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;
            const TO: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;
            self.list.ResourceBarrier(&[gpu::transition(picture, SHOWN, FROM), gpu::transition(&back, SHOWN, TO)]);
            self.list.CopyResource(&back, picture);
            self.list.ResourceBarrier(&[gpu::transition(picture, FROM, SHOWN), gpu::transition(&back, TO, SHOWN)]);
            self.list.Close()?;
            d3d12::execute_quietly(&self.queue, &[Some(self.list.cast()?)]);
            self.sent += 1;
            self.queue.Signal(&self.fence, self.sent)?;
        }
        self.lists[self.next].1 = self.sent;
        self.next = (self.next + 1) % COPIES;
        self.current = (self.current + 1) % self.pictures.len();
        Ok(chain)
    }

    /// With a computed picture between every two, the game may be only half as fast as the monitor. How long until its next
    /// frame should begin.
    fn pause(&mut self) -> Option<Instant> {
        self.generator.as_ref()?;
        // A little less, so that pictures don't pile up in front of the monitor.
        let due = self.last + Duration::from_secs_f64(2.0 / self.refresh * 1.002);
        self.last = due.max(Instant::now());
        Some(due)
    }

}

/// Frames without depth and motion, until it isn't a loading screen anymore.
const MANY: u32 = 300;
const NO_ANTIALIASING: &str = "the game draws without its antialiasing, which the computed pictures are made from. Set \
                               Antialiasing Quality to High in the game's graphics settings";

/// Shows the game's picture.
fn present(sync: u32, flags: DXGI_PRESENT) -> Result<HRESULT> {
    let (start, stop) = with(|s| {
        let wanted = FRAME_GENERATION.on() && !s.failed;
        if wanted || s.generator.is_none() {
            s.ending = 0;
        } else {
            s.ending += 1;
        }
        Ok((wanted && s.generator.is_none(), s.ending > 2))
    })?;
    if start {
        start_generation()?;
    } else if stop {
        log!("frame generation is off");
        stop_generation()?;
    }
    // Windows gives a window only one swap chain. While something else holds on to the one before, there is no picture.
    if with(|s| Ok(s.chain.is_none()))? && (make_plain().is_err() || settle((false, None)).is_err()) {
        return Ok(HRESULT(0));
    }
    // The game may have changed the size of its pictures in the middle of that.
    let game = with(|s| Ok(s.game))?;
    // SAFETY: a live swap chain, here and below.
    let now = ask(|chain| unsafe { chain.GetDesc1() })?;
    if (now.Width, now.Height, now.Format) != (game.Width, game.Height, game.Format) {
        resize_chain(game.BufferCount, [game.Width, game.Height], game.Format, DXGI_SWAP_CHAIN_FLAG(game.Flags as i32))?;
    }
    let chain = with(Screen::copy)?;
    let told = with(|s| {
        let told = s.generator.as_mut().map_or(Ok(()), Generator::next);
        match s.generator.as_ref().map(Generator::waits) {
            Some(0) if !s.failed => hinder(None),
            // The world is drawn all the time, but without what the computed pictures are made from.
            Some(MANY..) if motion::drawn() => hinder(Some(NO_ANTIALIASING)),
            _ => {}
        }
        Ok(told.map_err(|e| s.fail(&e)).is_ok())
    })?;
    if !told {
        // This picture is lost.
        return Ok(HRESULT(0));
    }
    Ok(unsafe { chain.Present(sync, flags) })
}

/// Changes from the plain swap chain to AMD's.
fn start_generation() -> Result<()> {
    let fullscreen = leave_fullscreen();
    let (old, device, factory, queue, window, game, game_fullscreen) = with(|s| {
        s.idle();
        Ok((s.chain.take(), s.device.clone(), s.factory.clone(), s.queue.clone(), s.window, s.game, s.game_fullscreen))
    })?;
    // Only one swap chain may have the window.
    let others = old.map_or(0, holders);
    match Generator::new(&device, &factory, &queue, window, &game, &game_fullscreen) {
        Ok(generator) => with(|s| {
            s.chain = Some(generator.chain.clone());
            s.generator = Some(generator);
            Ok(())
        })?,
        Err(e) => {
            let held = if others > 0 { ", because another program still uses the game's swap chain, such as an overlay" } else { "" };
            with(|s| Ok(s.fail(&format!("{e}{held}"))))?;
            if make_plain().is_err() {
                return Ok(());
            }
        }
    }
    settle(fullscreen)?;
    let refresh = refresh_rate(window, ENUM_CURRENT_SETTINGS);
    with(|s| {
        s.refresh = refresh;
        if s.generates() {
            log!("frame generation is on, for {refresh} pictures per second");
            if refresh < 90.0 {
                let half = refresh / 2.0;
                log!("the monitor is set to {refresh} pictures per second, so {half} of them come from the game and {half} are computed");
            }
        }
        Ok(())
    })
}

/// Back to the plain swap chain.
fn stop_generation() -> Result<()> {
    let fullscreen = leave_fullscreen();
    let old = with(|s| {
        s.idle();
        s.ending = 0;
        Ok((s.chain.take(), s.generator.take()))
    })?;
    drop(old);
    if make_plain().is_err() {
        return Ok(());
    }
    settle(fullscreen)
}

/// Lets go of a swap chain and tells how many others don't.
fn holders(chain: IDXGISwapChain4) -> u32 {
    let raw = chain.into_raw();
    // SAFETY: a live object, and its reference goes the way that every COM object has for it.
    unsafe { ((**raw.cast::<*const IUnknown_Vtbl>()).Release)(raw) }
}

fn make_plain() -> Result<()> {
    let (factory, queue, window, game, fullscreen) =
        with(|s| Ok((s.factory.clone(), s.queue.clone(), s.window, s.game, s.game_fullscreen)))?;
    // SAFETY: as the game made it.
    let made = d3d12::aloof(|| unsafe {
        factory.CreateSwapChainForHwnd(&queue, window, &game, Some(&raw const fullscreen), None::<&IDXGIOutput>)?.cast()
    });
    static TOLD: AtomicBool = AtomicBool::new(false);
    match made {
        Ok(chain) => with(|s| {
            TOLD.store(false, Relaxed);
            s.chain = Some(chain);
            Ok(())
        }),
        Err(e) => {
            // It is tried again with every picture.
            if !TOLD.swap(true, Relaxed) {
                log!("error: the game's swap chain can't be made again: {}", text(e.clone()));
            }
            Err(e)
        }
    }
}

fn fullscreen() -> Fullscreen {
    let (mut on, mut output) = (BOOL(0), None);
    // SAFETY: two results.
    let known = ask(|chain| unsafe { chain.GetFullscreenState(Some(&mut on), Some(&mut output)) });
    (known.is_ok() && on.as_bool(), output)
}

/// A swap chain can't go while its window has the screen for itself. Gives back how it was.
fn leave_fullscreen() -> Fullscreen {
    let state = fullscreen();
    if state.0 {
        // SAFETY: a live swap chain, here and below.
        if let Err(e) = ask(|chain| unsafe { chain.SetFullscreenState(false, None) }) {
            log!("full screen: {}", text(e));
        }
    }
    state
}

/// Tells a new swap chain what the old one knew.
fn settle(before: Fullscreen) -> Result<()> {
    let (chain, colors, mode, wish) = with(|s| Ok((s.chain()?, s.colors, s.wanted_mode(), s.wish.take())))?;
    if let Some(colors) = colors {
        let _ = unsafe { chain.SetColorSpace1(colors) };
    }
    let (on, output) = wish.unwrap_or(before);
    if on {
        let done = unsafe {
            chain.SetFullscreenState(true, output.as_ref()).and_then(|()| mode.map_or(Ok(()), |mode| chain.ResizeTarget(&mode)))
        };
        if let Err(e) = done {
            log!("full screen: {}", text(e));
        }
    }
    Ok(())
}

/// What the game does when the size of its window has changed.
fn resize(count: u32, size: [u32; 2], format: DXGI_FORMAT, flags: DXGI_SWAP_CHAIN_FLAG) -> Result<()> {
    let ready = with(|s| {
        // The game has let go of its pictures.
        s.idle();
        s.pictures.clear();
        Ok(s.chain.is_some())
    })?;
    if ready {
        resize_chain(count, size, format, flags)?;
        // SAFETY: a live swap chain.
        let now = ask(|chain| unsafe { chain.GetDesc1() })?;
        with(|s| Ok(s.game = now))?;
    } else {
        // It is being changed and gets this size before the next picture.
        with(|s| {
            let g = &mut s.game;
            let or = |new: u32, old: u32| if new == 0 { old } else { new };
            (g.BufferCount, g.Width, g.Height) = (or(count, g.BufferCount), or(size[0], g.Width), or(size[1], g.Height));
            g.Format = if format == DXGI_FORMAT_UNKNOWN { g.Format } else { format };
            g.Flags = flags.0 as u32;
            Ok(())
        })?;
    }
    let refresh = refresh_rate(with(|s| Ok(s.window))?, ENUM_CURRENT_SETTINGS);
    with(|s| {
        s.refresh = refresh;
        s.make_pictures()
    })
}

fn resize_chain(count: u32, size: [u32; 2], format: DXGI_FORMAT, flags: DXGI_SWAP_CHAIN_FLAG) -> Result<()> {
    let (chain, generator) = with(|s| Ok((s.chain()?, s.generator.take())))?;
    let Some(mut generator) = generator else {
        // SAFETY: nothing holds the old buffers.
        return unsafe { chain.ResizeBuffers(count, size[0], size[1], format, flags) };
    };
    generator.idle();
    let done = generator.resize(count, size, format, flags);
    with(|s| Ok(s.generator = Some(generator)))?;
    if let Err(e) = done {
        with(|s| Ok(s.fail(&e)))?;
        drop(chain);
        stop_generation()?;
        return resize_chain(count, size, format, flags);
    }
    Ok(())
}

fn wait_until(due: Instant) {
    let left = due.saturating_duration_since(Instant::now());
    if let Some(sleep) = left.checked_sub(Duration::from_micros(300)) {
        std::thread::sleep(sleep);
    }
    while Instant::now() < due {
        std::hint::spin_loop();
    }
}

/// What the game holds.
#[implement(IDXGISwapChain4)]
struct Chain;

impl Drop for Chain {
    fn drop(&mut self) {
        let old = screen().take();
        if let Some(mut old) = old {
            old.idle();
        }
    }
}

/// `QueryInterface` as the methods want it that give another object.
unsafe fn query(object: &impl Interface, identifier: *const GUID, out: *mut *mut c_void) -> Result<()> {
    if identifier.is_null() || out.is_null() {
        return Err(E_NOINTERFACE.into());
    }
    // SAFETY: the caller's pointers.
    unsafe { object.query(identifier, out).ok() }
}

#[allow(non_snake_case)]
impl IDXGIObject_Impl for Chain_Impl {
    fn SetPrivateData(&self, name: *const GUID, size: u32, data: *const c_void) -> Result<()> {
        // SAFETY: the caller's arguments, here and in all the methods below.
        ask(|chain| unsafe { chain.SetPrivateData(name, size, data) })
    }
    fn SetPrivateDataInterface(&self, name: *const GUID, object: Ref<'_, IUnknown>) -> Result<()> {
        ask(|chain| unsafe { chain.SetPrivateDataInterface(name, object.as_ref()) })
    }
    fn GetPrivateData(&self, name: *const GUID, size: *mut u32, data: *mut c_void) -> Result<()> {
        ask(|chain| unsafe { chain.GetPrivateData(name, size, data) })
    }
    fn GetParent(&self, identifier: *const GUID, parent: *mut *mut c_void) -> Result<()> {
        with(|s| unsafe { query(&s.factory, identifier, parent) })
    }
}

#[allow(non_snake_case)]
impl IDXGIDeviceSubObject_Impl for Chain_Impl {
    fn GetDevice(&self, identifier: *const GUID, device: *mut *mut c_void) -> Result<()> {
        with(|s| unsafe { query(&s.device, identifier, device) })
    }
}

#[allow(non_snake_case)]
impl IDXGISwapChain_Impl for Chain_Impl {
    fn Present(&self, sync: u32, flags: DXGI_PRESENT) -> HRESULT {
        if flags.contains(DXGI_PRESENT_TEST) {
            return ask(|chain| Ok(unsafe { chain.Present(sync, flags) })).unwrap_or_else(|e| e.code());
        }
        let work = || {
            antialiasing::next_frame();
            let Some(busy) = Busy::begin() else { return HRESULT(0) };
            let result = present(sync, flags).unwrap_or_else(|e| e.code());
            drop(busy);
            if let Some(device) = antialiasing::device() {
                lost::check(&device);
            }
            let due = screen().as_mut().and_then(Screen::pause);
            if let Some(due) = due {
                wait_until(due);
            }
            result
        };
        match std::panic::catch_unwind(work) {
            Ok(result) => result,
            Err(_) => {
                if let Some(screen) = screen().as_mut() {
                    screen.fail("an error");
                }
                HRESULT(0)
            }
        }
    }

    fn GetBuffer(&self, buffer: u32, identifier: *const GUID, surface: *mut *mut c_void) -> Result<()> {
        with(|s| unsafe { query(s.pictures.get(buffer as usize).ok_or(DXGI_ERROR_INVALID_CALL)?, identifier, surface) })
    }

    fn SetFullscreenState(&self, on: BOOL, target: Ref<'_, IDXGIOutput>) -> Result<()> {
        let chain = with(|s| {
            if s.chain.is_none() {
                s.wish = Some((on.as_bool(), target.as_ref().cloned()));
            }
            Ok(s.chain.clone())
        })?;
        chain.map_or(Ok(()), |chain| unsafe { chain.SetFullscreenState(on.as_bool(), target.as_ref()) })
    }

    fn GetFullscreenState(&self, on: *mut BOOL, target: OutRef<'_, IDXGIOutput>) -> Result<()> {
        let (state, output) = fullscreen();
        if !on.is_null() {
            unsafe { *on = BOOL::from(state) };
        }
        if !target.is_null() {
            target.write(output)?;
        }
        Ok(())
    }

    fn GetDesc(&self) -> Result<DXGI_SWAP_CHAIN_DESC> {
        let (game, window) = with(|s| Ok((s.game, s.window)))?;
        let windowed = BOOL::from(!fullscreen().0);
        let mode = ask(|chain| unsafe { chain.GetDesc() }).map(|d| d.BufferDesc).unwrap_or_default();
        Ok(DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC { Width: game.Width, Height: game.Height, Format: game.Format, ..mode },
            SampleDesc: game.SampleDesc,
            BufferUsage: game.BufferUsage,
            BufferCount: game.BufferCount,
            OutputWindow: window,
            Windowed: windowed,
            SwapEffect: game.SwapEffect,
            Flags: game.Flags,
        })
    }

    fn ResizeBuffers(&self, count: u32, width: u32, height: u32, format: DXGI_FORMAT, flags: &DXGI_SWAP_CHAIN_FLAG) -> Result<()> {
        resize(count, [width, height], format, *flags)
    }

    fn ResizeTarget(&self, mode: *const DXGI_MODE_DESC) -> Result<()> {
        let mode = unsafe { mode.as_ref() }.copied();
        let (chain, mode) = with(|s| {
            s.mode = mode;
            Ok((s.chain.clone(), s.wanted_mode().ok_or(DXGI_ERROR_INVALID_CALL)?))
        })?;
        chain.map_or(Ok(()), |chain| unsafe { chain.ResizeTarget(&mode) })
    }

    fn GetContainingOutput(&self) -> Result<IDXGIOutput> {
        ask(|chain| unsafe { chain.GetContainingOutput() })
    }

    fn GetFrameStatistics(&self, statistics: *mut DXGI_FRAME_STATISTICS) -> Result<()> {
        ask(|chain| unsafe { chain.GetFrameStatistics(statistics) })
    }

    fn GetLastPresentCount(&self) -> Result<u32> {
        ask(|chain| unsafe { chain.GetLastPresentCount() })
    }
}

#[allow(non_snake_case)]
impl IDXGISwapChain1_Impl for Chain_Impl {
    fn GetDesc1(&self) -> Result<DXGI_SWAP_CHAIN_DESC1> {
        with(|s| Ok(s.game))
    }
    fn GetFullscreenDesc(&self) -> Result<DXGI_SWAP_CHAIN_FULLSCREEN_DESC> {
        ask(|chain| unsafe { chain.GetFullscreenDesc() })
    }
    fn GetHwnd(&self) -> Result<HWND> {
        with(|s| Ok(s.window))
    }
    fn GetCoreWindow(&self, _: *const GUID, _: *mut *mut c_void) -> Result<()> {
        Err(DXGI_ERROR_INVALID_CALL.into())
    }
    fn Present1(&self, sync: u32, flags: DXGI_PRESENT, _: *const DXGI_PRESENT_PARAMETERS) -> HRESULT {
        // The parameters only name the parts that changed.
        self.Present(sync, flags)
    }
    fn IsTemporaryMonoSupported(&self) -> BOOL {
        BOOL(0)
    }
    fn GetRestrictToOutput(&self) -> Result<IDXGIOutput> {
        ask(|chain| unsafe { chain.GetRestrictToOutput() })
    }
    fn SetBackgroundColor(&self, color: *const DXGI_RGBA) -> Result<()> {
        ask(|chain| unsafe { chain.SetBackgroundColor(color) })
    }
    fn GetBackgroundColor(&self) -> Result<DXGI_RGBA> {
        ask(|chain| unsafe { chain.GetBackgroundColor() })
    }
    fn SetRotation(&self, rotation: DXGI_MODE_ROTATION) -> Result<()> {
        ask(|chain| unsafe { chain.SetRotation(rotation) })
    }
    fn GetRotation(&self) -> Result<DXGI_MODE_ROTATION> {
        ask(|chain| unsafe { chain.GetRotation() })
    }
}

#[allow(non_snake_case)]
impl IDXGISwapChain2_Impl for Chain_Impl {
    fn SetSourceSize(&self, width: u32, height: u32) -> Result<()> {
        ask(|chain| unsafe { chain.SetSourceSize(width, height) })
    }
    fn GetSourceSize(&self, width: *mut u32, height: *mut u32) -> Result<()> {
        ask(|chain| unsafe { chain.GetSourceSize(width, height) })
    }
    fn SetMaximumFrameLatency(&self, frames: u32) -> Result<()> {
        ask(|chain| unsafe { chain.SetMaximumFrameLatency(frames) })
    }
    fn GetMaximumFrameLatency(&self) -> Result<u32> {
        ask(|chain| unsafe { chain.GetMaximumFrameLatency() })
    }
    fn GetFrameLatencyWaitableObject(&self) -> HANDLE {
        ask(|chain| Ok(unsafe { chain.GetFrameLatencyWaitableObject() })).unwrap_or_default()
    }
    fn SetMatrixTransform(&self, matrix: *const DXGI_MATRIX_3X2_F) -> Result<()> {
        ask(|chain| unsafe { chain.SetMatrixTransform(matrix) })
    }
    fn GetMatrixTransform(&self, matrix: *mut DXGI_MATRIX_3X2_F) -> Result<()> {
        ask(|chain| unsafe { chain.GetMatrixTransform(matrix) })
    }
}

#[allow(non_snake_case)]
impl IDXGISwapChain3_Impl for Chain_Impl {
    fn GetCurrentBackBufferIndex(&self) -> u32 {
        with(|s| Ok(s.current as u32)).unwrap_or(0)
    }
    fn CheckColorSpaceSupport(&self, colors: DXGI_COLOR_SPACE_TYPE) -> Result<u32> {
        ask(|chain| unsafe { chain.CheckColorSpaceSupport(colors) })
    }
    fn SetColorSpace1(&self, colors: DXGI_COLOR_SPACE_TYPE) -> Result<()> {
        with(|s| Ok(s.colors = Some(colors)))?;
        ask(|chain| unsafe { chain.SetColorSpace1(colors) })
    }
    fn ResizeBuffers1(
        &self,
        count: u32,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
        flags: &DXGI_SWAP_CHAIN_FLAG,
        _: *const u32,
        _: *const Option<IUnknown>,
    ) -> Result<()> {
        resize(count, [width, height], format, *flags)
    }
}

#[allow(non_snake_case)]
impl IDXGISwapChain4_Impl for Chain_Impl {
    fn SetHDRMetaData(&self, kind: DXGI_HDR_METADATA_TYPE, size: u32, data: *const c_void) -> Result<()> {
        let bytes = (!data.is_null()).then(|| unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size as usize) });
        ask(|chain| unsafe { chain.SetHDRMetaData(kind, bytes) })
    }
}
