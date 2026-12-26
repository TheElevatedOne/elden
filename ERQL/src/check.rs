//! For the test rig: measures how right the motion is, by putting each frame together from the one before.
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

use elden_common::log;

use crate::gpu::{self, Gpu, FRAME};
use std::sync::atomic::Ordering::Relaxed;

static CHECK: &[u8] = include_bytes!("../shaders/bin/check.cs.dxil");
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

pub struct Check {
    kept: [ID3D12Resource; 2],
    sums: ID3D12Resource,
    back: ID3D12Resource,
    turn: usize,
    offset: [f32; 2],
    /// When the numbers were copied, 0 if they have been read.
    asked: u64,
    started: bool,
    lines: Vec<[u32; 16]>,
}

impl Check {
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> windows::core::Result<Self> {
        let mut back = None;
        // SAFETY: a complete description.
        unsafe {
            gpu.device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 256,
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
        }
        let kept = || gpu.texture(size, DXGI_FORMAT_R16G16B16A16_FLOAT);
        Ok(Self {
            kept: [kept()?, kept()?],
            sums: gpu.texture([64, 1], DXGI_FORMAT_R32_UINT)?,
            back: back.ok_or_else(windows::core::Error::empty)?,
            turn: 0,
            offset: [0.0; 2],
            asked: 0,
            started: false,
            lines: Vec::new(),
        })
    }

    pub fn run(
        &mut self,
        gpu: &mut Gpu,
        list: &ID3D12GraphicsCommandList,
        [now, game, merged]: [&ID3D12Resource; 3],
        size: [u32; 2],
        offset: [f32; 2],
    ) -> windows::core::Result<()> {
        let frame = FRAME.load(Relaxed);
        let shift = [offset[0] - self.offset[0], offset[1] - self.offset[1]];
        self.offset = offset;
        self.turn ^= 1;
        let (keep, before) = (&self.kept[self.turn], &self.kept[self.turn ^ 1]);
        let part = |i: usize, all: u32| f32::from_bits(match crate::settings::test(i, 0.0) {
            0.0 => all,
            at => at as u32,
        });
        let numbers = |clear: u32| {
            let [w, h] = size.map(f32::from_bits);
            [w, h, shift[0], shift[1], f32::from_bits(clear), 0.0, 0.0, 0.0, part(0, 0), part(1, 0), part(2, size[0]), part(3, size[1])]
        };
        let place = |resource: &ID3D12Resource, kind, inner| D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: the same pointer, not released through this copy.
            pResource: unsafe { std::mem::transmute_copy(resource) },
            Type: kind,
            Anonymous: inner,
        };
        // SAFETY: own textures in the states that are kept here, on an open list.
        unsafe {
            list.ResourceBarrier(&[gpu::transition(before, WRITE, READ)]);
            gpu.compute(list, CHECK, [1, 1], &[now, before, game, merged], &[keep, &self.sums], &numbers(1))?;
            let all = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
            list.ResourceBarrier(std::slice::from_ref(&all));
            gpu.compute(list, CHECK, size.map(|s| s.div_ceil(8)), &[now, before, game, merged], &[keep, &self.sums], &numbers(0))?;
            list.ResourceBarrier(&[gpu::transition(before, READ, WRITE)]);
            if self.asked != 0 && frame > self.asked + 6 {
                let mut data = std::ptr::null_mut();
                self.back.Map(0, None, Some(&mut data))?;
                self.lines.push(data.cast::<[u32; 16]>().read());
                self.back.Unmap(0, None);
                self.asked = 0;
            }
            if self.asked == 0 && self.started {
                self.asked = frame;
                list.ResourceBarrier(&[gpu::transition(&self.sums, WRITE, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                let to = place(&self.back, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: DXGI_FORMAT_R32_UINT,
                            Width: 64,
                            Height: 1,
                            Depth: 1,
                            RowPitch: 256,
                        },
                    },
                });
                let from = place(&self.sums, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                });
                list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                list.ResourceBarrier(&[gpu::transition(&self.sums, D3D12_RESOURCE_STATE_COPY_SOURCE, WRITE)]);
            }
        }
        self.started = true;
        if self.lines.len() == 16 {
            let sum = |i: usize| self.lines.iter().map(|l| l[i] as f64).sum::<f64>();
            for (what, first) in [("own", 0), ("rest", 8)] {
                let count = sum(first + 6).max(1.0);
                let part = |i: usize| sum(first + i) / count;
                log!(
                    "check {what}: {:.0} pixels, moved {:.2} px; none {:.1}, half {:.1}, full {:.1}, x1.5 {:.1}, x2 {:.1}, back {:.1}",
                    count / 16.0, part(7) / 100.0, part(0), part(1), part(2), part(3), part(4), part(5)
                );
            }
            self.lines.clear();
        }
        Ok(())
    }
}
