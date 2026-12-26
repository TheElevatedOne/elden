//! Own work on the graphics card, on the game's device and in the game's command lists.
use std::{
    collections::HashMap,
    ffi::c_void,
    mem::ManuallyDrop,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

use windows::Win32::Graphics::{
    Direct3D12::*,
    Dxgi::Common::*,
};

/// Presented frames.
pub static FRAME: AtomicU64 = AtomicU64::new(0);
/// How many frames the card can be behind. What is no longer needed is let go only after that.
pub const BEHIND: u64 = 8;

/// Things of the game that nobody here needs anymore, with the frame in which that was so. The game may have deleted them long ago,
/// and then the last hold on them is ours.
static LEFT: Mutex<Vec<(u64, ID3D12Resource)>> = Mutex::new(Vec::new());

/// Lets go of a texture of the game once the card can't be using it anymore.
pub fn later(texture: ID3D12Resource) {
    LEFT.lock().unwrap_or_else(PoisonError::into_inner).push((FRAME.load(Relaxed), texture));
}

/// Once per frame.
pub fn tidy() {
    let now = FRAME.load(Relaxed);
    let gone: Vec<_> = LEFT.lock().unwrap_or_else(PoisonError::into_inner).extract_if(.., |(frame, _)| *frame + BEHIND < now).collect();
    // Without the lock: others may follow what becomes of textures.
    drop(gone);
}

/// A texture that one of the game's passes has just used. It counts for two frames: the game deletes nothing sooner than that,
/// but it may have thrown away what it hasn't used for longer.
pub struct Seen(Mutex<Option<(ID3D12Resource, u64)>>);

impl Seen {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    pub fn set(&self, texture: Option<ID3D12Resource>) {
        #[cfg(feature = "rig")]
        let other = texture.as_ref().map(|t| windows::core::Interface::as_raw(t) as usize);
        let new = texture.map(|t| (t, FRAME.load(Relaxed)));
        let old = std::mem::replace(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner), new);
        if let Some((old, _sight)) = old {
            #[cfg(feature = "rig")]
            count::replaced(self, &old, _sight, other);
            later(old);
        }
    }

    pub fn get(&self) -> Option<ID3D12Resource> {
        let seen = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        #[cfg(feature = "rig")]
        if seen.is_some() {
            count::asked(self);
        }
        seen.as_ref().filter(|(_, frame)| FRAME.load(Relaxed) <= frame + 2).map(|(texture, _)| texture.clone())
    }
}
/// Only for tests: says when a texture is replaced by another one, how many still hold it, and when the mod asked for it last.
/// Before `later` there was one hold here, and letting go of it deleted a texture that the game had given up already.
#[cfg(feature = "rig")]
mod count {
    use super::*;
    use windows::core::Interface;

    static ASKED: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

    pub fn asked(seen: &Seen) {
        let mut all = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        let (key, now) = (std::ptr::from_ref(seen) as usize, FRAME.load(Relaxed));
        match all.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = now,
            None => all.push((key, now)),
        }
    }

    pub fn replaced(seen: &Seen, old: &ID3D12Resource, sight: u64, new: Option<usize>) {
        let raw = old.as_raw();
        if new == Some(raw as usize) {
            return;
        }
        // SAFETY: a live texture, and its count is put back at once.
        let holds = unsafe {
            let table = raw.cast::<*const usize>().read();
            let add: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(table.add(1).read());
            let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(table.add(2).read());
            add(raw);
            release(raw)
        };
        let here = 1 + LEFT.lock().unwrap_or_else(PoisonError::into_inner).iter().filter(|(_, t)| t.as_raw() == raw).count();
        let now = FRAME.load(Relaxed);
        let key = std::ptr::from_ref(seen) as usize;
        let asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|(k, _)| *k == key).map(|(_, frame)| now - *frame);
        elden_common::log!("seen: a texture is replaced: held {holds} times, {here} of them here; seen {} frames ago, asked for {asked:?} frames ago", now - sight);
    }
}

const DESCRIPTORS: usize = 4096;
const READ: usize = 16;
const PER_CALL: usize = 24;

/// A vertex shader for a triangle that covers everything.
pub static COVER: &[u8] = include_bytes!("../shaders/bin/cover.vs.dxil");

pub fn text(e: windows::core::Error) -> String {
    e.to_string()
}

pub struct Gpu {
    pub device: ID3D12Device,
    root: ID3D12RootSignature,
    heap: ID3D12DescriptorHeap,
    /// One view of a depth buffer, and one of a target.
    depth: ID3D12DescriptorHeap,
    target: ID3D12DescriptorHeap,
    step: usize,
    next: usize,
    pipelines: HashMap<(usize, i32), ID3D12PipelineState>,
    retired: Vec<(u64, Box<dyn FnOnce() + Send>)>,
}

// SAFETY: Direct3D 12 objects can be used from any thread; everything else is behind the owner's lock.
unsafe impl Send for Gpu {}

/// Lets an object cross to another thread.
pub struct Carried<T>(pub T);
// SAFETY: only used for Direct3D 12 objects and AMD's contexts, which may be used from any thread, one at a time.
unsafe impl<T> Send for Carried<T> {}

pub fn transition(resource: &ID3D12Resource, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // Not counted: the caller keeps the resource until the list has run.
                // SAFETY: the same pointer, never released through this copy.
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

impl Gpu {
    pub fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        // SAFETY: plain calls with complete descriptions.
        unsafe {
            Ok(Self {
                device: device.clone(),
                root: device.CreateRootSignature(0, COVER)?,
                heap: device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: DESCRIPTORS as u32,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?,
                depth: device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
                    NumDescriptors: 1,
                    ..Default::default()
                })?,
                target: device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    ..Default::default()
                })?,
                step: device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize,
                next: 0,
                pipelines: HashMap::new(),
                retired: Vec::new(),
            })
        }
    }

    /// A texture that compute shaders can write, in the state for that.
    pub fn texture(&self, size: [u32; 2], format: DXGI_FORMAT) -> windows::core::Result<ID3D12Resource> {
        self.made(size, format, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
    }

    /// One that draws can fill as well, see `fill`. In the state for compute shaders too.
    pub fn canvas(&self, size: [u32; 2], format: DXGI_FORMAT) -> windows::core::Result<ID3D12Resource> {
        self.made(size, format, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET)
    }

    fn made(&self, size: [u32; 2], format: DXGI_FORMAT, flags: D3D12_RESOURCE_FLAGS) -> windows::core::Result<ID3D12Resource> {
        let mut out = None;
        // SAFETY: a complete description.
        unsafe {
            self.device.CreateCommittedResource(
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
                    Flags: flags,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                None,
                &mut out,
            )?;
        }
        out.ok_or_else(windows::core::Error::empty)
    }

    /// Lets something go once the card can't be using it anymore.
    pub fn retire(&mut self, end: impl FnOnce() + Send + 'static) {
        self.retired.push((FRAME.load(Relaxed), Box::new(end)));
    }

    /// Once per frame.
    pub fn tidy(&mut self) {
        let now = FRAME.load(Relaxed);
        for (_, end) in self.retired.extract_if(.., |(frame, _)| *frame + BEHIND < now) {
            end();
        }
    }

    fn pipeline(&mut self, shader: &'static [u8], format: DXGI_FORMAT) -> windows::core::Result<ID3D12PipelineState> {
        if let Some(known) = self.pipelines.get(&(shader.as_ptr() as usize, format.0)) {
            return Ok(known.clone());
        }
        let code = |c: &'static [u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: c.as_ptr().cast(), BytecodeLength: c.len() };
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            // SAFETY: the same pointer, not released through this copy.
            pRootSignature: unsafe { std::mem::transmute_copy(&self.root) },
            VS: code(COVER),
            PS: code(shader),
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                ..Default::default()
            },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        if format == DXGI_FORMAT_D32_FLOAT_S8X24_UINT {
            desc.NumRenderTargets = 0;
            desc.DSVFormat = format;
            desc.DepthStencilState.DepthEnable = true.into();
            desc.DepthStencilState.DepthWriteMask = D3D12_DEPTH_WRITE_MASK_ALL;
            desc.DepthStencilState.DepthFunc = D3D12_COMPARISON_FUNC_ALWAYS;
        } else {
            desc.RTVFormats[0] = format;
            desc.BlendState.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
        }
        // SAFETY: a complete description.
        let made: ID3D12PipelineState = unsafe { self.device.CreateGraphicsPipelineState(&desc) }?;
        self.pipelines.insert((shader.as_ptr() as usize, format.0), made.clone());
        Ok(made)
    }

    /// Makes a pipeline before it is needed.
    pub fn ready(&mut self, shader: &'static [u8], format: DXGI_FORMAT) -> windows::core::Result<()> {
        self.pipeline(shader, format).map(|_| ())
    }

    /// Fills the target that is set, with a shader that reads these textures. Only in place of a draw of the game that does
    /// the same, because it relies on the view and the topology of that.
    pub fn cover(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        shader: &'static [u8],
        format: DXGI_FORMAT,
        read: &[&ID3D12Resource],
        numbers: &[f32],
    ) -> windows::core::Result<()> {
        let pipeline = self.pipeline(shader, format)?;
        let table = self.table(read, &[]);
        #[cfg(feature = "rig")]
        crate::rules::needs(list, read, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
        // SAFETY: everything that is set is alive until the list has run: the heap and the pipelines stay, the textures are
        // the caller's.
        unsafe {
            list.SetDescriptorHeaps(&[Some(self.heap.clone())]);
            list.SetGraphicsRootSignature(&self.root);
            list.SetPipelineState(&pipeline);
            list.SetGraphicsRoot32BitConstants(0, numbers.len() as u32, numbers.as_ptr().cast::<c_void>(), 0);
            list.SetGraphicsRootDescriptorTable(1, table);
            list.DrawInstanced(3, 1, 0, 0);
        }
        Ok(())
    }

    /// Fills a canvas of the size of the target that is set, which is in the state for compute shaders before and after.
    /// Otherwise like `cover`, and the targets that were set have to be set again.
    pub fn fill(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        shader: &'static [u8],
        canvas: &ID3D12Resource,
        read: &[&ID3D12Resource],
        numbers: &[f32],
    ) -> windows::core::Result<()> {
        const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        const DRAW: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_RENDER_TARGET;
        // SAFETY: a live texture of ours. A view of a target is only looked at while the target is being set.
        unsafe {
            let format = canvas.GetDesc().Format;
            self.pipeline(shader, format)?;
            let view = self.target.GetCPUDescriptorHandleForHeapStart();
            self.device.CreateRenderTargetView(canvas, None, view);
            list.ResourceBarrier(&[transition(canvas, WRITE, DRAW)]);
            list.OMSetRenderTargets(1, Some(&view), false, None);
            let drawn = self.cover(list, shader, format, read, numbers);
            list.ResourceBarrier(&[transition(canvas, DRAW, WRITE)]);
            drawn
        }
    }

    /// Fills a depth buffer, in the state for that, with what a shader gives. Otherwise like `cover`, and the targets that
    /// were set have to be set again.
    pub fn deepen(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        shader: &'static [u8],
        depth: &ID3D12Resource,
        read: &ID3D12Resource,
        numbers: &[f32],
    ) -> windows::core::Result<()> {
        let pipeline = self.pipeline(shader, DXGI_FORMAT_D32_FLOAT_S8X24_UINT)?;
        let table = self.table(&[read], &[]);
        // SAFETY: as in `cover`. A view for depth is only looked at while the target is being set.
        unsafe {
            let view = self.depth.GetCPUDescriptorHandleForHeapStart();
            let desc = D3D12_DEPTH_STENCIL_VIEW_DESC {
                Format: DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
                ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            self.device.CreateDepthStencilView(depth, Some(&desc), view);
            list.OMSetRenderTargets(0, None, false, Some(&view));
            list.SetDescriptorHeaps(&[Some(self.heap.clone())]);
            list.SetGraphicsRootSignature(&self.root);
            list.SetPipelineState(&pipeline);
            list.SetGraphicsRoot32BitConstants(0, numbers.len() as u32, numbers.as_ptr().cast::<c_void>(), 0);
            list.SetGraphicsRootDescriptorTable(1, table);
            list.DrawInstanced(3, 1, 0, 0);
        }
        Ok(())
    }

    /// Runs a compute shader. The caller takes care of the states of the textures.
    pub fn compute(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        shader: &'static [u8],
        groups: [u32; 2],
        read: &[&ID3D12Resource],
        write: &[&ID3D12Resource],
        numbers: &[f32],
    ) -> windows::core::Result<()> {
        let key = (shader.as_ptr() as usize, DXGI_FORMAT_UNKNOWN.0);
        let pipeline = match self.pipelines.get(&key) {
            Some(known) => known.clone(),
            None => {
                let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    // SAFETY: the same pointer, not released through this copy.
                    pRootSignature: unsafe { std::mem::transmute_copy(&self.root) },
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: shader.as_ptr().cast(), BytecodeLength: shader.len() },
                    ..Default::default()
                };
                // SAFETY: a complete description.
                let made: ID3D12PipelineState = unsafe { self.device.CreateComputePipelineState(&desc) }?;
                self.pipelines.insert(key, made.clone());
                made
            }
        };
        let table = self.table(read, write);
        #[cfg(feature = "rig")]
        {
            crate::rules::needs(list, read, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
            crate::rules::needs(list, write, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        }
        // SAFETY: as in `cover`.
        unsafe {
            list.SetDescriptorHeaps(&[Some(self.heap.clone())]);
            list.SetComputeRootSignature(&self.root);
            list.SetPipelineState(&pipeline);
            list.SetComputeRoot32BitConstants(0, numbers.len() as u32, numbers.as_ptr().cast::<c_void>(), 0);
            list.SetComputeRootDescriptorTable(1, table);
            list.Dispatch(groups[0], groups[1], 1);
        }
        Ok(())
    }

    /// Views of these textures in a row, in a part of the heap that no earlier frame uses anymore.
    fn table(&mut self, read: &[&ID3D12Resource], write: &[&ID3D12Resource]) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        let first = self.next;
        self.next = (self.next + PER_CALL) % (DESCRIPTORS / PER_CALL * PER_CALL);
        // SAFETY: places inside the heap; no description means a view of the whole texture in its own format.
        // Depth has no format of its own that a shader could read.
        unsafe {
            let start = self.heap.GetCPUDescriptorHandleForHeapStart().ptr;
            let place = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start + (first + i) * self.step };
            for (i, texture) in read.iter().enumerate() {
                let depth = match texture.GetDesc().Format {
                    DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
                    DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_D32_FLOAT => DXGI_FORMAT_R32_FLOAT,
                    _ => DXGI_FORMAT_UNKNOWN,
                };
                let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: depth,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
                    },
                };
                let view = (depth != DXGI_FORMAT_UNKNOWN).then_some(&raw const view);
                self.device.CreateShaderResourceView(*texture, view, place(i));
            }
            for (i, texture) in write.iter().enumerate() {
                self.device.CreateUnorderedAccessView(*texture, None, None, place(READ + i));
            }
            D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.heap.GetGPUDescriptorHandleForHeapStart().ptr + (first * self.step) as u64 }
        }
    }
}
