//! The game's exe in memory, and this DLL's own path.
use std::{
    ffi::c_void,
    path::PathBuf,
    sync::OnceLock,
};

use windows::{
    Win32::{
        Foundation::HMODULE,
        System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW, *},
    },
    core::PCWSTR,
};

#[derive(Clone, Debug)]
pub struct Section {
    pub name: String,
    pub start: usize,
    pub size: usize,
    pub executable: bool,
}

/// A module loaded in this process.
pub struct Image {
    pub base: usize,
    pub size: usize,
    pub timestamp: u32,
    pub sections: Vec<Section>,
}

impl Image {
    /// # Safety
    /// `base` must be the address of a loaded module.
    pub unsafe fn at(base: usize) -> Self {
        let u32_at = |rva: usize| unsafe { ((base + rva) as *const u32).read_unaligned() };
        let u16_at = |rva: usize| unsafe { ((base + rva) as *const u16).read_unaligned() };
        let nt = u32_at(0x3C) as usize;
        let first = nt + 0x18 + u16_at(nt + 0x14) as usize;
        let sections = (0..u16_at(nt + 6) as usize)
            .map(|i| {
                let at = first + i * 0x28;
                let name: Vec<u8> = (0..8)
                    .map(|b| unsafe { ((base + at + b) as *const u8).read() })
                    .take_while(|&b| b != 0)
                    .collect();
                Section {
                    name: String::from_utf8_lossy(&name).into_owned(),
                    start: base + u32_at(at + 12) as usize,
                    size: u32_at(at + 8) as usize,
                    executable: u32_at(at + 0x24) & 0x2000_0000 != 0,
                }
            })
            .collect();
        Self { base, size: u32_at(nt + 0x50) as usize, timestamp: u32_at(nt + 8), sections }
    }

    pub fn contains(&self, address: usize) -> bool {
        (self.base..self.base + self.size).contains(&address)
    }

    pub fn is_code(&self, address: usize) -> bool {
        self.sections.iter().any(|s| s.executable && (s.start..s.start + s.size).contains(&address))
    }

    /// The bytes of the sections that hold code (or the ones that don't).
    pub fn bytes(&self, executable: bool) -> impl Iterator<Item = (usize, &'static [u8])> {
        self.sections
            .iter()
            .filter(move |s| s.executable == executable && s.size > 0)
            // SAFETY: the loader maps every section as a whole, for as long as the game runs.
            .map(|s| (s.start, unsafe { std::slice::from_raw_parts(s.start as *const u8, s.size) }))
    }

    /// How an address is written in the log: relative to the module, as in a disassembler.
    pub fn rva(&self, address: usize) -> usize {
        address.wrapping_sub(self.base)
    }
}

/// eldenring.exe.
pub fn game() -> &'static Image {
    static GAME: OnceLock<Image> = OnceLock::new();
    GAME.get_or_init(|| {
        // SAFETY: the exe is always loaded.
        unsafe {
            let base = GetModuleHandleW(PCWSTR::null()).expect("the exe has a handle").0 as usize;
            Image::at(base)
        }
    })
}

/// The module that holds an address, if any.
pub fn module_of(address: usize) -> Option<HMODULE> {
    let mut module = HMODULE::default();
    // SAFETY: with FROM_ADDRESS the "name" is only used as a number.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(address as *const u16),
            &mut module,
        )
        .ok()?;
    }
    Some(module)
}

pub fn path_of(module: HMODULE) -> PathBuf {
    let mut buffer = [0u16; 1024];
    // SAFETY: the buffer is valid.
    let len = unsafe { GetModuleFileNameW(Some(module), &mut buffer) } as usize;
    PathBuf::from(String::from_utf16_lossy(&buffer[..len]))
}

/// The path of the DLL this code was linked into.
pub fn own_path() -> PathBuf {
    path_of(module_of(own_path as *const c_void as usize).unwrap_or_default())
}
