//! `oodle.exe LIBRARY`: for each request on the standard input (packed size, unpacked size, packed bytes) the unpacked bytes
//! on the standard output. Sizes have 32 bits. `tools/oodle.py` talks to it.
use std::io::{self, Read, Write};

use windows::{
    Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    core::{HSTRING, s},
};

/// `OodleLZ_Decompress`.
type Unpack = unsafe extern "system" fn(
    packed: *const u8,
    packed_size: isize,
    out: *mut u8,
    size: isize,
    fuzz_safe: i32,
    check_crc: i32,
    verbosity: i32,
    dictionary: usize,
    dictionary_size: isize,
    callback: usize,
    callback_data: usize,
    scratch: usize,
    scratch_size: isize,
    threads: i32,
) -> isize;

fn number(input: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn main() {
    let path = std::env::args().nth(1).expect("the path of oo2core_6_win64.dll");
    // SAFETY: the function has had this form in every version of the library.
    let unpack: Unpack = unsafe {
        let library = LoadLibraryW(&HSTRING::from(path)).expect("the library can't be loaded");
        std::mem::transmute(GetProcAddress(library, s!("OodleLZ_Decompress")).expect("OodleLZ_Decompress is missing"))
    };
    let (mut input, mut output) = (io::stdin().lock(), io::stdout().lock());
    while let Ok(packed_size) = number(&mut input) {
        let size = number(&mut input).expect("the unpacked size") as usize;
        let mut packed = vec![0; packed_size as usize];
        input.read_exact(&mut packed).expect("the packed bytes");
        let mut out = vec![0; size];
        // SAFETY: both buffers have the sizes that are given.
        let done = unsafe {
            unpack(packed.as_ptr(), packed.len() as isize, out.as_mut_ptr(), size as isize, 1, 0, 0, 0, 0, 0, 0, 0, 0, 3)
        };
        // An empty answer is an error.
        let done = if done == size as isize { size } else { 0 };
        output.write_all(&(done as u32).to_le_bytes()).and_then(|()| output.write_all(&out[..done])).expect("the answer");
        output.flush().expect("the answer");
    }
}
