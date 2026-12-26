//! What this graphics card, its driver and this Windows can do. Who made the card is never asked, only what it can do.
use std::sync::OnceLock;

use elden_common::log;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::*};

#[derive(Default)]
pub struct Card {
    /// 0x65 is 6.5.
    pub model: i32,
    /// Shaders can ask for rays anywhere, not only in the kinds of shaders that are made for it.
    pub rays: bool,
    /// Shaders can use everything in a descriptor heap.
    pub heap: bool,
    /// How many threads of a shader work together, the least and the most.
    pub lanes: [u32; 2],
}

/// Asks for one group of abilities. Windows leaves it empty if it doesn't know that group.
fn ask<T: Default>(device: &ID3D12Device, group: D3D12_FEATURE) -> T {
    let mut answer = T::default();
    // SAFETY: as many bytes as the structure has, and `T` is the one that belongs to the group.
    let known = unsafe { device.CheckFeatureSupport(group, (&raw mut answer).cast(), size_of::<T>() as u32) };
    if known.is_ok() { answer } else { T::default() }
}

fn look(device: &ID3D12Device) -> Card {
    // An older Windows refuses the question if it doesn't know the number.
    let model = [D3D_SHADER_MODEL_6_6, D3D_SHADER_MODEL_6_5, D3D_SHADER_MODEL_6_2, D3D_SHADER_MODEL_6_0].into_iter().find_map(|model| {
        let mut answer = D3D12_FEATURE_DATA_SHADER_MODEL { HighestShaderModel: model };
        // SAFETY: as in `ask`.
        unsafe { device.CheckFeatureSupport(D3D12_FEATURE_SHADER_MODEL, (&raw mut answer).cast(), size_of_val(&answer) as u32) }.ok()?;
        Some(answer.HighestShaderModel.0)
    });
    let base: D3D12_FEATURE_DATA_D3D12_OPTIONS = ask(device, D3D12_FEATURE_D3D12_OPTIONS);
    let waves: D3D12_FEATURE_DATA_D3D12_OPTIONS1 = ask(device, D3D12_FEATURE_D3D12_OPTIONS1);
    let rays: D3D12_FEATURE_DATA_D3D12_OPTIONS5 = ask(device, D3D12_FEATURE_D3D12_OPTIONS5);
    Card {
        model: model.unwrap_or(0),
        rays: rays.RaytracingTier.0 >= D3D12_RAYTRACING_TIER_1_1.0,
        heap: base.ResourceBindingTier.0 >= D3D12_RESOURCE_BINDING_TIER_3.0,
        lanes: if waves.WaveOps.as_bool() { [waves.WaveLaneCountMin, waves.WaveLaneCountMax] } else { [0; 2] },
    }
}

fn name(device: &ID3D12Device) -> Option<String> {
    // SAFETY: plain calls.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory1().ok()?;
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(device.GetAdapterLuid()).ok()?;
        let text = adapter.GetDesc1().ok()?.Description;
        Some(String::from_utf16_lossy(&text[..text.iter().position(|c| *c == 0).unwrap_or(text.len())]))
    }
}

/// Of the one that the game runs on.
pub fn of(device: &ID3D12Device) -> &'static Card {
    static CARD: OnceLock<Card> = OnceLock::new();
    CARD.get_or_init(|| {
        let card = look(device);
        let yes = |can| if can { "yes" } else { "no" };
        log!(
            "graphics card: {}. Shader model {}.{}, rays from any shader: {}, whole heap: {}, {} to {} threads together",
            name(device).as_deref().unwrap_or("without a name"),
            card.model >> 4,
            card.model & 15,
            yes(card.rays),
            yes(card.heap),
            card.lanes[0],
            card.lanes[1]
        );
        card
    })
}

impl Card {
    /// What is missing for the own rays.
    pub fn lacks_for_rays(&self) -> Option<&'static str> {
        // For runs in which nothing of the world is drawn.
        #[cfg(feature = "rig")]
        if std::env::var_os("ELDEN_BLANK").is_some() {
            return None;
        }
        if !self.rays {
            Some("ray tracing 1.1")
        } else if self.model < D3D_SHADER_MODEL_6_5.0 {
            Some("shader model 6.5, which came with Windows 10 version 2004")
        } else if !self.heap {
            Some("access to the whole descriptor heap")
        } else {
            None
        }
    }

    /// Whether shaders can ask for 32 threads that work together.
    pub fn thirty_two(&self) -> bool {
        #[cfg(feature = "rig")]
        if std::env::var_os("ELDEN_NO_LANES").is_some() {
            return false;
        }
        self.model >= D3D_SHADER_MODEL_6_6.0 && (self.lanes[0]..=self.lanes[1]).contains(&32)
    }
}
