//! Microsoft's shader compiler, only to print compiled shaders as text and to read changed text again.
use elden_common::module;
use windows::{
    Win32::{
        Graphics::Direct3D::Dxc::*,
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    },
    core::{GUID, Interface, PCWSTR, s},
};

pub struct Compiler {
    utils: IDxcUtils,
    compiler: IDxcCompiler,
    assembler: IDxcAssembler,
    validator: IDxcValidator,
}

fn text(e: windows::core::Error) -> String {
    e.to_string()
}

fn bytes(blob: &IDxcBlob) -> Vec<u8> {
    // SAFETY: a blob's own memory and size.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) }.to_vec()
}

fn outcome(result: &IDxcOperationResult) -> Result<IDxcBlob, String> {
    // SAFETY: plain calls.
    unsafe {
        if result.GetStatus().map_err(text)?.is_ok() {
            return result.GetResult().map_err(text);
        }
        let errors = result.GetErrorBuffer().map_err(text)?;
        let all = bytes(&errors.cast::<IDxcBlob>().map_err(text)?);
        Err(String::from_utf8_lossy(&all).lines().next().unwrap_or("unknown").to_owned())
    }
}

impl Compiler {
    /// From the mod's own folder: the game may have an older one.
    pub fn new() -> Result<Self, String> {
        let load = |name: &str| {
            let path: Vec<u16> = module::own_path().with_file_name(name).to_string_lossy().encode_utf16().chain([0]).collect();
            // SAFETY: a null-terminated path.
            unsafe { LoadLibraryW(PCWSTR(path.as_ptr())) }.map_err(|e| format!("{name} can't be loaded: {e}"))
        };
        let module = load("dxcompiler.dll")?;
        // SAFETY: the function has this signature in dxcapi.h.
        unsafe {
            let create: DxcCreateInstanceProc =
                std::mem::transmute(GetProcAddress(module, s!("DxcCreateInstance")).ok_or("DxcCreateInstance is missing")?);
            let create = create.ok_or("DxcCreateInstance is missing")?;
            fn make<T: Interface>(
                create: unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut std::ffi::c_void) -> windows::core::HRESULT,
                class: &GUID,
            ) -> Result<T, String> {
                let mut out = std::ptr::null_mut();
                // SAFETY: the class makes this interface, or says that it can't.
                unsafe {
                    create(class, &T::IID, &mut out).ok().map_err(text)?;
                    Ok(T::from_raw(out))
                }
            }
            Ok(Self {
                utils: make(create, &CLSID_DxcUtils)?,
                compiler: make(create, &CLSID_DxcCompiler)?,
                assembler: make(create, &CLSID_DxcAssembler)?,
                validator: make(create, &CLSID_DxcValidator)?,
            })
        }
    }

    pub fn text(&self, code: &[u8]) -> Result<String, String> {
        // SAFETY: the bytes are copied.
        unsafe {
            let blob = self.utils.CreateBlob(code.as_ptr().cast(), code.len() as u32, DXC_CP(0)).map_err(text)?;
            let out = self.compiler.Disassemble(&blob).map_err(text)?;
            let all = bytes(&out.cast::<IDxcBlob>().map_err(text)?);
            let end = all.iter().position(|b| *b == 0).unwrap_or(all.len());
            Ok(String::from_utf8_lossy(&all[..end]).into_owned())
        }
    }

    /// Reads text, checks the shader and signs it, without which Windows doesn't take it.
    pub fn code(&self, readable: &str) -> Result<Vec<u8>, String> {
        const UTF8: DXC_CP = DXC_CP(65001);
        const IN_PLACE: u32 = 1;
        // SAFETY: the text is copied.
        unsafe {
            let blob = self.utils.CreateBlob(readable.as_ptr().cast(), readable.len() as u32, UTF8).map_err(text)?;
            let made = outcome(&self.assembler.AssembleToContainer(&blob).map_err(text)?)?;
            outcome(&self.validator.Validate(&made, IN_PLACE).map_err(text)?)?;
            Ok(bytes(&made))
        }
    }
}
