//! FSR frame generation: AMD's swap chain shows a computed picture between every two of the game's.
//!
//! The computed picture comes from the depth and motion that FSR gets as well. A copy of the picture from before the menus
//! were drawn tells the library what belongs to them, so they stay sharp.
use std::{
    ffi::c_void,
    sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
    time::{Duration, Instant},
};

use elden_common::{d3d12, log};
use eldenring::cs::CSCamera;
use fromsoftware_shared::FromStatic;
use windows::{
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct3D12::*,
            Dxgi::{Common::*, *},
        },
    },
    core::Interface,
};

use crate::{
    empty, ffx,
    gpu::{Gpu, text},
    settings::test,
};

static KEEP: &[u8] = include_bytes!("../shaders/bin/keep.ps.dxil");

/// Milliseconds that a picture is shown before the middle between two frames.
const PACING_MARGIN: f32 = 0.05;

/// What the library needs to know about a frame before it is shown.
pub struct Inputs<'a> {
    pub depth: &'a ID3D12Resource,
    pub motion: &'a ID3D12Resource,
    /// The part of both that the scene takes up, and what makes pixels of the motion.
    pub size: [u32; 2],
    pub motion_scale: [f32; 2],
    pub jitter: [f32; 2],
    pub milliseconds: f32,
    pub reset: bool,
    /// Vertical angle, nearest and farthest distance.
    pub lens: [f32; 3],
}

pub struct Generator {
    pub chain: IDXGISwapChain4,
    chain_context: ffx::Context,
    /// The library keeps its address.
    effect: Box<ffx::Context>,
    /// Its own textures until they are empty, then what it took to empty them.
    made: Option<empty::Made>,
    emptied: Option<[ID3D12DescriptorHeap; 2]>,
    gpu: Gpu,
    size: [u32; 2],
    /// The picture without the menus, and whether it is one of this frame.
    clean: ID3D12Resource,
    has_clean: bool,
    frame: u64,
    prepared: bool,
    /// How many frames in a row came without depth and motion.
    waits: u32,
    /// Since when there have been frames with them, how many, and the number of computed pictures before. None once it is
    /// told how that goes.
    count: Option<(Instant, u32, u64)>,
    /// What the swap chain was told last.
    on: bool,
}

// SAFETY: one thread at a time, behind the lock of the screen.
unsafe impl Send for Generator {}

/// How many pictures the library has computed, how many times in a row it couldn't, and what it said then.
static COMPUTED: AtomicU64 = AtomicU64::new(0);
static FAILURES: AtomicU32 = AtomicU32::new(0);
static ANSWER: AtomicU32 = AtomicU32::new(ffx::RETURN_OK);

/// Runs inside `Present`, on the same thread. If this fails, only the game's own pictures are shown, and nobody hears why.
unsafe extern "C" fn generate(parameters: *mut ffx::DispatchFrameGeneration, context: *mut c_void) -> u32 {
    // SAFETY: the library's own description, and the context from `configure`.
    let code = match ffx::api() {
        Ok(api) => unsafe { (api.dispatch)(context.cast(), &(*parameters).header) },
        Err(_) => 1,
    };
    if code == ffx::RETURN_OK {
        COMPUTED.fetch_add(1, Relaxed);
        FAILURES.store(0, Relaxed);
    } else {
        ANSWER.store(code, Relaxed);
        FAILURES.fetch_add(1, Relaxed);
    }
    code
}

fn checked(what: &str, code: u32) -> Result<(), String> {
    if code == ffx::RETURN_OK { Ok(()) } else { Err(format!("{what} failed ({code})")) }
}

fn resource(texture: &ID3D12Resource, state: u32) -> ffx::Resource {
    // SAFETY: a live texture.
    ffx::resource(texture.as_raw(), &unsafe { texture.GetDesc() }, state)
}

impl Generator {
    /// Takes the window over. Every other swap chain of it must be gone.
    pub fn new(
        device: &ID3D12Device,
        factory: &IDXGIFactory2,
        queue: &ID3D12CommandQueue,
        window: HWND,
        game: &DXGI_SWAP_CHAIN_DESC1,
        game_fullscreen: &DXGI_SWAP_CHAIN_FULLSCREEN_DESC,
    ) -> Result<Self, String> {
        let api = ffx::api()?;
        let size = [game.Width, game.Height];
        let gpu = Gpu::new(device).map_err(text)?;
        let clean = gpu.canvas(size, game.Format).map_err(text)?;
        let (mut effect, own) = Self::effect(device, size, game.Format)?;
        let (mut description, mut fullscreen) = (*game, *game_fullscreen);
        let mut raw = std::ptr::null_mut();
        let mut chain_context: ffx::Context = std::ptr::null_mut();
        let mut version = ffx::SwapChainVersionDx12 {
            header: ffx::Header::new(ffx::CREATE_FG_SWAPCHAIN_VERSION_DX12),
            version: ffx::FG_SWAPCHAIN_VERSION,
        };
        let mut create = ffx::CreateSwapChainForHwndDx12 {
            header: ffx::Header { ty: ffx::CREATE_FG_SWAPCHAIN_FOR_HWND_DX12, next: &mut version.header },
            swapchain: &mut raw,
            hwnd: window.0,
            desc: (&raw mut description).cast(),
            fullscreen_desc: (&raw mut fullscreen).cast(),
            dxgi_factory: factory.as_raw(),
            game_queue: queue.as_raw(),
        };
        // SAFETY: a complete chain of structures that lives through the calls; the swap chain comes with a reference.
        unsafe {
            let made = d3d12::aloof(|| (api.create)(&mut chain_context, &mut create.header, std::ptr::null()));
            if made != ffx::RETURN_OK || raw.is_null() {
                (api.destroy)(&mut *effect, std::ptr::null());
                return Err(format!("AMD's swap chain failed ({made})"));
            }
            // The library shows its next picture earlier the more uneven the frames are. With a limit on the frames that makes
            // them uneven in the first place, so it is not to do that.
            let mut pacing = ffx::FramePacing {
                safety_margin_ms: PACING_MARGIN,
                variance_factor: 0.0,
                hybrid_spin: false,
                hybrid_spin_time: 2,
                sleep_on_fence: true,
            };
            let configure = ffx::ConfigureKeyValue {
                header: ffx::Header::new(ffx::CONFIGURE_FG_SWAPCHAIN_KEYVALUE_DX12),
                key: ffx::KEY_FRAME_PACING,
                number: 0,
                pointer: (&raw mut pacing).cast(),
            };
            if let Err(e) = checked("the pacing of pictures", (api.configure)(&mut chain_context, &configure.header)) {
                log!("{e}");
            }
            Ok(Self {
                chain: IDXGISwapChain4::from_raw(raw),
                chain_context,
                effect,
                made: Some(own),
                emptied: None,
                gpu,
                size,
                clean,
                has_clean: false,
                frame: 0,
                prepared: false,
                waits: 0,
                count: Some((Instant::now(), 0, 0)),
                on: false,
            })
        }
    }

    fn effect(device: &ID3D12Device, size: [u32; 2], format: DXGI_FORMAT) -> Result<(Box<ffx::Context>, empty::Made), String> {
        let api = ffx::api()?;
        let whole = ffx::Dim { width: size[0], height: size[1] };
        let mut version = ffx::CreateFrameGenerationVersion {
            header: ffx::Header::new(ffx::CREATE_FRAMEGENERATION_VERSION),
            version: ffx::FRAMEGENERATION_VERSION,
        };
        let mut backend = ffx::CreateBackendDx12 { header: ffx::Header::new(ffx::CREATE_BACKEND_DX12), device: device.as_raw() };
        backend.header.next = &mut version.header;
        let mut create = ffx::CreateFrameGeneration {
            header: ffx::Header { ty: ffx::CREATE_FRAMEGENERATION, next: &mut backend.header },
            flags: ffx::FG_DEPTH_INVERTED,
            display_size: whole,
            max_render_size: whole,
            back_buffer_format: ffx::surface_format(format),
        };
        let mut effect: Box<ffx::Context> = Box::new(std::ptr::null_mut());
        // SAFETY: as above.
        let (code, made) = empty::collect(device, || unsafe { (api.create)(&mut *effect, &mut create.header, std::ptr::null()) });
        checked("frame generation", code)?;
        #[cfg(feature = "rig")]
        made.tell();
        let versions = ffx::versions(api, ffx::CREATE_FRAMEGENERATION, device.as_raw());
        let names: Vec<_> = versions.iter().map(|(_, n)| n.as_str()).collect();
        // SAFETY: just made.
        let name = unsafe { ffx::provider(api, &mut effect) };
        log!("frame generation versions for this graphics card: {}. {name} runs at {}x{}, format {}", names.join(", "), size[0], size[1], format.0);
        Ok((effect, made))
    }

    /// Hands a frame's depth and motion over.
    pub fn prepare(&mut self, list: &ID3D12GraphicsCommandList, inputs: &Inputs) -> Result<(), String> {
        self.frame += 1;
        if let Some(made) = self.made.take() {
            self.emptied = Some(empty::clear(&self.gpu.device, list, &made).map_err(text)?);
        }
        // SAFETY: only numbers are read.
        let camera = unsafe { CSCamera::instance() };
        let m = camera.map_or([[0.0; 3]; 4], |c| {
            let m = &c.pers_cam_1.matrix;
            [m.0, m.1, m.2, m.3].map(|v| [v.0, v.1, v.2])
        });
        let [angle, near, far] = inputs.lens;
        let prepare = ffx::DispatchFrameGenerationPrepareV2 {
            header: ffx::Header::new(ffx::DISPATCH_FRAMEGENERATION_PREPARE_V2),
            frame_id: self.frame,
            flags: 0,
            command_list: list.as_raw(),
            render_size: ffx::Dim { width: inputs.size[0], height: inputs.size[1] },
            jitter_offset: ffx::Float2 { x: inputs.jitter[0], y: inputs.jitter[1] },
            motion_vector_scale: ffx::Float2 { x: inputs.motion_scale[0], y: inputs.motion_scale[1] },
            frame_time_delta: inputs.milliseconds,
            reset: inputs.reset,
            camera_near: near,
            camera_far: far,
            camera_fov_angle_vertical: angle,
            view_space_to_meters_factor: 1.0,
            depth: resource(inputs.depth, ffx::STATE_COMPUTE_READ),
            motion_vectors: resource(inputs.motion, ffx::STATE_COMPUTE_READ),
            camera_right: m[0],
            camera_up: m[1],
            camera_forward: m[2],
            camera_position: m[3],
        };
        // SAFETY: a complete description with live textures; the list is open.
        checked("preparing a frame", unsafe { (ffx::api()?.dispatch)(&mut *self.effect, &prepare.header) })?;
        self.prepared = true;
        Ok(())
    }

    /// The picture is complete, except for the menus, and the game is about to draw with it. Its targets have to be set
    /// again afterwards.
    pub fn keep_clean(&mut self, list: &ID3D12GraphicsCommandList, picture: &ID3D12Resource) -> Result<(), String> {
        // SAFETY: a live texture.
        let desc = unsafe { picture.GetDesc() };
        if [desc.Width as u32, desc.Height] != self.size {
            return Ok(());
        }
        // The picture stays in the state the game has it in, which isn't always the same one.
        self.gpu.fill(list, KEEP, &self.clean, &[picture], &[0.0]).map_err(text)?;
        self.has_clean = true;
        Ok(())
    }

    /// For the test rig: shows the kept picture in place of the one with the menus.
    #[cfg(feature = "rig")]
    pub fn show_clean(&mut self, list: &ID3D12GraphicsCommandList) -> Result<(), String> {
        use crate::gpu::transition;
        const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
        // SAFETY: a live texture of ours.
        unsafe {
            let format = self.clean.GetDesc().Format;
            list.ResourceBarrier(&[transition(&self.clean, WRITE, READ)]);
            let drawn = self.gpu.cover(list, KEEP, format, &[&self.clean], &[0.0]);
            list.ResourceBarrier(&[transition(&self.clean, READ, WRITE)]);
            drawn.map_err(text)
        }
    }

    /// Tells the swap chain about the frame that comes next. Before every `Present`.
    pub fn next(&mut self) -> Result<(), String> {
        self.gpu.tidy();
        let on = self.prepared;
        if on {
            self.waits = 0;
        } else {
            self.waits += 1;
            self.frame += 1;
        }
        self.watch()?;
        self.configure(on)?;
        (self.prepared, self.has_clean) = (false, false);
        Ok(())
    }

    /// For how many frames the game has drawn nothing that pictures could be computed from.
    pub fn waits(&self) -> u32 {
        self.waits
    }

    /// Tells once, over ten seconds, how many pictures there are, so that it can be read in the log whether it works.
    fn watch(&mut self) -> Result<(), String> {
        const TIME: Duration = Duration::from_secs(10);
        const FRAMES: u32 = 20;
        if FAILURES.load(Relaxed) > 30 {
            FAILURES.store(0, Relaxed);
            return Err(format!("AMD's library can't compute pictures ({})", ANSWER.load(Relaxed)));
        }
        let Some((since, frames, before)) = &mut self.count else { return Ok(()) };
        if !self.prepared || *frames == 0 {
            (*since, *frames, *before) = (Instant::now(), u32::from(self.prepared), COMPUTED.load(Relaxed));
            return Ok(());
        }
        *frames += 1;
        if *frames > FRAMES && since.elapsed() > TIME {
            let computed = COMPUTED.load(Relaxed) - *before;
            let each = |count: u64| count as f32 / since.elapsed().as_secs_f32();
            let (from_game, computed_ones) = (each(u64::from(*frames)), each(computed));
            log!("frame generation: {from_game:.1} pictures per second from the game and {computed_ones:.1} computed ones");
            self.count = None;
            if computed == 0 {
                return Err("AMD's library computes no pictures".into());
            }
        }
        Ok(())
    }

    fn configure(&mut self, on: bool) -> Result<(), String> {
        let effect: *mut ffx::Context = &mut *self.effect;
        let hudless =
            if on && self.has_clean { resource(&self.clean, ffx::STATE_UNORDERED_ACCESS) } else { ffx::Resource::default() };
        let configure = ffx::ConfigureFrameGeneration {
            header: ffx::Header::new(ffx::CONFIGURE_FRAMEGENERATION),
            swap_chain: self.chain.as_raw(),
            present_callback: None,
            present_callback_user_context: std::ptr::null_mut(),
            frame_generation_callback: Some(generate),
            frame_generation_callback_user_context: effect.cast(),
            frame_generation_enabled: on,
            allow_async_workloads: false,
            hudless_color: hudless,
            flags: test(4, 0.0).max(0.0) as u32,
            only_present_generated: test(6, 0.0) == 3.0,
            generation_rect: ffx::Rect { left: 0, top: 0, width: self.size[0] as i32, height: self.size[1] as i32 },
            frame_id: self.frame,
        };
        // SAFETY: as above.
        checked("setting frame generation", unsafe { (ffx::api()?.configure)(effect, &configure.header) })?;
        self.on = on;
        Ok(())
    }

    /// Waits until everything has been shown, so that the textures can go.
    pub fn idle(&mut self) {
        if self.on {
            let _ = self.configure(false);
        }
        if let Ok(api) = ffx::api() {
            let wait = ffx::Header::new(ffx::DISPATCH_FG_SWAPCHAIN_WAIT_FOR_PRESENTS_DX12);
            // SAFETY: a request without any fields.
            unsafe { (api.dispatch)(&mut self.chain_context, &wait) };
        }
    }

    /// The card is done with everything, and nothing holds the old buffers.
    pub fn resize(&mut self, count: u32, size: [u32; 2], format: DXGI_FORMAT, flags: DXGI_SWAP_CHAIN_FLAG) -> Result<(), String> {
        // SAFETY: as promised.
        let desc = unsafe {
            (ffx::api()?.destroy)(&mut *self.effect, std::ptr::null());
            *self.effect = std::ptr::null_mut();
            self.chain.ResizeBuffers(count, size[0], size[1], format, flags).map_err(text)?;
            self.chain.GetDesc1().map_err(text)?
        };
        self.size = [desc.Width, desc.Height];
        let (effect, made) = Self::effect(&self.gpu.device, self.size, desc.Format)?;
        (self.effect, self.made) = (effect, Some(made));
        self.clean = self.gpu.canvas(self.size, desc.Format).map_err(text)?;
        (self.prepared, self.has_clean) = (false, false);
        Ok(())
    }
}

impl Drop for Generator {
    fn drop(&mut self) {
        self.idle();
        if let Ok(api) = ffx::api() {
            // SAFETY: both are idle; an empty context is ignored by the check.
            unsafe {
                if !self.effect.is_null() {
                    (api.destroy)(&mut *self.effect, std::ptr::null());
                }
                (api.destroy)(&mut self.chain_context, std::ptr::null());
            }
        }
    }
}
