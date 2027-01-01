//! FSR in place of the game's own antialiasing. The game draws the scene with a camera that is moved a little in every frame,
//! then blends the frames into each other. AMD's library does that blending better, from the same inputs.
use std::{
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use elden_common::log;
use eldenring::cs::CSCamera;
use fromsoftware_shared::FromStatic;
use windows::{
    Win32::Graphics::{Direct3D12::*, Dxgi::Common::*},
    core::Interface,
};

use crate::{
    afterlife, card, characters, empty, ffx,
    generation::Inputs,
    gpu::{self, Carried, Gpu, Seen, text},
    jitter, lists, motion, rays, resolution, samplers, screen,
    settings::{FSR3, GAME, METHOD, SHARPNESS, TEXTURE_DETAIL, test},
    textures,
};

static CLEAN: &[u8] = include_bytes!("../shaders/bin/clean.cs.dxil");
/// Nothing the game draws is this bright on purpose.
const BRIGHTEST: f32 = 30000.0;
/// FSR reads the picture in blocks of this size, also at its end.
const PAST: u32 = 64;
static FINISH: &[u8] = include_bytes!("../shaders/bin/finish.ps.dxil");
static DEEPEN: &[u8] = include_bytes!("../shaders/bin/deepen.ps.dxil");
static SPREAD: &[u8] = include_bytes!("../shaders/bin/spread.cs.dxil");

/// What a texture that a shader reads is in, between two passes of the game.
const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATES(
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0,
);

struct Fsr {
    context: ffx::Context,
    /// The part of the picture that the scene takes up, and the whole.
    part: [u32; 2],
    size: [u32; 2],
    /// As it was asked for, and whether it is FSR 3.1 in the end.
    method: usize,
    three: bool,
    result: ID3D12Resource,
    /// The game's picture without pixels that would stay in its memory.
    clean: ID3D12Resource,
    fresh: bool,
    /// The first frame with a result.
    since: u64,
    /// The library's own textures until they are empty, then what it took to empty them.
    made: Option<empty::Made>,
    emptied: Option<[ID3D12DescriptorHeap; 2]>,
    auto: bool,
}

// SAFETY: used by one thread at a time, behind the lock.
unsafe impl Send for Fsr {}

/// Size of the scene and of the picture, and the method.
type Kind = ([u32; 2], [u32; 2], usize);

struct Aa {
    gpu: Gpu,
    fsr: Option<Fsr>,
    /// What can't be made isn't tried again until something changes.
    refused: Option<Kind>,
    building: bool,
    /// From the pass before: depth and motion.
    sources: Option<[ID3D12Resource; 2]>,
    /// The game's own depth, its copy, and its motion, if the scene was drawn smaller than the picture.
    small: Option<[ID3D12Resource; 3]>,
    /// What glows, and own textures for the full size of that and of the motion. The game's texture is from the frame before, and
    /// after a loading screen it may be gone: only a fresh one is used, and it is let go of once the card is through with it.
    glow: Seen,
    spread: Option<([ID3D12Resource; 2], [u32; 2])>,
    /// The game's motion and the own one together, and whether it was only just made.
    moved: Option<(ID3D12Resource, [u32; 2], bool)>,
    #[cfg(feature = "rig")]
    check: Option<(crate::check::Check, Option<ID3D12Resource>)>,
    last: Instant,
    /// This frame has a picture from FSR that the sharpening can start from.
    done: bool,
    /// Computed pictures need depth and motion too.
    generates: bool,
    /// The last frame's picture went through the sharpening, so nothing else reads the antialiased one.
    sharpens: bool,
}

static AA: Mutex<Option<Aa>> = Mutex::new(None);
static TOLD: AtomicBool = AtomicBool::new(false);
/// The frame in which the game last prepared its antialiasing with everything that belongs to a scene.
static SEEN: AtomicU64 = AtomicU64::new(u64::MAX);

fn lock() -> MutexGuard<'static, Option<Aa>> {
    AA.lock().unwrap_or_else(|e| e.into_inner())
}

/// Once the game has a device.
pub fn start(device: &ID3D12Device) {
    card::of(device);
    characters::start(device);
    match Gpu::new(device) {
        Ok(mut gpu) => {
            if let Err(e) = gpu.ready(FINISH, DXGI_FORMAT_R11G11B10_FLOAT) {
                log!("the picture's shader: {e}");
            }
            *lock() = Some(Aa {
                gpu,
                fsr: None,
                refused: None,
                building: false,
                sources: None,
                small: None,
                glow: Seen::new(),
                spread: None,
                moved: None,
                #[cfg(feature = "rig")]
                check: None,
                last: Instant::now(),
                done: false,
                generates: false,
                sharpens: false,
            });
        }
        Err(e) => log!("own drawing isn't possible: {e}"),
    }
}

/// Some loaders start the mods when the game has been running for a while. It then has its device and all its pipelines already,
/// and nothing of what is drawn goes through this mod anymore. Nobody would know why nothing changes.
pub fn tell_if_late() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(60));
        if lock().is_none() {
            log!(
                "ERQL was loaded too late: the game had set up its graphics already. FSR, upscaling, frame generation and ray \
                 tracing stay off. Start the mod with Mod Engine 3. With Elden Mod Loader, make a file mods\\ERQL\\load.txt with a \
                 0 in it"
            );
        }
    });
}

/// Whether the frame before had the game's antialiasing. Without it nothing brings a smaller scene up to the full size, and if
/// this mod doesn't see it, nothing does that for depth, motion and glow.
pub fn seen() -> bool {
    gpu::FRAME.load(Relaxed).checked_sub(SEEN.load(Relaxed)).is_some_and(|ago| ago <= 2)
}

/// The game's device.
pub fn device() -> Option<ID3D12Device> {
    lock().as_ref().map(|aa| aa.gpu.device.clone())
}

/// Between two frames.
pub fn next_frame() {
    #[cfg(feature = "rig")]
    crate::order::note("present");
    gpu::FRAME.fetch_add(1, Relaxed);
    afterlife::tidy();
    gpu::tidy();
    let generates = screen::generates();
    if let Some(aa) = lock().as_mut() {
        aa.gpu.tidy();
        aa.generates = generates;
        let own = METHOD.index() != GAME && aa.fsr.is_some();
        let fewer = resolution::share().log2();
        samplers::shift(&aa.gpu.device, if own { fewer - TEXTURE_DETAIL.get() } else { fewer });
        motion::set_active((own || generates) && test(7, 0.0) != 1.0);
        #[cfg(feature = "rig")]
        if test(7, 0.0) == 2.0 && gpu::FRAME.load(Relaxed) % 300 == 0 {
            let d: Vec<_> = lists::DRY.iter().map(|d| d.swap(0, Relaxed)).collect();
            log!("dry: {d:?} (still without/with buffer, moving without/with)");
        }
    }
}

/// AMD's library takes a while to start, so that happens on a thread of its own while the game goes on.
fn build(device: &ID3D12Device, (part, size, method): Kind) -> Result<Fsr, String> {
    let api = ffx::api()?;
    #[allow(unused_mut)]
    let mut versions = ffx::versions(api, ffx::CREATE_UPSCALE, device.as_raw());
    // To see here what other cards get.
    #[cfg(feature = "rig")]
    if std::env::var_os("ELDEN_NO_FSR4").is_some() {
        versions.retain(|(_, name)| !name.starts_with("4."));
    }
    let names: Vec<_> = versions.iter().map(|(_, n)| n.as_str()).collect();
    let wanted = if method == FSR3 { "3." } else { "4." };
    // Not every card can run FSR 4. AMD's library knows which ones can, and 3.1 runs on all of them.
    let Some((id, name)) = versions.iter().find(|(_, n)| n.starts_with(wanted)).or(versions.first()) else {
        return Err("AMD's library has no version for this graphics card".into());
    };
    if !name.starts_with(wanted) {
        log!("FSR {wanted}x doesn't run on this graphics card, {name} takes its place");
    }
    let from = if part == size { String::new() } else { format!(" from {}x{}", part[0], part[1]) };
    log!("FSR versions for this graphics card: {}. Starting {name} at {}x{}{from}", names.join(", "), size[0], size[1]);
    let mut chosen = ffx::OverrideVersion { header: ffx::Header::new(ffx::OVERRIDE_VERSION), id: *id };
    let mut built_for =
        ffx::CreateUpscaleVersion { header: ffx::Header::new(ffx::CREATE_UPSCALE_VERSION), version: ffx::UPSCALER_VERSION };
    built_for.header.next = &mut chosen.header;
    let mut backend = ffx::CreateBackendDx12 { header: ffx::Header::new(ffx::CREATE_BACKEND_DX12), device: device.as_raw() };
    backend.header.next = &mut built_for.header;
    let dim = |s: [u32; 2]| ffx::Dim { width: s[0], height: s[1] };
    let auto = test(5, 0.0) == 0.0;
    let mut create = ffx::CreateUpscale {
        header: ffx::Header { ty: ffx::CREATE_UPSCALE, next: &mut backend.header },
        flags: ffx::UPSCALE_HDR | ffx::UPSCALE_DEPTH_INVERTED | if auto { ffx::UPSCALE_AUTO_EXPOSURE } else { 0 },
        max_render_size: dim(part),
        max_upscale_size: dim(size),
        message: Some(ffx::on_message),
    };
    let own = Gpu::new(device).map_err(text)?;
    let result = own.texture(size, DXGI_FORMAT_R16G16B16A16_FLOAT).map_err(text)?;
    let clean = own.texture(size, DXGI_FORMAT_R11G11B10_FLOAT).map_err(text)?;
    let mut context: ffx::Context = std::ptr::null_mut();
    // SAFETY: a complete chain of structures that lives through the call.
    let (code, mut made) = empty::collect(device, || unsafe { (api.create)(&mut context, &mut create.header, std::ptr::null()) });
    made.add(&clean);
    if code != ffx::RETURN_OK {
        return Err(format!("AMD's library refused ({code})"));
    }
    #[cfg(feature = "rig")]
    made.tell();
    // SAFETY: just made.
    log!("FSR {} runs", unsafe { ffx::provider(api, &mut context) });
    Ok(Fsr { context, part, size, method, three: name.starts_with("3."), result, clean, fresh: true, since: u64::MAX, made: Some(made), emptied: None, auto })
}

fn end(mut fsr: Fsr) {
    if let Ok(api) = ffx::api() {
        // SAFETY: the card is done with it.
        unsafe { (api.destroy)(&mut fsr.context, std::ptr::null()) };
    }
}

impl Aa {
    /// Whether FSR can do this frame. If not, it is started and the game's own antialiasing goes on meanwhile.
    fn ready(&mut self, size: [u32; 2]) -> bool {
        let method = METHOD.index();
        if method == GAME {
            return false;
        }
        // The setting may not have got through to the game yet, or the one before is still at work.
        let part = resolution::part(size);
        let fits = self.fsr.as_ref().is_some_and(|f| (f.part, f.size) == (part, size));
        let kind = (resolution::wanted_part(size), size, method);
        if self.fsr.as_ref().is_some_and(|f| (f.part, f.size, f.method) == kind) || self.building || self.refused == Some(kind) {
            return fits;
        }
        self.building = true;
        let device = Carried(self.gpu.device.clone());
        std::thread::spawn(move || {
            let device = device;
            let made = build(&device.0, kind);
            if let Some(aa) = lock().as_mut() {
                aa.building = false;
                match made {
                    Ok(fsr) => {
                        if let Some(old) = aa.fsr.replace(fsr) {
                            aa.gpu.retire(move || end(old));
                        }
                    }
                    Err(e) => {
                        log!("FSR can't be used: {e}");
                        aa.refused = Some(kind);
                    }
                }
            }
        });
        fits
    }
}

/// The last frame's picture without jitter, readable. This frame's may have been recorded already, but the card isn't there yet.
pub fn picture() -> Option<ID3D12Resource> {
    lock().as_ref()?.fsr.as_ref().filter(|f| f.since < gpu::FRAME.load(Relaxed)).map(|f| f.result.clone())
}

/// How the camera sees: vertical angle, nearest and farthest distance.
pub fn camera() -> [f32; 3] {
    // SAFETY: only numbers are read; the game makes its camera long before the first frame.
    let camera = unsafe { CSCamera::instance() };
    camera.map_or([0.84, 0.05, 10000.0], |c| [c.pers_cam_1.fov, c.pers_cam_1.near_plane, c.pers_cam_1.far_plane])
}

impl Aa {
    /// The game's motion with that of plants, flags and birds put into it.
    fn merged(&mut self, list: usize, depth: &ID3D12Resource, game: &ID3D12Resource, size: [u32; 2]) -> Option<ID3D12Resource> {
        if self.moved.as_ref().is_none_or(|(_, s, _)| *s != size) {
            let new = self.gpu.texture(size, DXGI_FORMAT_R16G16_FLOAT).ok()?;
            if let Some((old, ..)) = self.moved.replace((new, size, true)) {
                let old = Carried(old);
                self.gpu.retire(move || drop(old));
            }
        }
        let (result, _, fresh) = self.moved.as_mut()?;
        let [_, near, far] = camera();
        let gpu = &mut self.gpu;
        let done = lists::aside(list, |commands| {
            const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            // SAFETY: a live texture; it stays readable between two frames.
            unsafe {
                if !std::mem::take(fresh) {
                    commands.ResourceBarrier(&[gpu::transition(result, READ, WRITE)]);
                }
                let done = motion::merge(gpu, commands, [depth, game, result], [size, resolution::part(size)], [near, far]);
                commands.ResourceBarrier(&[gpu::transition(result, WRITE, READ)]);
                done
            }
        });
        match done? {
            Ok(()) => Some(result.clone()),
            Err(e) => {
                if !TOLD.swap(true, Relaxed) {
                    log!("own motion: {e}");
                }
                None
            }
        }
    }
}

fn size_of(texture: &ID3D12Resource) -> [u32; 2] {
    // SAFETY: a live texture.
    let desc = unsafe { texture.GetDesc() };
    [desc.Width as u32, desc.Height]
}

/// The step before: only its inputs are needed.
pub fn prepare(list: usize) -> bool {
    #[cfg(feature = "rig")]
    crate::order::note("record: prepare antialiasing");
    let mut guard = lock();
    let Some(aa) = guard.as_mut() else { return false };
    aa.sources = None;
    aa.done = false;
    aa.small = None;
    if let [Some(depth), Some(copy), Some(motion)] = [0, 2, 3].map(|place| textures::bound(list, place)) {
        SEEN.store(gpu::FRAME.load(Relaxed), Relaxed);
        if resolution::share() != 1.0 {
            aa.small = Some([depth, copy, motion]);
        }
    }
    if METHOD.index() == GAME && !aa.generates {
        return false;
    }
    let (Some(depth), Some(motion)) = (textures::bound(list, 2), textures::bound(list, 3)) else {
        if !TOLD.swap(true, Relaxed) {
            log!("antialiasing: the game's depth and motion weren't found");
        }
        return false;
    };
    let size = size_of(&motion);
    let ready = aa.ready(size);
    let motion = if (ready || aa.generates) && motion::active() { aa.merged(list, &depth, &motion, size).unwrap_or(motion) } else { motion };
    #[cfg(feature = "rig")]
    if test(6, 0.0) == 2.0 && ready {
        if aa.check.is_none() {
            aa.check = crate::check::Check::new(&aa.gpu, size).ok().map(|c| (c, None));
        }
        if let Some((_, game)) = &mut aa.check {
            *game = textures::bound(list, 3);
        }
    } else {
        aa.check = None;
    }
    aa.sources = Some([depth, motion]);
    ready
}

/// The game's antialiasing itself.
pub fn antialias(list: usize, format: DXGI_FORMAT) -> bool {
    #[cfg(feature = "rig")]
    crate::order::note("record: antialiasing");
    let done = by_fsr(list, format);
    if resolution::share() != 1.0 {
        spread(list);
    }
    done
}

/// What is still drawn into the picture, and what makes it glow, needs depth, motion and glow in the picture's size.
fn spread(list: usize) {
    let mut guard = lock();
    let Some(aa) = guard.as_mut() else { return };
    let Some([depth, copy, motion]) = aa.small.take() else { return };
    let size = size_of(&copy);
    let part = resolution::part(size);
    let glow = aa.glow.get().filter(|g| size_of(g) == size);
    let gpu = &mut aa.gpu;
    if aa.spread.as_ref().is_none_or(|(_, s)| *s != size) {
        let made = (gpu.texture(size, DXGI_FORMAT_R16G16_FLOAT), gpu.texture(size, DXGI_FORMAT_R11G11B10_FLOAT));
        let (Ok(own_motion), Ok(own_glow)) = made else { return resolution::give_up("there is no memory for it") };
        if let Some((old, _)) = aa.spread.replace(([own_motion, own_glow], size)) {
            let old = old.map(Carried);
            gpu.retire(move || drop(old));
        }
    }
    let Some(([own_motion, own_glow], _)) = &aa.spread else { return };
    let offset = jitter::offset();
    let bits = |v: [u32; 2]| v.map(f32::from_bits);
    let ([a, b], [c, d], [e, f]) = (bits(size), bits(part), offset);
    let numbers = [a, b, c, d, e, f];
    const DEPTH: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_DEPTH_WRITE;
    const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    const FROM: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;
    const TO: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;
    let done = lists::aside(list, |commands| {
        // SAFETY: live textures of the same size and format in pairs. The game's are readable at this point of its frame, and
        // the own ones are left as they were.
        unsafe {
            commands.ResourceBarrier(&[gpu::transition(&depth, READ, DEPTH)]);
            let deepened = gpu.deepen(commands, DEEPEN, &depth, &copy, &numbers);
            commands.ResourceBarrier(&[gpu::transition(&depth, DEPTH, FROM), gpu::transition(&copy, READ, TO)]);
            commands.CopyResource(&copy, &depth);
            commands.ResourceBarrier(&[gpu::transition(&depth, FROM, READ), gpu::transition(&copy, TO, READ)]);
            deepened?;
            let groups = size.map(|s| s.div_ceil(8));
            gpu.compute(commands, SPREAD, groups, &[&motion, glow.as_ref().unwrap_or(&motion)], &[own_motion, own_glow], &numbers)?;
            for (own, game) in [(own_motion, Some(&motion)), (own_glow, glow.as_ref())] {
                let Some(game) = game else { continue };
                commands.ResourceBarrier(&[gpu::transition(own, WRITE, FROM), gpu::transition(game, READ, TO)]);
                commands.CopyResource(game, own);
                commands.ResourceBarrier(&[gpu::transition(own, FROM, WRITE), gpu::transition(game, TO, READ)]);
            }
        }
        Ok::<_, windows::core::Error>(())
    });
    lists::targets_again(list);
    if let Some(Err(e)) = done {
        resolution::give_up(&text(e));
    }
}

/// The game collects what glows. It uses the same texture for that in every frame.
pub fn see_glow(list: usize) {
    if resolution::wanted() != 1.0 {
        if let (Some(glow), Some(aa)) = (textures::bound(list, 0), lock().as_mut()) {
            aa.glow.set(Some(glow));
        }
    }
}

fn by_fsr(list: usize, format: DXGI_FORMAT) -> bool {
    let mut guard = lock();
    let Some(aa) = guard.as_mut() else { return false };
    let Some([depth, motion]) = aa.sources.take() else { return false };
    let Some(color) = textures::bound(list, 0) else {
        if !TOLD.swap(true, Relaxed) {
            log!("antialiasing: the game's picture wasn't found");
        }
        return false;
    };
    let size = size_of(&color);
    let ready = aa.ready(size);
    if size != size_of(&motion) || !(ready || aa.generates) {
        return false;
    }
    let Some(jitter) = jitter::take() else { return false };
    let time = aa.last.elapsed().as_secs_f32();
    aa.last = Instant::now();
    let [fov, near, far] = camera();
    // The game stores how far the picture moved from the last frame to this one, in parts of its height.
    let part = resolution::part(size);
    let motion_scale = [-(part[0] as f32) * size[1] as f32 / size[0] as f32, -(part[1] as f32)];
    if aa.generates {
        let inputs = Inputs {
            depth: &depth,
            motion: &motion,
            size: part,
            motion_scale,
            jitter: jitter.offset,
            milliseconds: (time * 1000.0).clamp(0.5, 200.0),
            reset: jitter.cut || time > 0.5,
            lens: [fov, near, far],
        };
        lists::aside(list, |commands| screen::prepare(commands, &inputs));
    }
    if !ready {
        return false;
    }
    let (Some(fsr), Ok(api)) = (aa.fsr.as_mut(), ffx::api()) else { return false };
    let resource = |r: &ID3D12Resource, state: u32| {
        // SAFETY: a live texture.
        ffx::resource(r.as_raw(), &unsafe { r.GetDesc() }, state)
    };
    let reset = jitter.cut || fsr.fresh || time > 0.5 || test(3, 0.0) == 8.0;
    let copy = !aa.sharpens;
    let gpu = &mut aa.gpu;
    #[cfg(feature = "rig")]
    if let Some((check, Some(game))) = aa.check.as_mut().filter(|_| part == size) {
        lists::aside(list, |commands| check.run(gpu, commands, [&color, game, &motion], size, jitter.offset));
    }
    let done = lists::aside(list, |commands| {
        let dim = |s: [u32; 2]| ffx::Dim { width: s[0], height: s[1] };
        let mut dispatch = ffx::DispatchUpscale {
            header: ffx::Header::new(ffx::DISPATCH_UPSCALE),
            command_list: commands.as_raw(),
            color: resource(&fsr.clean, ffx::STATE_COMPUTE_READ),
            depth: resource(&depth, ffx::STATE_COMPUTE_READ),
            motion_vectors: resource(&motion, ffx::STATE_COMPUTE_READ),
            exposure: ffx::Resource::default(),
            reactive: ffx::Resource::default(),
            transparency_and_composition: ffx::Resource::default(),
            output: resource(&fsr.result, ffx::STATE_UNORDERED_ACCESS),
            jitter_offset: ffx::Float2 { x: jitter.offset[0], y: jitter.offset[1] },
            motion_vector_scale: ffx::Float2 { x: motion_scale[0], y: motion_scale[1] },
            render_size: dim(part),
            upscale_size: dim(size),
            enable_sharpening: false,
            sharpness: 0.0,
            frame_time_delta: (time * 1000.0).clamp(0.5, 200.0),
            pre_exposure: if fsr.auto { 1.0 } else { 1.0 / test(5, 1.0) },
            reset,
            camera_near: near,
            camera_far: far,
            camera_fov_angle_vertical: fov,
            view_space_to_meters_factor: 1.0,
            flags: u32::from(test(6, 0.0) == 1.0),
        };
        // SAFETY: a complete description with live textures; the list is open.
        unsafe {
            if let Some(made) = fsr.made.take() {
                fsr.emptied = Some(empty::clear(&gpu.device, commands, &made).map_err(text)?);
            }
            if !fsr.fresh {
                commands.ResourceBarrier(&[gpu::transition(&fsr.result, READ, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
            }
            let numbers = [f32::from_bits(part[0]), f32::from_bits(part[1]), BRIGHTEST];
            let groups = [0, 1].map(|i| (part[i] + PAST).min(size[i]).div_ceil(8));
            gpu.compute(commands, CLEAN, groups, &[&color], &[&fsr.clean], &numbers).map_err(text)?;
            commands.ResourceBarrier(&[gpu::transition(&fsr.clean, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, READ)]);
            let code = (api.dispatch)(&mut fsr.context, &mut dispatch.header);
            commands.ResourceBarrier(&[gpu::transition(&fsr.clean, READ, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
            commands.ResourceBarrier(&[gpu::transition(&fsr.result, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, READ)]);
            if std::mem::take(&mut fsr.fresh) {
                fsr.since = gpu::FRAME.load(Relaxed);
            }
            if code != ffx::RETURN_OK {
                return Err(format!("AMD's library failed ({code})"));
            }
        }
        #[cfg(feature = "rig")]
        if test(3, 0.0) == 7.0 {
            static BROKEN: &[u8] = include_bytes!("../shaders/bin/broken.ps.dxil");
            return gpu.cover(commands, BROKEN, format, &[&color], &[0.0]).map_err(text);
        }
        if copy { gpu.cover(commands, FINISH, format, &[&fsr.result], &[0.0]).map_err(text) } else { Ok(()) }
    });
    aa.sharpens = false;
    #[cfg(feature = "rig")]
    if test(3, 0.0) == 7.0 {
        return true;
    }
    match done {
        Some(Ok(())) => {
            aa.done = true;
            true
        }
        other => {
            log!("FSR is switched off: {}", other.and_then(Result::err).unwrap_or_default());
            aa.refused = Some((part, size, METHOD.index()));
            if let Some(old) = aa.fsr.take() {
                aa.gpu.retire(move || end(old));
            }
            false
        }
    }
}

/// The game's sharpening, which puts the picture back to where the rest of the frame goes on with it.
pub fn sharpen(list: usize, format: DXGI_FORMAT) -> bool {
    let check = rays::check();
    let mut guard = lock();
    let Some(aa) = guard.as_mut() else { return false };
    if !std::mem::take(&mut aa.done) {
        return false;
    }
    let Some(fsr) = &aa.fsr else { return false };
    let gpu = &mut aa.gpu;
    // Half of the setting looks as sharp as the game with either version. FSR 3.1 is the sharper one by itself.
    let strength = SHARPNESS.get() * if fsr.three { 0.75 } else { 1.35 };
    let drawn = lists::aside(list, |commands| {
        let shown = check.as_ref().unwrap_or(&fsr.result);
        gpu.cover(commands, FINISH, format, &[shown], &[if check.is_some() { 0.0 } else { strength }])
    });
    aa.sharpens = matches!(drawn, Some(Ok(())));
    aa.sharpens
}

/// The menus are drawn over the finished picture. That goes on as the game does it; computed pictures only have to know what
/// was there before.
pub fn before_menus(list: usize) -> bool {
    if lock().as_ref().is_some_and(|aa| aa.generates) {
        // Without knowing the game's targets they couldn't be set again.
        if let (Some(picture), Some(_)) = (textures::bound(list, 0), lists::target(list)) {
            lists::aside(list, |commands| screen::before_menus(commands, &picture));
            lists::targets_again(list);
            #[cfg(feature = "rig")]
            if test(22, 0.0) == 1.0 {
                lists::aside(list, screen::show_clean);
                return true;
            }
        }
    }
    false
}
