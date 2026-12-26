//! The AMD FidelityFX API (ffx-api, SDK 2.4), as declared in ffx_api.h, ffx_api_types.h,
//! ffx_upscale.h, ffx_framegeneration.h and ffx_api_framegeneration_dx12.h (MIT licensed).
//! Loaded at runtime from amd_fidelityfx_loader_dx12.dll next to the mod, which picks the upscaler and frame generation
//! DLLs next to it.
#![allow(dead_code)]

use std::{ffi::c_void, sync::OnceLock};

use windows::{
    Win32::{
        Graphics::Dxgi::Common::*,
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    },
    core::{PCSTR, PCWSTR},
};

pub type Context = *mut c_void;

#[repr(C)]
pub struct Header {
    pub ty: u64,
    pub next: *mut Header,
}

impl Header {
    pub const fn new(ty: u64) -> Self {
        Self { ty, next: std::ptr::null_mut() }
    }
}

// Structure types.
pub const CONFIGURE_GLOBALDEBUG: u64 = 7;
pub const QUERY_VERSIONS: u64 = 4;
pub const OVERRIDE_VERSION: u64 = 5;
pub const QUERY_PROVIDER_VERSION: u64 = 6;
pub const CREATE_BACKEND_DX12: u64 = 0x0000_0002;
pub const CREATE_UPSCALE: u64 = 0x0001_0000;
pub const DISPATCH_UPSCALE: u64 = 0x0001_0001;
pub const QUERY_UPSCALE_RATIO: u64 = 0x0001_0002;
pub const QUERY_JITTER_PHASE_COUNT: u64 = 0x0001_0004;
pub const CREATE_UPSCALE_VERSION: u64 = 0x0001_000B;
/// Of the headers these declarations come from.
pub const UPSCALER_VERSION: u32 = 4 << 22 | 1 << 12 | 2;
pub const CREATE_FRAMEGENERATION: u64 = 0x0002_0001;
pub const CONFIGURE_FRAMEGENERATION: u64 = 0x0002_0002;
pub const DISPATCH_FRAMEGENERATION_PREPARE_V2: u64 = 0x0002_000C;
pub const CREATE_FG_SWAPCHAIN_NEW_DX12: u64 = 0x0003_0005;
pub const CREATE_FG_SWAPCHAIN_FOR_HWND_DX12: u64 = 0x0003_0006;
pub const DISPATCH_FG_SWAPCHAIN_WAIT_FOR_PRESENTS_DX12: u64 = 0x0003_0007;
pub const CONFIGURE_FG_SWAPCHAIN_KEYVALUE_DX12: u64 = 0x0003_0008;
pub const KEY_FRAME_PACING: u64 = 2;
pub const CREATE_FG_SWAPCHAIN_VERSION_DX12: u64 = 0x0003_000B;
pub const FG_SWAPCHAIN_VERSION: u32 = 4 << 22;
pub const CREATE_FRAMEGENERATION_VERSION: u64 = 0x0002_000E;
pub const FRAMEGENERATION_VERSION: u32 = 4 << 22 | 2;

// Upscaler create flags.
pub const UPSCALE_HDR: u32 = 1 << 0;
pub const UPSCALE_DEPTH_INVERTED: u32 = 1 << 3;
pub const UPSCALE_DEPTH_INFINITE: u32 = 1 << 4;
pub const UPSCALE_AUTO_EXPOSURE: u32 = 1 << 5;
pub const UPSCALE_DYNAMIC_RESOLUTION: u32 = 1 << 6;
pub const UPSCALE_DEBUG_CHECKING: u32 = 1 << 7;

// Frame generation create flags.
pub const FG_DEPTH_INVERTED: u32 = 1 << 3;
pub const FG_DEPTH_INFINITE: u32 = 1 << 4;
pub const FG_HDR: u32 = 1 << 5;
pub const FG_DEBUG_CHECKING: u32 = 1 << 6;

// Resource states.
pub const STATE_UNORDERED_ACCESS: u32 = 1 << 1;
pub const STATE_COMPUTE_READ: u32 = 1 << 2;

pub const RETURN_OK: u32 = 0;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Dim {
    pub width: u32,
    pub height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Float2 {
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct ResourceDescription {
    pub ty: u32,
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub mip_count: u32,
    pub flags: u32,
    pub usage: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Resource {
    pub resource: *mut c_void,
    pub description: ResourceDescription,
    pub state: u32,
}

impl Default for Resource {
    fn default() -> Self {
        Self { resource: std::ptr::null_mut(), description: Default::default(), state: 0 }
    }
}

pub type MessageFn = Option<unsafe extern "C" fn(u32, *const u16)>;

#[repr(C)]
pub struct CreateBackendDx12 {
    pub header: Header,
    pub device: *mut c_void,
}

#[repr(C)]
pub struct QueryVersions {
    pub header: Header,
    pub create_type: u64,
    pub device: *mut c_void,
    pub count: *mut u64,
    pub ids: *mut u64,
    pub names: *mut *const i8,
}

#[repr(C)]
pub struct OverrideVersion {
    pub header: Header,
    pub id: u64,
}

#[repr(C)]
pub struct CreateUpscaleVersion {
    pub header: Header,
    pub version: u32,
}

pub type CreateFrameGenerationVersion = CreateUpscaleVersion;
pub type SwapChainVersionDx12 = CreateUpscaleVersion;

#[repr(C)]
pub struct CreateUpscale {
    pub header: Header,
    pub flags: u32,
    pub max_render_size: Dim,
    pub max_upscale_size: Dim,
    pub message: MessageFn,
}

#[repr(C)]
pub struct DispatchUpscale {
    pub header: Header,
    pub command_list: *mut c_void,
    pub color: Resource,
    pub depth: Resource,
    pub motion_vectors: Resource,
    pub exposure: Resource,
    pub reactive: Resource,
    pub transparency_and_composition: Resource,
    pub output: Resource,
    pub jitter_offset: Float2,
    pub motion_vector_scale: Float2,
    pub render_size: Dim,
    pub upscale_size: Dim,
    pub enable_sharpening: bool,
    pub sharpness: f32,
    pub frame_time_delta: f32,
    pub pre_exposure: f32,
    pub reset: bool,
    pub camera_near: f32,
    pub camera_far: f32,
    pub camera_fov_angle_vertical: f32,
    pub view_space_to_meters_factor: f32,
    pub flags: u32,
}

#[repr(C)]
pub struct QueryUpscaleRatio {
    pub header: Header,
    pub quality_mode: u32,
    pub out_ratio: *mut f32,
}

#[repr(C)]
pub struct QueryJitterPhaseCount {
    pub header: Header,
    pub render_width: u32,
    pub display_width: u32,
    pub out_phase_count: *mut i32,
}

#[repr(C)]
pub struct QueryProviderVersion {
    pub header: Header,
    pub version_id: u64,
    pub version_name: *const i8,
}

#[repr(C)]
pub struct ConfigureGlobalDebug {
    pub header: Header,
    pub effect_id: u64,
    pub message: MessageFn,
    pub debug_level: u32,
}

#[repr(C)]
pub struct CreateFrameGeneration {
    pub header: Header,
    pub flags: u32,
    pub display_size: Dim,
    pub max_render_size: Dim,
    pub back_buffer_format: u32,
}

#[repr(C)]
pub struct DispatchFrameGeneration {
    pub header: Header,
    pub command_list: *mut c_void,
    pub present_color: Resource,
    pub outputs: [Resource; 4],
    pub num_generated_frames: u32,
    pub reset: bool,
    pub backbuffer_transfer_function: u32,
    pub min_max_luminance: [f32; 2],
    pub generation_rect: Rect,
    pub frame_id: u64,
}

pub type PresentCallback = Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32>;
pub type FrameGenerationCallback = Option<unsafe extern "C" fn(*mut DispatchFrameGeneration, *mut c_void) -> u32>;

#[repr(C)]
pub struct ConfigureFrameGeneration {
    pub header: Header,
    pub swap_chain: *mut c_void,
    pub present_callback: PresentCallback,
    pub present_callback_user_context: *mut c_void,
    pub frame_generation_callback: FrameGenerationCallback,
    pub frame_generation_callback_user_context: *mut c_void,
    pub frame_generation_enabled: bool,
    pub allow_async_workloads: bool,
    pub hudless_color: Resource,
    pub flags: u32,
    pub only_present_generated: bool,
    pub generation_rect: Rect,
    pub frame_id: u64,
}

#[repr(C)]
pub struct DispatchFrameGenerationPrepareV2 {
    pub header: Header,
    pub frame_id: u64,
    pub flags: u32,
    pub command_list: *mut c_void,
    pub render_size: Dim,
    pub jitter_offset: Float2,
    pub motion_vector_scale: Float2,
    pub frame_time_delta: f32,
    pub reset: bool,
    pub camera_near: f32,
    pub camera_far: f32,
    pub camera_fov_angle_vertical: f32,
    pub view_space_to_meters_factor: f32,
    pub depth: Resource,
    pub motion_vectors: Resource,
    pub camera_position: [f32; 3],
    pub camera_up: [f32; 3],
    pub camera_right: [f32; 3],
    pub camera_forward: [f32; 3],
}

#[repr(C)]
pub struct ConfigureKeyValue {
    pub header: Header,
    pub key: u64,
    pub number: u64,
    pub pointer: *mut c_void,
}

/// `FfxApiSwapchainFramePacingTuning`.
#[repr(C)]
pub struct FramePacing {
    pub safety_margin_ms: f32,
    pub variance_factor: f32,
    pub hybrid_spin: bool,
    pub hybrid_spin_time: u32,
    pub sleep_on_fence: bool,
}

#[repr(C)]
pub struct CreateSwapChainNewDx12 {
    pub header: Header,
    pub swapchain: *mut *mut c_void,
    pub desc: *mut c_void,
    pub dxgi_factory: *mut c_void,
    pub game_queue: *mut c_void,
}

#[repr(C)]
pub struct CreateSwapChainForHwndDx12 {
    pub header: Header,
    pub swapchain: *mut *mut c_void,
    pub hwnd: *mut c_void,
    pub desc: *mut c_void,
    pub fullscreen_desc: *mut c_void,
    pub dxgi_factory: *mut c_void,
    pub game_queue: *mut c_void,
}

type CreateFn = unsafe extern "C" fn(*mut Context, *mut Header, *const c_void) -> u32;
type DestroyFn = unsafe extern "C" fn(*mut Context, *const c_void) -> u32;
type ConfigureFn = unsafe extern "C" fn(*mut Context, *const Header) -> u32;
type QueryFn = unsafe extern "C" fn(*mut Context, *mut Header) -> u32;
type DispatchFn = unsafe extern "C" fn(*mut Context, *const Header) -> u32;

pub struct Api {
    pub create: CreateFn,
    pub destroy: DestroyFn,
    pub configure: ConfigureFn,
    pub query: QueryFn,
    pub dispatch: DispatchFn,
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();

/// Loads AMD's DLLs from the mod's folder.
pub fn api() -> Result<&'static Api, String> {
    API.get_or_init(|| {
        let folder = elden_common::module::own_path().with_file_name("");
        let load = |name: &str| {
            let path: Vec<u16> = folder.join(name).to_string_lossy().encode_utf16().chain([0]).collect();
            // SAFETY: a null-terminated path; these DLLs only do harmless things when they are loaded.
            unsafe { LoadLibraryW(PCWSTR(path.as_ptr())) }.map_err(|e| format!("{name} can't be loaded: {e}"))
        };
        // The loader looks for the others by name alone. Windows finds them if they are loaded already.
        for name in ["amd_fidelityfx_upscaler_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll"] {
            if let Err(e) = load(name) {
                elden_common::log!("{e}");
            }
        }
        let module = load("amd_fidelityfx_loader_dx12.dll")?;
        // SAFETY: the functions have these signatures in ffx_api.h.
        unsafe {
            let get = |n: &[u8]| {
                GetProcAddress(module, PCSTR(n.as_ptr())).ok_or_else(|| format!("{} missing", String::from_utf8_lossy(n)))
            };
            Ok(Api {
                create: std::mem::transmute(get(b"ffxCreateContext\0")?),
                destroy: std::mem::transmute(get(b"ffxDestroyContext\0")?),
                configure: std::mem::transmute(get(b"ffxConfigure\0")?),
                query: std::mem::transmute(get(b"ffxQuery\0")?),
                dispatch: std::mem::transmute(get(b"ffxDispatch\0")?),
            })
        }
    })
    .as_ref()
    .map_err(|e| e.clone())
}

/// `ffxApiGetSurfaceFormatDX12`, for the formats this game uses.
pub fn surface_format(format: DXGI_FORMAT) -> u32 {
    match format {
        DXGI_FORMAT_R32G32B32A32_TYPELESS => 1,
        DXGI_FORMAT_R32G32B32A32_FLOAT => 3,
        DXGI_FORMAT_R16G16B16A16_FLOAT => 4,
        DXGI_FORMAT_R32G32_FLOAT => 6,
        DXGI_FORMAT_R32_UINT => 8,
        DXGI_FORMAT_R8G8B8A8_TYPELESS => 9,
        DXGI_FORMAT_R8G8B8A8_UNORM => 10,
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => 12,
        DXGI_FORMAT_B8G8R8A8_TYPELESS => 13,
        DXGI_FORMAT_B8G8R8A8_UNORM => 14,
        DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => 15,
        DXGI_FORMAT_R11G11B10_FLOAT => 16,
        DXGI_FORMAT_R10G10B10A2_UNORM => 17,
        DXGI_FORMAT_R16G16_FLOAT => 18,
        DXGI_FORMAT_R16G16_UINT => 19,
        DXGI_FORMAT_R16_FLOAT => 21,
        DXGI_FORMAT_R8_UNORM => 25,
        DXGI_FORMAT_R32_FLOAT | DXGI_FORMAT_D32_FLOAT => 28,
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT | DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS => 28,
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT | DXGI_FORMAT_R24_UNORM_X8_TYPELESS => 8,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => 30,
        DXGI_FORMAT_R32G32_TYPELESS => 31,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => 32,
        DXGI_FORMAT_R16G16_TYPELESS => 33,
        DXGI_FORMAT_R32_TYPELESS => 37,
        _ => 0,
    }
}

/// `ffxApiGetResourceDX12`: describes a D3D12 texture for the API.
pub fn resource(res: *mut c_void, desc: &windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC, state: u32) -> Resource {
    use windows::Win32::Graphics::Direct3D12::*;
    let mut usage = match desc.Format {
        DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_D32_FLOAT => 1 << 2,
        DXGI_FORMAT_D24_UNORM_S8_UINT | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => (1 << 2) | (1 << 5),
        _ => 0,
    };
    if desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS) {
        usage |= 1 << 1;
    }
    Resource {
        resource: res,
        description: ResourceDescription {
            ty: 2,
            format: surface_format(desc.Format),
            width: desc.Width as u32,
            height: desc.Height,
            depth: desc.DepthOrArraySize as u32,
            mip_count: desc.MipLevels as u32,
            flags: 0,
            usage,
        },
        state,
    }
}

/// The versions of an effect that work on this device, best first: number and name.
pub fn versions(api: &Api, create_type: u64, device: *mut c_void) -> Vec<(u64, String)> {
    let mut count = 0u64;
    let mut query =
        QueryVersions { header: Header::new(QUERY_VERSIONS), create_type, device, count: &mut count, ids: std::ptr::null_mut(), names: std::ptr::null_mut() };
    // SAFETY: a complete query; the second one has room for as many as the first one counted.
    unsafe {
        if (api.query)(std::ptr::null_mut(), &mut query.header) != RETURN_OK || count == 0 {
            return Vec::new();
        }
        let mut ids = vec![0u64; count as usize];
        let mut names = vec![std::ptr::null(); count as usize];
        (query.ids, query.names) = (ids.as_mut_ptr(), names.as_mut_ptr());
        if (api.query)(std::ptr::null_mut(), &mut query.header) != RETURN_OK {
            return Vec::new();
        }
        ids.into_iter()
            .zip(names)
            .take(count as usize)
            .map(|(id, name)| (id, if name.is_null() { String::new() } else { std::ffi::CStr::from_ptr(name).to_string_lossy().into_owned() }))
            .collect()
    }
}

/// The version that made a context.
///
/// # Safety
/// `context` must be live.
pub unsafe fn provider(api: &Api, context: &mut Context) -> String {
    let mut query = QueryProviderVersion { header: Header::new(QUERY_PROVIDER_VERSION), version_id: 0, version_name: std::ptr::null() };
    // SAFETY: a complete query; the name is a constant of the library.
    unsafe {
        if (api.query)(context, &mut query.header) == RETURN_OK && !query.version_name.is_null() {
            std::ffi::CStr::from_ptr(query.version_name).to_string_lossy().into_owned()
        } else {
            "?".into()
        }
    }
}

/// Receives the SDK's error and warning messages.
pub unsafe extern "C" fn on_message(kind: u32, message: *const u16) {
    if message.is_null() {
        return;
    }
    // SAFETY: a null-terminated wide string from the SDK.
    let text = unsafe {
        let mut len = 0;
        while *message.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(message, len))
    };
    elden_common::log!("ffx {}: {}", if kind == 0 { "error" } else { "warning" }, text.trim_end());
}
