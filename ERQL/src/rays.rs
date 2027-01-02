//! Own ray tracing: light that bounces off surfaces, and what shiny ones show. The game has a scene for rays, which it uses
//! only for shadows. In the middle of the game's frame, where it would start its own rays, compute shaders send others into
//! that scene, with everything that the game made ready for its rays: they run on the game's descriptor heap.
use std::{
    mem::ManuallyDrop,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering::*},
    },
};

use elden_common::log;
use windows::{
    Win32::Graphics::{Direct3D12::*, Dxgi::Common::*},
    core::Interface,
};

use crate::{
    antialiasing, card,
    gpu::{self, Seen},
    lists::{self, COMPUTE},
    motion, resolution,
    settings::{BOUNCED_LIGHT, RAY_SHADOWS, REFLECTIONS, test},
    textures,
};

#[path = "rays/materials.rs"]
mod materials;
#[cfg(feature = "rig")]
#[path = "rays/shots.rs"]
mod shots;
#[path = "rays/solid.rs"]
mod solid;
#[path = "rays/together.rs"]
pub mod together;
#[path = "rays/turns.rs"]
mod turns;
pub use turns::see_camera;

const READ: D3D12_RESOURCE_STATES =
    D3D12_RESOURCE_STATES(D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0);
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const NOTHING: u32 = u32::MAX;

macro_rules! shaders {
    ($($name:ident $file:literal),*) => {
        /// The compute shaders, in the order of their pipelines.
        #[derive(Clone, Copy)]
        #[allow(dead_code)]
        enum Shader { $($name),* }
        static SHADERS: &[&[u8]] = &[$(include_bytes!(concat!("../shaders/bin/rays_", $file, ".cs.dxil"))),*];
        static FILES: &[&str] = &[$(concat!("shaders/rays_", $file, ".cs.dxil")),*];
    };
}
shaders!(
    Things "things", Prepare "prepare", Remember "remember", Ambient "ambient", AmbientRest "ambient_rest", AmbientTime "ambient_time",
    AmbientSmooth "ambient_smooth", Finish "finish", Keep "keep", Room "room", Reflect "reflect", MirrorTime "mirror_time",
    MirrorSmooth "mirror_smooth", Water "water", Shadow "shadow", Study "study", Check "check"
);
macro_rules! lanes {
    ($($file:literal),*) => { &[$((concat!("shaders/rays_", $file, ".cs.dxil"), include_bytes!(concat!("../shaders/bin/rays_", $file, ".cs.lanes.dxil")))),*] };
}
/// The same ones for cards that let the shader choose how many threads work together.
static WITH_LANES: &[(&str, &[u8])] = lanes!("ambient", "ambient_rest", "room", "reflect", "water", "shadow", "study");
static NOISE: &[u8] = include_bytes!("../shaders/rays/noise.bin");
static LIGHT: &[u8] = include_bytes!("../shaders/bin/light.ps.dxil");

/// Records of the game's table that can be known, and one more for everything else.
const RECORDS: u32 = 16384;
const THING: u32 = 64;
/// Cells that remember light.
const CELLS: u32 = 1 << 18;

/// The end of the game's descriptor heap is never used by the game. That is where views of own textures go.
const PLACES: u32 = 512;
const LASTING: u32 = 256;
/// The lasting views of one size of the scene. The card may still be reading those of the size before, so each new size
/// gets the next places.
const SET: u32 = 48;
const SETS: u32 = LASTING / SET;
/// Frames between two attempts to make the textures when one failed.
const WAIT: u64 = 120;
const FRAMES: u32 = 16;
const PER_FRAME: u32 = 16;

static OWN_START: AtomicUsize = AtomicUsize::new(usize::MAX);
static OWN_END: AtomicUsize = AtomicUsize::new(0);
static LOST: AtomicBool = AtomicBool::new(false);

/// The frame that is being recorded. Several threads do that at once: the light of the surroundings may well come before the
/// rays, although the card gets to it later.
fn now() -> u32 {
    gpu::FRAME.load(Relaxed) as u32
}

/// The game writes a view to this place.
#[inline]
pub fn written(place: usize) {
    if place >= OWN_START.load(Relaxed) && place < OWN_END.load(Relaxed) && !LOST.swap(true, Relaxed) {
        log!("rays: the game needs its whole descriptor heap, own rays are switched off");
    }
}

/// As in common.hlsli.
#[repr(C)]
#[derive(Clone, Copy)]
struct Own {
    scene: u32,
    rays: u32,
    level: u32,
    around: u32,
    mirror: u32,
    normal: u32,
    depth: u32,
    material: u32,
    color: u32,
    moved: u32,
    shadow: u32,
    old_picture: u32,
    guide: u32,
    old_guide: u32,
    motion: u32,
    noise: u32,
    memory: u32,
    memory_size: u32,
    count: u32,
    heap_start: u32,
    size: [u32; 2],
    heap_step: u32,
    old_valid: f32,
    near_reach: f32,
    far_reach: f32,
    pixel_size: f32,
    records: u32,
    /// How much of the game's textures the scene takes up.
    share: [f32; 2],
}

/// An own texture with its two views.
struct Texture {
    resource: ID3D12Resource,
    srv: u32,
    uav: u32,
    writing: std::cell::Cell<bool>,
}

struct Targets {
    size: [u32; 2],
    guide: [Texture; 2],
    motion: Texture,
    ambient: [Texture; 3],
    history: [Texture; 2],
    age: [Texture; 2],
    light: Texture,
    mirror: [Texture; 2],
    mirror_history: [Texture; 2],
    mirror_age: [Texture; 2],
    /// By turns, as the next frame may be reading the last one while this one is being recorded.
    around: [Texture; 2],
    water: Texture,
    debug: Texture,
    /// The rays that the first pass for the bounced light leaves to the second. Before them how many groups of threads that takes.
    rest: ID3D12Resource,
    rest_srv: u32,
    rest_uav: u32,
}

/// As many groups of threads as there are rays left.
const REST: [u32; 2] = [0, 0];

/// One shader with its numbers, how many groups of threads, and the textures that it reads and writes.
#[derive(Clone, Copy)]
struct Step<'a> {
    shader: Shader,
    numbers: &'a [u32],
    size: [u32; 2],
    read: &'a [&'a Texture],
    write: &'a [&'a Texture],
}

struct Rays {
    device: ID3D12Device,
    root: ID3D12RootSignature,
    signature: ID3D12CommandSignature,
    pipelines: Vec<ID3D12PipelineState>,
    constants: ID3D12Resource,
    constants_at: *mut u8,
    things: ID3D12Resource,
    memory: ID3D12Resource,
    noise: ID3D12Resource,
    noise_from: Option<ID3D12Resource>,
    /// The game's heap: which, first own place, bytes per place.
    heap: usize,
    /// Where the card sees its first place.
    heap_start: u64,
    first: u32,
    step: u32,
    set: u32,
    lasting: u32,
    noise_srv: u32,
    memory_uav: u32,
    targets: Option<Targets>,
    /// Those of other sizes, and when they were used last.
    old: Vec<(u64, Targets)>,
    /// The frames that last had rays, mirrored water, new sizes.
    done: u32,
    /// The last frame in which they found light too.
    lit: u32,
    watered: u32,
    resized: u32,
    /// The set of views was turned to, but making what it shows failed: no list has used it.
    unused: bool,
    /// The frame before which no new attempt is made.
    wait: u64,
    /// Which frame's light of the surroundings is in each of the textures for that.
    kept: [u32; 2],
    has_noise: bool,
    draws: Option<Draws>,
}

// SAFETY: used behind the lock.
unsafe impl Send for Rays {}

/// For drawing into the game's textures.
struct Draws {
    root: ID3D12RootSignature,
    light: ID3D12PipelineState,
    targets: ID3D12DescriptorHeap,
    views: ID3D12DescriptorHeap,
    next: u32,
}

static RAYS: Mutex<Option<Rays>> = Mutex::new(None);
/// What the game's passes read: the copy of the depth, the sun's shadow map.
static DEPTH: Seen = Seen::new();
static SHADOW: Seen = Seen::new();
/// Half as wide and high, with the water in it.
static MIRROR_DEPTH: Seen = Seen::new();
/// Whether the water's shaders leave their normals now.
static FOR_WATER: AtomicBool = AtomicBool::new(false);
/// Whether the game has asked for rays since its last light of the surroundings.
static ASKED: AtomicBool = AtomicBool::new(false);
/// Whether the game has rays, which its graphics settings decide.
static TRACED: AtomicBool = AtomicBool::new(false);
/// Whether the rays of this frame found no shadows of the sun, because nobody wanted them.
static NO_SHADOWS: AtomicBool = AtomicBool::new(false);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn follow() {
    materials::follow();
    turns::follow();
    solid::follow();
    together::follow();
}

fn buffer(device: &ID3D12Device, size: u64, kind: D3D12_HEAP_TYPE, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES) -> windows::core::Result<ID3D12Resource> {
    let mut out = None;
    // SAFETY: a complete description.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: flags,
                ..Default::default()
            },
            state,
            None,
            &mut out,
        )?;
    }
    out.ok_or_else(windows::core::Error::empty)
}

/// Views of a buffer without a form, from its beginning on.
fn raw(bytes: u32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV { NumElements: bytes / 4, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() },
        },
    }
}

fn raw_for_writing(bytes: u32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV { NumElements: bytes / 4, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() },
        },
    }
}

/// A view of the largest size of a texture.
fn flat(format: DXGI_FORMAT) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
    }
}

fn upload(device: &ID3D12Device, bytes: &[u8]) -> windows::core::Result<ID3D12Resource> {
    let made = buffer(device, bytes.len() as u64, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ)?;
    let mut at = std::ptr::null_mut();
    // SAFETY: the buffer is as large as the bytes.
    unsafe {
        made.Map(0, None, Some(&mut at))?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.cast(), bytes.len());
        made.Unmap(0, None);
    }
    Ok(made)
}

/// The game's copy of the depth is about to be made smaller.
pub fn see_depth(list: usize) {
    #[cfg(feature = "rig")]
    crate::order::note("record: half depth");
    if let Some(depth) = textures::bound(list, 1) {
        // Later in the same list the half one is made smaller again.
        // SAFETY: a live texture.
        let size = |t: &ID3D12Resource| unsafe { t.GetDesc() }.Width;
        let surfaces = motion::surfaces();
        if surfaces[0].as_ref().is_some_and(|s| size(s) == size(&depth)) {
            DEPTH.set(Some(depth));
        }
    }
}

/// The game is about to look up the sun's shadows.
pub fn see_shadow(list: usize) {
    #[cfg(feature = "rig")]
    crate::order::note("record: sun shadow");
    if let Some(map) = textures::bound(list, 32) {
        SHADOW.set(Some(map));
    }
}

/// The game is about to take over the half depth for its reflections.
pub fn see_mirror_depth(list: usize) {
    #[cfg(feature = "rig")]
    crate::order::note("record: mirror depth");
    let depth = textures::bound(list, 1);
    // Here, before the first water of the frame, is decided how all of it is drawn.
    FOR_WATER.store(depth.is_some() && REFLECTIONS.on() && lock(&RAYS).as_ref().is_some_and(|r| r.lights()), Relaxed);
    MIRROR_DEPTH.set(depth);
}

#[inline]
pub fn for_water() -> bool {
    FOR_WATER.load(Relaxed)
}

/// Whether own rays take the place of the game's, if it has any.
pub fn wanted() -> bool {
    !LOST.load(Relaxed) && (light_wanted() || RAY_SHADOWS.on())
}

/// Whether own rays find light, not only shadows.
pub fn light_wanted() -> bool {
    !LOST.load(Relaxed) && (BOUNCED_LIGHT.on() || REFLECTIONS.on() || test(0, 0.0) > 0.0)
}

#[cfg(feature = "rig")]
static TOLD_FRAME: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Every frame, also before there is a world: whether the game is going to have rays. Own ones need to know the surfaces of its
/// models, which these keep only if that is known when they are loaded.
pub fn expect(traced: bool) {
    TRACED.store(traced, Relaxed);
    materials::give(traced && wanted(), light_wanted());
}

/// Whether own rays look into the shadow maps of the sun, also where the camera doesn't.
pub fn need_shadow_maps() -> bool {
    wanted() && TRACED.load(Relaxed)
}

/// Called instead of the game's own rays. True if those aren't needed.
pub fn replaced(list: usize, desc: &D3D12_DISPATCH_RAYS_DESC) -> bool {
    ASKED.store(true, Relaxed);
    TRACED.store(true, Relaxed);
    #[cfg(feature = "rig")]
    crate::order::note("record: rays");
    materials::give(wanted(), light_wanted());
    #[cfg(feature = "rig")]
    if crate::jitter::frame() != TOLD_FRAME.swap(crate::jitter::frame(), Relaxed) {
        materials::tell();
        if crate::jitter::frame() % 600 == 0 {
            turns::tell();
        }
    }
    if !wanted() {
        NO_SHADOWS.store(false, Relaxed);
        return false;
    }
    let mut guard = lock(&RAYS);
    if guard.is_none() {
        let made = antialiasing::device().ok_or_else(|| "there is no device".to_owned()).and_then(|d| match card::of(&d).lacks_for_rays() {
            Some(what) => Err(format!("this graphics card or its driver doesn't have {what}")),
            None => Rays::new(&d).map_err(gpu::text),
        });
        match made {
            Ok(rays) => *guard = Some(rays),
            Err(e) => {
                log!("own rays aren't possible: {e}");
                LOST.store(true, Relaxed);
            }
        }
    }
    let Some(rays) = guard.as_mut() else { return false };
    if rays.done != now() {
        #[cfg(feature = "rig")]
        {
            shots::next_frame();
            // What the game's smoothing made of those of the frame before.
            rays.shot_again(list, desc);
        }
        if let Err(e) = rays.frame(list, desc) {
            static TOLD: AtomicBool = AtomicBool::new(false);
            if !TOLD.swap(true, Relaxed) {
                log!("rays: {e}");
            }
        }
    }
    // The game's rays only find shadows. Own ones do that in less time.
    let done = test(13, 0.0) != 1.0 && rays.done == now() && rays.shadows(list, desc).is_some();
    NO_SHADOWS.store(done && !RAY_SHADOWS.on(), Relaxed);
    done
}

/// Whether own rays draw the shadows of the sun near the camera, if the game has any rays.
pub fn draw_shadows() -> bool {
    wanted() && RAY_SHADOWS.on()
}

/// Whether the usual shadows of the sun stay as they are.
pub fn without_shadows() -> bool {
    NO_SHADOWS.load(Relaxed)
}

impl Rays {
    fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        // SAFETY: complete descriptions; the shaders bring their root signature.
        unsafe {
            let root: ID3D12RootSignature = device.CreateRootSignature(0, SHADERS[0])?;
            let mut pipelines = Vec::new();
            let lanes = card::of(device).thirty_two();
            for (shader, file) in SHADERS.iter().zip(FILES) {
                let shader = WITH_LANES.iter().find(|(name, _)| lanes && name == file).map_or(*shader, |(_, code)| *code);
                pipelines.push(device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: shader.as_ptr().cast(), BytecodeLength: shader.len() },
                    ..Default::default()
                })?);
            }
            let constants = buffer(device, u64::from(FRAMES) * 256, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ)?;
            let mut constants_at = std::ptr::null_mut();
            constants.Map(0, None, Some(&mut constants_at))?;
            let own = |size: u32| buffer(device, u64::from(size), D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
            let mut noise = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: 64,
                    Height: 64,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: DXGI_FORMAT_R16G16B16A16_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut noise,
            )?;
            let mut signature = None;
            let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ..Default::default() };
            device.CreateCommandSignature(
                &D3D12_COMMAND_SIGNATURE_DESC { ByteStride: 12, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0 },
                None,
                &mut signature,
            )?;
            Ok(Self {
                device: device.clone(),
                root,
                signature: signature.ok_or_else(windows::core::Error::empty)?,
                pipelines,
                constants,
                constants_at: constants_at.cast(),
                things: own((RECORDS + 1) * THING)?,
                memory: own(CELLS * 16 + 16)?,
                noise: noise.ok_or_else(windows::core::Error::empty)?,
                noise_from: Some(upload(device, NOISE)?),
                heap: 0,
                heap_start: 0,
                first: 0,
                step: 0,
                set: 0,
                lasting: 0,
                noise_srv: 0,
                memory_uav: 0,
                targets: None,
                old: Vec::new(),
                done: 0,
                lit: 0,
                watered: 0,
                resized: 0,
                unused: false,
                wait: 0,
                kept: [0; 2],
                has_noise: false,
                draws: None,
            })
        }
    }

    /// Whether there are rays in this frame, as far as one can know, or in the one before.
    fn goes_on(&self) -> bool {
        self.targets.is_some() && now().wrapping_sub(self.done) <= 1
    }

    /// The same for rays that find light.
    fn lights(&self) -> bool {
        self.goes_on() && now().wrapping_sub(self.lit) <= 1
    }

    fn place(&self, heap: &ID3D12DescriptorHeap, index: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        // SAFETY: a plain call.
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr + (index * self.step) as usize }
    }

    fn texture(&mut self, heap: &ID3D12DescriptorHeap, size: [u32; 2], format: DXGI_FORMAT) -> Result<Texture, String> {
        let mut out = None;
        // SAFETY: complete descriptions and own places in the heap.
        unsafe {
            self.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: size[0] as u64,
                        Height: size[1],
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: format,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                        ..Default::default()
                    },
                    WRITE,
                    None,
                    &mut out,
                )
                .map_err(gpu::text)?;
            let resource: ID3D12Resource = out.ok_or("no texture")?;
            let (srv, uav) = (self.lasting()?, self.lasting()?);
            self.device.CreateShaderResourceView(&resource, None, self.place(heap, srv));
            self.device.CreateUnorderedAccessView(&resource, None, None, self.place(heap, uav));
            Ok(Texture { resource, srv, uav, writing: true.into() })
        }
    }

    fn lasting(&mut self) -> Result<u32, String> {
        if self.lasting >= SET {
            return Err("no places left for views".into());
        }
        self.lasting += 1;
        Ok(self.first + self.set * SET + self.lasting - 1)
    }

    /// Everything that depends on the game's heap or on the size of the picture.
    fn ready(&mut self, heap: &ID3D12DescriptorHeap, size: [u32; 2]) -> Result<(), String> {
        let same = self.heap == heap.as_raw() as usize;
        if same && self.targets.as_ref().is_some_and(|t| t.size == size) {
            return Ok(());
        }
        let frame = gpu::FRAME.load(Relaxed);
        if frame < self.wait {
            return Err("the textures for the rays couldn't be made a moment ago".into());
        }
        let made = self.make(heap, size);
        // Without video memory every attempt takes time, so the next one waits.
        self.wait = if made.is_err() && self.unused { frame + WAIT } else { 0 };
        #[cfg(feature = "rig")]
        if let Err(e) = &made {
            log!("own rays: not ready ({e}), set {}, unused {}", self.set, self.unused);
        }
        made
    }

    fn make(&mut self, heap: &ID3D12DescriptorHeap, size: [u32; 2]) -> Result<(), String> {
        self.old.retain(|(frame, _)| frame + gpu::BEHIND >= gpu::FRAME.load(Relaxed));
        if self.old.len() as u32 + 2 > SETS {
            return Err("the size of the scene changes too often".into());
        }
        // SAFETY: plain calls, and own places in the heap that the card isn't using.
        unsafe {
            let desc = heap.GetDesc();
            if desc.NumDescriptors < 500_000 {
                return Err("the game's descriptor heap is smaller than expected".into());
            }
            self.step = self.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            self.first = desc.NumDescriptors - PLACES;
            self.heap = heap.as_raw() as usize;
            self.heap_start = heap.GetGPUDescriptorHandleForHeapStart().ptr;
            let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
            OWN_END.store(start + (desc.NumDescriptors * self.step) as usize, Relaxed);
            OWN_START.store(start + (self.first * self.step) as usize, Relaxed);
            // The card may still be using the old ones.
            self.old.extend(self.targets.take().map(|t| (gpu::FRAME.load(Relaxed), t)));
            // A set in which the last attempt failed was never shown to the card: it is taken again. Turning on at every
            // attempt would come back to a set that lists of a few frames ago still use.
            if !self.unused {
                self.set = (self.set + 1) % SETS;
                self.unused = true;
            }
            self.lasting = 0;
            self.resized = now();
            self.kept = [0; 2];
            self.noise_srv = self.lasting()?;
            self.memory_uav = self.lasting()?;
            self.device.CreateShaderResourceView(&self.noise, None, self.place(heap, self.noise_srv));
            let view = raw_for_writing(CELLS * 16 + 16);
            self.device.CreateUnorderedAccessView(&self.memory, None, Some(&view), self.place(heap, self.memory_uav));
        }
        const COLOR: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
        let half = size.map(|s| s.div_ceil(2));
        let (rest_srv, rest_uav) = (self.lasting()?, self.lasting()?);
        let bytes = 16 + 8 * half[0] * half[1];
        let rest = buffer(&self.device, u64::from(bytes), D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON)
            .map_err(gpu::text)?;
        // SAFETY: a live buffer, views that end with it, and own places in the heap.
        unsafe {
            self.device.CreateShaderResourceView(&rest, Some(&raw(bytes)), self.place(heap, rest_srv));
            self.device.CreateUnorderedAccessView(&rest, None, Some(&raw_for_writing(bytes)), self.place(heap, rest_uav));
        }
        #[cfg(feature = "rig")]
        if test(21, 0.0) == 1.0 {
            return Err("a failure for the test".into());
        }
        let mut some = |size, format| self.texture(heap, size, format);
        let targets = Targets {
            size,
            guide: [some(size, DXGI_FORMAT_R32G32_UINT)?, some(size, DXGI_FORMAT_R32G32_UINT)?],
            motion: some(size, COLOR)?,
            ambient: [some(half, COLOR)?, some(half, COLOR)?, some(half, COLOR)?],
            history: [some(half, COLOR)?, some(half, COLOR)?],
            age: [some(half, DXGI_FORMAT_R16G16_FLOAT)?, some(half, DXGI_FORMAT_R16G16_FLOAT)?],
            light: some(size, COLOR)?,
            mirror: [some(size, COLOR)?, some(size, COLOR)?],
            mirror_history: [some(size, COLOR)?, some(size, COLOR)?],
            mirror_age: [some(size, DXGI_FORMAT_R8_UNORM)?, some(size, DXGI_FORMAT_R8_UNORM)?],
            around: [some(half, DXGI_FORMAT_R11G11B10_FLOAT)?, some(half, DXGI_FORMAT_R11G11B10_FLOAT)?],
            water: some(size.map(|s| s / 2), COLOR)?,
            debug: some(size, COLOR)?,
            rest,
            rest_srv,
            rest_uav,
        };
        self.targets = Some(targets);
        self.unused = false;
        log!("own rays at {}x{}", size[0], size[1]);
        Ok(())
    }

    /// Everything for one frame of the game.
    fn frame(&mut self, list: usize, desc: &D3D12_DISPATCH_RAYS_DESC) -> Result<(), String> {
        let heap = lists::heap(list, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV).ok_or("the game has no heap set")?;
        let surfaces = motion::surfaces();
        let [Some(normal), Some(material), Some(color), ..] = &surfaces else { return Err("the game's surfaces weren't found".into()) };
        let depth = DEPTH.get().ok_or("the game's depth wasn't found")?;
        // SAFETY: live textures and the state of the list that this thread records.
        let (whole, constants, tables) = unsafe {
            let d = depth.GetDesc();
            let state = &*lists::state(list);
            let side = &state.sides[COMPUTE];
            (
                [d.Width as u32, d.Height],
                side.value(0).ok_or("the game's constants aren't set")?,
                side.value(1).ok_or("the game's scene isn't set")?,
            )
        };
        // The scene may be smaller than the textures it is in. Own ones are as large as the scene.
        let size = resolution::part(whole);
        self.ready(&heap, size)?;
        self.old.retain(|(frame, _)| frame + gpu::BEHIND >= gpu::FRAME.load(Relaxed));
        #[cfg(feature = "rig")]
        self.reload();
        let records = (desc.HitGroupTable.SizeInBytes / desc.HitGroupTable.StrideInBytes.max(1)).min(u64::from(RECORDS)) as u32;
        // Own places begin behind all of the game's. Anything else isn't in this heap, and a shader must not read from there.
        let of = |address: u64| {
            let place = address.checked_sub(self.heap_start)? / u64::from(self.step);
            (place < u64::from(self.first)).then_some(place as u32)
        };
        #[cfg(feature = "rig")]
        crate::rules::rays(list, desc.HitGroupTable.StartAddress, desc.HitGroupTable.StrideInBytes, records, tables);
        let (constants, tables) = of(constants).zip(of(tables)).ok_or("the game's tables aren't in its heap")?;

        // Views of the game's textures for this frame.
        let slot = now() % FRAMES;
        // Without light nothing is kept from frame to frame, so it starts anew when it is switched on.
        let continued = self.lights() && self.resized != now();
        let picture = antialiasing::picture().filter(|_| continued);
        let shadow = SHADOW.get();
        let moved = motion::target(whole);
        let mut next = self.first + LASTING + slot * PER_FRAME;
        #[cfg(feature = "rig")]
        let mut read = Vec::new();
        let mut view = |texture: Option<&ID3D12Resource>, format: DXGI_FORMAT| {
            let Some(texture) = texture else { return NOTHING };
            #[cfg(feature = "rig")]
            read.push(texture.clone());
            let place = next;
            next += 1;
            // SAFETY: a live texture and an own place that no frame on the card still uses.
            unsafe { self.device.CreateShaderResourceView(texture, Some(&flat(format)), self.place(&heap, place)) };
            place
        };
        let t = self.targets.as_ref().ok_or("no textures")?;
        let (new, old) = ((now() & 1) as usize, (now() & 1 ^ 1) as usize);
        let around = (self.kept[old] == now().wrapping_sub(1)).then_some(&t.around[old]);
        let [fov, _, _] = antialiasing::camera();
        let own = Own {
            scene: constants + 1,
            rays: constants,
            level: tables,
            around: around.map_or(NOTHING, |a| a.srv),
            mirror: tables + 2,
            normal: view(Some(normal), DXGI_FORMAT_R10G10B10A2_UNORM),
            depth: view(Some(&depth), DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS),
            material: view(Some(material), DXGI_FORMAT_R8G8B8A8_UNORM),
            color: view(Some(color), DXGI_FORMAT_R8G8B8A8_UNORM_SRGB),
            moved: view(moved.as_ref(), DXGI_FORMAT_R16G16B16A16_FLOAT),
            shadow: view(shadow.as_ref(), DXGI_FORMAT_R16_UNORM),
            old_picture: view(picture.as_ref(), DXGI_FORMAT_R16G16B16A16_FLOAT),
            guide: t.guide[new].srv,
            old_guide: t.guide[old].srv,
            motion: t.motion.srv,
            noise: self.noise_srv,
            memory: self.memory_uav,
            memory_size: CELLS,
            count: now(),
            heap_start: self.heap_start as u32,
            size,
            heap_step: self.step,
            old_valid: if continued { 1.0 } else { 0.0 },
            near_reach: test(8, 4.0),
            far_reach: test(9, 30.0),
            pixel_size: 2.0 * (fov * 0.5).tan() / size[1] as f32,
            records,
            share: [size[0] as f32 / whole[0] as f32, size[1] as f32 / whole[1] as f32],
        };
        // The one with the motion becomes readable only in `run`.
        #[cfg(feature = "rig")]
        read.retain(|thing| moved.as_ref() != Some(thing));
        #[cfg(feature = "rig")]
        crate::rules::needs_at(list, &read.iter().collect::<Vec<_>>(), D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
        // SAFETY: the buffer has room for this many frames.
        unsafe { self.constants_at.add((slot * 256) as usize).cast::<Own>().write(own) };
        let contact = if [desc.Width, desc.Height] == size { NOTHING } else { self.output(list, &heap).unwrap_or(NOTHING) };
        // The menu may change these at any time.
        let light = light_wanted();
        lists::aside(list, |commands| self.run(commands, desc, moved.as_ref(), slot, records, t, new, old, contact, around, light));
        self.has_noise = true;
        self.done = now();
        if light {
            self.lit = now();
        }
        Ok(())
    }

    /// For the test rig: takes the shaders from files beside the mod, so that they can be changed while the game runs.
    #[cfg(feature = "rig")]
    fn reload(&mut self) {
        static LOADED: AtomicUsize = AtomicUsize::new(0);
        let wanted = test(15, 0.0) as usize;
        if LOADED.swap(wanted, Relaxed) == wanted {
            return;
        }
        for (i, file) in FILES.iter().enumerate() {
            let Ok(code) = std::fs::read(elden_common::module::own_path().with_file_name(file)) else { continue };
            // SAFETY: complete code of a shader with the same root signature.
            let made = unsafe {
                self.device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&self.root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })
            };
            match made {
                // The card may still use the old one.
                Ok(new) => std::mem::forget(std::mem::replace(&mut self.pipelines[i], new)),
                Err(e) => log!("{file}: {e}"),
            }
        }
        log!("rays: shaders loaded again");
    }

    /// Runs one of the compute shaders, whose root signature is set already.
    fn dispatch(&self, list: &ID3D12GraphicsCommandList, shader: Shader, numbers: &[u32], size: [u32; 2], read: &[&Texture], write: &[&Texture]) {
        self.together(list, &[Step { shader, numbers, size, read, write }], Vec::new());
    }

    /// Runs shaders at the same time that don't need anything from each other, after some barriers.
    fn together(&self, list: &ID3D12GraphicsCommandList, steps: &[Step], mut barriers: Vec<D3D12_RESOURCE_BARRIER>) {
        for t in steps.iter().flat_map(|s| s.read) {
            if t.writing.replace(false) {
                barriers.push(gpu::transition(&t.resource, WRITE, READ));
            }
        }
        for t in steps.iter().flat_map(|s| s.write) {
            if !t.writing.replace(true) {
                barriers.push(gpu::transition(&t.resource, READ, WRITE));
            }
        }
        // SAFETY: an open list, and textures in the states that are written down for them.
        unsafe {
            if !barriers.is_empty() {
                list.ResourceBarrier(&barriers);
            }
            for step in steps {
                #[cfg(feature = "rig")]
                if test(19, 0.0) == 2.0 {
                    list.ResourceBarrier(&[together::everything()]);
                }
                list.SetPipelineState(&self.pipelines[step.shader as usize]);
                if !step.numbers.is_empty() {
                    list.SetComputeRoot32BitConstants(0, step.numbers.len() as u32, step.numbers.as_ptr().cast(), 0);
                }
                if let Some(t) = self.targets.as_ref().filter(|_| step.size == REST) {
                    list.ExecuteIndirect(&self.signature, 1, &t.rest, 0, None, 0);
                } else {
                    list.Dispatch(step.size[0], step.size[1], 1);
                }
            }
        }
    }

    /// The place in the heap of the texture that the game's own rays are about to write to.
    fn output(&self, list: usize, heap: &ID3D12DescriptorHeap) -> Option<u32> {
        // SAFETY: the state of the list that this thread records, and plain calls.
        let (table, start, places) = unsafe {
            ((*lists::state(list)).sides[COMPUTE].value(2)?, heap.GetGPUDescriptorHandleForHeapStart().ptr, heap.GetDesc().NumDescriptors)
        };
        let place = table.checked_sub(start)? / u64::from(self.step);
        (place < u64::from(places)).then_some(place as u32)
    }

    /// For tests: keeps what is in one of the game's textures for shadows, `output` in the heap.
    ///
    /// # Safety
    /// An open list with the game's heap and the own root signature, constants and table. The texture is ready for writing.
    #[cfg(feature = "rig")]
    unsafe fn shot(&self, list: &ID3D12GraphicsCommandList, output: u32, sun: bool, name: &'static str) {
        let Some(t) = self.targets.as_ref().filter(|_| shots::wanted()) else { return };
        // SAFETY: as the caller says.
        unsafe {
            list.ResourceBarrier(&[together::everything()]);
            self.dispatch(list, Shader::Check, &[200, t.debug.uav, output, NOTHING], t.size.map(|s| s.div_ceil(8)), &[], &[&t.debug]);
            let size = if sun { t.size } else { t.size.map(|s| s.div_ceil(2)) };
            shots::take(&self.device, list, &t.debug.resource, size, name);
            list.ResourceBarrier(&[together::everything()]);
            t.debug.writing.set(false);
            list.ResourceBarrier(&[gpu::transition(&t.debug.resource, WRITE, READ)]);
        }
    }

    /// The same outside of the own passes. Nothing happens if the heap or the size has just changed.
    #[cfg(feature = "rig")]
    fn shot_again(&self, list: usize, desc: &D3D12_DISPATCH_RAYS_DESC) -> Option<()> {
        let targets = self.targets.as_ref().filter(|_| shots::wanted())?;
        let heap = lists::heap(list, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV).filter(|h| h.as_raw() as usize == self.heap)?;
        let output = self.output(list, &heap)?;
        let sun = [desc.Width, desc.Height] == targets.size;
        let name = match (self.done == now(), sun) {
            (false, false) => "smooth",
            (true, false) => "close",
            (_, true) => return None,
        };
        lists::aside(list, |commands| {
            // SAFETY: the list is open, with the game's heap; the texture is ready for writing, as for the game's rays.
            unsafe {
                commands.SetComputeRootSignature(&self.root);
                commands.SetComputeRootDescriptorTable(4, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.heap_start });
                commands.SetComputeRootConstantBufferView(1, self.constants.GetGPUVirtualAddress() + u64::from(now() % FRAMES * 256));
                self.shot(commands, output, false, name);
            }
        })
    }

    /// The shadows that the game's own rays would find, in the texture that these would write to.
    fn shadows(&self, list: usize, desc: &D3D12_DISPATCH_RAYS_DESC) -> Option<()> {
        let targets = self.targets.as_ref()?;
        let heap = lists::heap(list, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV).filter(|h| h.as_raw() as usize == self.heap)?;
        let output = self.output(list, &heap)?;
        let sun = [desc.Width, desc.Height] == targets.size;
        #[cfg(feature = "rig")]
        {
            static SEEN: Mutex<Vec<[u32; 4]>> = Mutex::new(Vec::new());
            let sizes = [desc.Width, desc.Height, targets.size[0], targets.size[1]];
            let mut seen = lock(&SEEN);
            if !seen.contains(&sizes) {
                seen.push(sizes);
                log!("rays: the game's own {}x{}, scene {}x{}", sizes[0], sizes[1], sizes[2], sizes[3]);
            }
        }
        if !sun && [desc.Width, desc.Height] != targets.size.map(|s| s / 2) {
            return None;
        }
        if !sun && BOUNCED_LIGHT.on() {
            // The rays for the bounced light have told already.
            #[cfg(feature = "rig")]
            self.shot_again(list, desc);
            return Some(());
        }
        let slot = now() % FRAMES;
        lists::aside(list, |commands| {
            // SAFETY: the list is open, with the game's heap; the texture is ready for writing, as for the game's rays.
            unsafe {
                commands.SetComputeRootSignature(&self.root);
                commands.SetComputeRootDescriptorTable(4, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.heap_start });
                commands.SetComputeRootConstantBufferView(1, self.constants.GetGPUVirtualAddress() + u64::from(slot * 256));
                let ready = |before, after| commands.ResourceBarrier(&[gpu::transition(&self.things, before, after)]);
                ready(D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
                commands.SetComputeRootShaderResourceView(2, self.things.GetGPUVirtualAddress());
                let reach: f32 = if sun { 1000.0 } else { 3.0 };
                let kind = if !sun { 1 } else if RAY_SHADOWS.on() { 0 } else { 2 };
                let numbers = [output, kind, if sun { 2 } else { 3 }, 0, reach.to_bits(), test(14, 0.005).to_bits()];
                let size = targets.size.map(|s| if sun { s.div_ceil(8) } else { s.div_ceil(16) });
                self.dispatch(commands, Shader::Shadow, &numbers, size, &[&targets.guide[(slot & 1) as usize]], &[]);
                #[cfg(feature = "rig")]
                self.shot(commands, output, sun, if sun { "sun" } else { "close" });
                ready(D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COMMON);
            }
        })
    }

    /// Keeps the game's light of the surroundings for the next frame.
    fn keep(&self, list: usize, rough: &ID3D12Resource) -> Option<()> {
        let targets = self.targets.as_ref()?;
        let around = &targets.around[(now() & 1) as usize];
        let heap = lists::heap(list, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV).filter(|h| h.as_raw() as usize == self.heap)?;
        let slot = now() % FRAMES;
        let place = self.first + LASTING + slot * PER_FRAME + PER_FRAME - 1;
        // SAFETY: a live texture and an own place; the list is open, with the game's heap.
        unsafe {
            self.device.CreateShaderResourceView(rough, None, self.place(&heap, place));
            lists::aside(list, |commands| {
                commands.SetComputeRootSignature(&self.root);
                commands.SetComputeRootDescriptorTable(4, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.heap_start });
                commands.SetComputeRootConstantBufferView(1, self.constants.GetGPUVirtualAddress() + u64::from(slot * 256));
                self.dispatch(commands, Shader::Keep, &[place, around.uav], targets.size.map(|s| s.div_ceil(16)), &[], &[around]);
                around.writing.set(false);
                commands.ResourceBarrier(&[gpu::transition(&around.resource, WRITE, READ)]);
            });
        }
        Some(())
    }

    /// Replaces the normals in the game's texture for reflections with what they mirror.
    fn mirror_water(&self, list: usize, mirror: &ID3D12Resource, depth: &ID3D12Resource) -> Option<()> {
        let out = &self.targets.as_ref()?.water;
        let heap = lists::heap(list, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV).filter(|h| h.as_raw() as usize == self.heap)?;
        let slot = now() % FRAMES;
        let place = self.first + LASTING + slot * PER_FRAME + PER_FRAME - 3;
        // SAFETY: live textures of the same size and format, in the states that the next draw of the game expects; own places in
        // the heap, which is set on the open list.
        unsafe {
            let (from, to) = (out.resource.GetDesc(), mirror.GetDesc());
            let half = resolution::part([to.Width as u32 * 2, to.Height * 2]).map(|s| s / 2);
            if [from.Width as u32, from.Height] != half || from.Format != to.Format {
                return None;
            }
            for (i, (texture, format)) in [(mirror, from.Format), (depth, DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS)].into_iter().enumerate() {
                self.device.CreateShaderResourceView(texture, Some(&flat(format)), self.place(&heap, place + i as u32));
            }
            // Only the largest size: the game is about to draw into the next one.
            let largest = |before, after| {
                let mut barrier = gpu::transition(mirror, before, after);
                (*barrier.Anonymous.Transition).Subresource = 0;
                barrier
            };
            lists::aside(list, |commands| {
                commands.SetComputeRootSignature(&self.root);
                commands.SetComputeRootDescriptorTable(4, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.heap_start });
                commands.SetComputeRootConstantBufferView(1, self.constants.GetGPUVirtualAddress() + u64::from(slot * 256));
                commands.SetComputeRootShaderResourceView(2, self.things.GetGPUVirtualAddress());
                let size = [(from.Width as u32).div_ceil(8), from.Height.div_ceil(8)];
                self.dispatch(commands, Shader::Water, &[place, place + 1, out.uav], size, &[], &[out]);
                const COPY: [D3D12_RESOURCE_STATES; 2] = [D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST];
                commands.ResourceBarrier(&[gpu::transition(&out.resource, WRITE, COPY[0]), largest(READ, COPY[1])]);
                let part = |texture: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                commands.CopyTextureRegion(&part(mirror), 0, 0, 0, &part(&out.resource), None);
                commands.ResourceBarrier(&[gpu::transition(&out.resource, COPY[0], WRITE), largest(COPY[1], READ)]);
            });
        }
        Some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        list: &ID3D12GraphicsCommandList,
        desc: &D3D12_DISPATCH_RAYS_DESC,
        moved: Option<&ID3D12Resource>,
        slot: u32,
        records: u32,
        t: &Targets,
        new: usize,
        old: usize,
        contact: u32,
        around: Option<&Texture>,
        light: bool,
    ) {
        const ANY: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        let (bounced, mirrored) = (light && BOUNCED_LIGHT.on(), light && REFLECTIONS.on());
        // SAFETY: the game's list, open; everything that is set is alive until the card is done with it.
        unsafe {
            let memory_barrier = |buffer: &ID3D12Resource| D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::transmute_copy(buffer) }),
                },
            };
            if !self.has_noise {
                self.fill_noise(list);
            }
            if let Some(moved) = moved {
                list.ResourceBarrier(&[gpu::transition(moved, D3D12_RESOURCE_STATE_RENDER_TARGET, ANY)]);
            }
            list.SetComputeRootSignature(&self.root);
            list.SetComputeRootDescriptorTable(4, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.heap_start });
            list.SetComputeRootConstantBufferView(1, self.constants.GetGPUVirtualAddress() + u64::from(slot * 256));
            // Those in one group run at the same time. The card has to finish a group before it begins the next.
            let group = |barriers: Vec<D3D12_RESOURCE_BARRIER>, steps: &[Step]| self.together(list, steps, barriers);
            let full = t.size.map(|s| s.div_ceil(8));
            let half = t.size.map(|s| s.div_ceil(16));
            let kept: &[&Texture] = around.as_slice();
            // Which pixel of each 2 x 2 gets a ray: another one in each frame.
            const ORDER: [[u32; 2]; 4] = [[0, 0], [1, 1], [1, 0], [0, 1]];
            let [now, before] = [ORDER[(now() & 3) as usize], ORDER[(now().wrapping_add(3) & 3) as usize]];

            // Buffers go back to the common state after every use by themselves, and into the one that is needed.
            list.SetComputeRootShaderResourceView(2, desc.HitGroupTable.StartAddress);
            list.SetComputeRootUnorderedAccessView(3, self.things.GetGPUVirtualAddress());
            group(vec![gpu::transition(&self.things, D3D12_RESOURCE_STATE_COMMON, WRITE)], &[
                Step {
                    shader: Shader::Things,
                    numbers: &[records, desc.HitGroupTable.StrideInBytes as u32],
                    size: [(records + 1).div_ceil(64), 1],
                    read: &[],
                    write: &[],
                },
                Step {
                    shader: Shader::Prepare,
                    numbers: &[t.guide[new].uav, t.motion.uav],
                    size: full,
                    read: &[],
                    write: &[&t.guide[new], &t.motion],
                },
            ]);
            list.SetComputeRootShaderResourceView(2, self.things.GetGPUVirtualAddress());
            let remember = Step {
                shader: Shader::Remember,
                numbers: &[],
                size: t.size.map(|s| s.div_ceil(32)),
                read: &[&t.guide[new], &t.motion, &t.guide[old]],
                write: &[],
            };
            let room = Step { shader: Shader::Room, numbers: &[t.rest_uav], size: [1, 1], read: &[], write: &[] };
            let steps = [remember, room];
            let count = if bounced { 2 } else { usize::from(light) };
            group(vec![gpu::transition(&self.things, WRITE, ANY)], &steps[..count]);

            // The rays themselves.
            let every = if self.lights() { 8 } else { 1 };
            // A place that is made of that many rays gets one only in every second frame.
            let enough = test(18, 12.0) as u32;
            // What is close to a surface is told only after it was put together with that of earlier frames.
            let [early, late] = if test(21, 1.0) == 1.0 { [NOTHING, contact] } else { [contact, NOTHING] };
            let numbers = [
                t.ambient[0].uav, early, t.age[old].srv, 0,
                test(1, 3.0).to_bits(), enough, 0, 0, now[0], now[1], before[0], before[1],
                t.rest_uav, t.rest_srv,
            ];
            let rays = numbers;
            let mut read = kept.to_vec();
            read.push(&t.age[old]);
            let (ambient, mirror) = ([&t.ambient[0]], [&t.mirror[0]]);
            let mut steps = Vec::new();
            let study = [every];
            if bounced {
                // Few rays that take long, one after the other: they begin first.
                let size = half.map(|s| s.div_ceil(every));
                steps.push(Step { shader: Shader::Study, numbers: &study, size, read: kept, write: &[] });
                let size = [t.size[0].div_ceil(32), half[1]];
                steps.push(Step { shader: Shader::Ambient, numbers: &numbers, size, read: &read, write: &ambient });
            }
            let numbers = [t.mirror[0].uav];
            if mirrored {
                steps.push(Step { shader: Shader::Reflect, numbers: &numbers, size: full, read: kept, write: &mirror });
            }
            if light {
                group(vec![memory_barrier(&self.memory), memory_barrier(&t.rest)], &steps);
            }

            // The few rays that are left take long all the same, so there is other work beside them. From here on the reflections
            // are one step ahead of the light.
            const LEFT: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATES(D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT.0 | ANY.0);
            let both = |light: &[Step], mirror: &[Step], barriers: Vec<D3D12_RESOURCE_BARRIER>| {
                let light = if bounced { light } else { &[] };
                let steps: Vec<_> = light.iter().chain(if mirrored { mirror } else { &[] }).copied().collect();
                if !steps.is_empty() {
                    group(barriers, &steps);
                }
            };
            let mirror = [t.mirror[0].srv, t.mirror_history[old].srv, t.mirror_age[old].srv, t.mirror_history[new].uav, 16, t.mirror_age[new].uav];
            let waiting = if bounced {
                vec![memory_barrier(&t.ambient[0].resource), gpu::transition(&t.rest, WRITE, LEFT)]
            } else {
                Vec::new()
            };
            both(
                &[Step { shader: Shader::AmbientRest, numbers: &rays, size: REST, read: kept, write: &ambient }],
                &[Step {
                    shader: Shader::MirrorTime,
                    numbers: &mirror,
                    size: full,
                    read: &[&t.mirror[0], &t.mirror_history[old], &t.mirror_age[old]],
                    write: &[&t.mirror_history[new], &t.mirror_age[new]],
                }],
                waiting,
            );

            // What they have found, together with that of earlier frames. Then smoothing: the first, finest step for the light is
            // what the next frame goes on with.
            let light = [
                t.ambient[0].srv, t.history[old].srv, t.age[old].srv, t.ambient[1].uav,
                test(10, 30.0) as u32, t.age[new].uav, late, 0, now[0], now[1], before[0], before[1],
            ];
            let smooth = |from: &Texture, to: &Texture, step: u32| [from.srv, to.uav, t.age[new].srv, step, 0, 0, 0, 0, now[0], now[1]];
            let mirror = |from: &Texture, to: &Texture, step: u32| [from.srv, to.uav, t.mirror_age[new].srv, 0, step, step];
            both(
                &[Step {
                    shader: Shader::AmbientTime,
                    numbers: &light,
                    size: half,
                    read: &[&t.ambient[0], &t.history[old], &t.age[old]],
                    write: &[&t.ambient[1], &t.age[new]],
                }],
                &[Step {
                    shader: Shader::MirrorSmooth,
                    numbers: &mirror(&t.mirror_history[new], &t.mirror[1], 0),
                    size: full,
                    read: &[&t.mirror_history[new], &t.mirror_age[new]],
                    write: &[&t.mirror[1]],
                }],
                Vec::new(),
            );
            both(
                &[Step {
                    shader: Shader::AmbientSmooth,
                    numbers: &smooth(&t.ambient[1], &t.history[new], 1),
                    size: half,
                    read: &[&t.ambient[1], &t.age[new]],
                    write: &[&t.history[new]],
                }],
                &[Step {
                    shader: Shader::MirrorSmooth,
                    numbers: &mirror(&t.mirror[1], &t.mirror[0], 1),
                    size: full,
                    read: &[&t.mirror[1]],
                    write: &[&t.mirror[0]],
                }],
                Vec::new(),
            );
            if bounced {
                let numbers = smooth(&t.history[new], &t.ambient[2], 2);
                self.dispatch(list, Shader::AmbientSmooth, &numbers, half, &[&t.history[new], &t.age[new]], &[&t.ambient[2]]);
                let numbers = smooth(&t.ambient[2], &t.ambient[1], 4);
                self.dispatch(list, Shader::AmbientSmooth, &numbers, half, &[&t.ambient[2], &t.age[new]], &[&t.ambient[1]]);
                let numbers = [t.ambient[1].srv, t.light.uav, 0, 0, 0, 0, 0, 0, now[0], now[1]];
                self.dispatch(list, Shader::Finish, &numbers, full, &[&t.ambient[1]], &[&t.light]);
            }
            let check = test(0, 0.0);
            if check > 0.0 {
                let mirror = if mirrored { t.mirror[0].srv } else { NOTHING };
                let numbers = [check as u32, t.debug.uav, t.light.srv, mirror];
                self.dispatch(list, Shader::Check, &numbers, full, &[&t.light, &t.mirror[0]], &[&t.debug]);
            }
            let mut last = vec![gpu::transition(&self.things, ANY, D3D12_RESOURCE_STATE_COMMON)];
            if bounced {
                last.push(gpu::transition(&t.rest, LEFT, D3D12_RESOURCE_STATE_COMMON));
            }
            for t in [&t.light, &t.debug, &t.mirror[0]] {
                if t.writing.replace(false) {
                    last.push(gpu::transition(&t.resource, WRITE, READ));
                }
            }
            if let Some(moved) = moved {
                last.push(gpu::transition(moved, ANY, D3D12_RESOURCE_STATE_RENDER_TARGET));
            }
            list.ResourceBarrier(&last);
        }
    }

    /// # Safety
    /// An open list; only once.
    unsafe fn fill_noise(&self, list: &ID3D12GraphicsCommandList) {
        let Some(from) = &self.noise_from else { return };
        // SAFETY: the buffer has 64 rows of 64 pixels with 8 bytes each. Two borrowed pointers that aren't released.
        unsafe {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.noise),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(from),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: DXGI_FORMAT_R16G16B16A16_UNORM,
                            Width: 64,
                            Height: 64,
                            Depth: 1,
                            RowPitch: 512,
                        },
                    },
                },
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            list.ResourceBarrier(&[gpu::transition(&self.noise, D3D12_RESOURCE_STATE_COPY_DEST, READ)]);
        }
    }
}

/// The game is about to make smaller copies of its reflections. If it is the first one, the water gets what rays find.
pub fn water(list: usize) {
    #[cfg(feature = "rig")]
    crate::order::note("record: water");
    if !FOR_WATER.load(Relaxed) {
        return;
    }
    let mut guard = lock(&RAYS);
    let Some(rays) = guard.as_mut().filter(|r| r.done == now() && r.watered != now()) else { return };
    rays.watered = now();
    let (Some(mirror), Some(depth)) = (textures::bound(list, 11), MIRROR_DEPTH.get()) else { return };
    if rays.mirror_water(list, &mirror, &depth).is_none() {
        static TOLD: AtomicBool = AtomicBool::new(false);
        if !TOLD.swap(true, Relaxed) {
            log!("rays: water stays as it is");
        }
    }
}

/// The picture for tests, if one is wanted.
pub fn check() -> Option<ID3D12Resource> {
    if test(0, 0.0) <= 0.0 {
        return None;
    }
    lock(&RAYS).as_ref()?.targets.as_ref().map(|t| t.debug.resource.clone())
}

impl Draws {
    fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        // SAFETY: complete descriptions.
        unsafe {
            let root: ID3D12RootSignature = device.CreateRootSignature(0, LIGHT)?;
            let code = |c: &'static [u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: c.as_ptr().cast(), BytecodeLength: c.len() };
            let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: code(gpu::COVER),
                PS: code(LIGHT),
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, ..Default::default() },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 2,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            for i in 0..2 {
                desc.RTVFormats[i] = DXGI_FORMAT_R11G11B10_FLOAT;
            }
            desc.BlendState.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D12_BLEND_ONE,
                DestBlend: D3D12_BLEND_SRC_ALPHA,
                BlendOp: D3D12_BLEND_OP_ADD,
                SrcBlendAlpha: D3D12_BLEND_ONE,
                DestBlendAlpha: D3D12_BLEND_ZERO,
                BlendOpAlpha: D3D12_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
                ..Default::default()
            };
            Ok(Self {
                light: device.CreateGraphicsPipelineState(&desc)?,
                root,
                targets: device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 64, ..Default::default() })?,
                views: device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 64 * 24,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    ..Default::default()
                })?,
                next: 0,
            })
        }
    }
}

/// The game is about to look for reflections in the picture. Own rays know better, so it finds none.
pub fn screen_reflections(list: usize) -> bool {
    #[cfg(feature = "rig")]
    crate::order::note("record: screen reflections");
    if !REFLECTIONS.on() || !lock(&RAYS).as_ref().is_some_and(|r| r.lights()) {
        return false;
    }
    let Some(target) = lists::target(list) else { return false };
    // SAFETY: the target of the draw that this replaces.
    lists::aside(list, |commands| unsafe {
        commands.ClearRenderTargetView(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: target }, &[0.0; 4], None);
    });
    true
}

/// The game is about to put its light of the surroundings on the surfaces. The light from the rays goes into that first.
pub fn light(list: usize) {
    #[cfg(feature = "rig")]
    crate::order::note("record: light of surroundings");
    if !BOUNCED_LIGHT.on() && !REFLECTIONS.on() {
        return;
    }
    // The game asks for its rays before this, if it has any.
    static WITHOUT: AtomicUsize = AtomicUsize::new(0);
    let without = if ASKED.swap(false, Relaxed) { WITHOUT.store(0, Relaxed); 0 } else { WITHOUT.fetch_add(1, Relaxed) };
    if without == 600 {
        log!("the ray tracing effects need Ray Tracing Quality in the game's graphics settings, which is off");
    }
    let mut guard = lock(&RAYS);
    let Some(rays) = guard.as_mut().filter(|r| r.lights()) else { return };
    let (Some(rough), Some(shiny)) = (textures::bound(list, 6), textures::bound(list, 7)) else {
        static TOLD: AtomicBool = AtomicBool::new(false);
        if !TOLD.swap(true, Relaxed) {
            log!("rays: the game's light of the surroundings wasn't found");
        }
        return;
    };
    if let Some(heap) = lists::heap(list, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) {
        // SAFETY: a live texture.
        let whole = unsafe { rough.GetDesc() };
        if rays.ready(&heap, resolution::part([whole.Width as u32, whole.Height])).is_err() {
            return;
        }
    }
    if rays.keep(list, &rough).is_some() {
        rays.kept[(now() & 1) as usize] = now();
    }
    let Some([light, mirror]) = rays.targets.as_ref().map(|t| [t.light.resource.clone(), t.mirror[0].resource.clone()]) else { return };
    if rays.draws.is_none() {
        rays.draws = Draws::new(&rays.device).inspect_err(|e| log!("rays: {e}")).ok();
    }
    let Some(draws) = rays.draws.as_mut() else { return };
    let slot = draws.next;
    draws.next = (draws.next + 1) % 32;
    let device = &rays.device;
    lists::aside(list, |commands| {
        // SAFETY: live textures that the next draw of the game reads, so they are in that state now.
        unsafe {
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize;
            let first = draws.targets.GetCPUDescriptorHandleForHeapStart().ptr + slot as usize * 2 * step;
            let handles = [0, 1].map(|i| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: first + i * step });
            device.CreateRenderTargetView(&rough, None, handles[0]);
            device.CreateRenderTargetView(&shiny, None, handles[1]);
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let at = slot as usize * 24 * step;
            for (i, texture) in [&light, &mirror].into_iter().enumerate() {
                let place = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: draws.views.GetCPUDescriptorHandleForHeapStart().ptr + at + i * step };
                device.CreateShaderResourceView(texture, None, place);
            }
            const DRAW: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_RENDER_TARGET;
            commands.ResourceBarrier(&[gpu::transition(&rough, READ, DRAW), gpu::transition(&shiny, READ, DRAW)]);
            commands.OMSetRenderTargets(2, Some(handles.as_ptr()), false, None);
            commands.SetDescriptorHeaps(&[Some(draws.views.clone())]);
            commands.SetGraphicsRootSignature(&draws.root);
            commands.SetPipelineState(&draws.light);
            let numbers = [if BOUNCED_LIGHT.on() { test(11, 1.0) } else { 0.0 }, test(12, 0.5), if REFLECTIONS.on() { 1.0 } else { 0.0 }];
            commands.SetGraphicsRoot32BitConstants(0, 3, numbers.as_ptr().cast(), 0);
            commands.SetGraphicsRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: draws.views.GetGPUDescriptorHandleForHeapStart().ptr + at as u64 });
            commands.DrawInstanced(3, 1, 0, 0);
            commands.ResourceBarrier(&[gpu::transition(&rough, DRAW, READ), gpu::transition(&shiny, DRAW, READ)]);
        }
    });
    lists::targets_again(list);
}
