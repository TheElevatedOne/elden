//! `plug MS [KIND]`: tells the game that a device was plugged in, as Windows does, and lets each search for controllers take MS. KIND
//! above 0: the search also finds a controller of that number, which doesn't exist. Answers how often was searched, and on which
//! thread.
use std::{
    ffi::c_void,
    mem::transmute,
    ptr::null_mut,
    sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed},
    time::Duration,
};

use elden_common::hook;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
        UI::WindowsAndMessaging::{SMTO_NORMAL, SendMessageTimeoutW, WM_DEVICECHANGE},
    },
    core::{GUID, s, w},
};

type Callback = unsafe extern "system" fn(*const [u8; 1100], *mut c_void) -> i32;
type Enumerate = unsafe extern "system" fn(*mut c_void, u32, Callback, *mut c_void, u32) -> i32;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static SLOW: AtomicU32 = AtomicU32::new(0);
static KIND: AtomicU32 = AtomicU32::new(0);
/// Searches on the game's main thread, and on others.
static SEARCHES: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

unsafe extern "system" fn enumerate(input: *mut c_void, class: u32, callback: Callback, context: *mut c_void, flags: u32) -> i32 {
    SEARCHES[usize::from(!crate::bench::is_game_thread())].fetch_add(1, Relaxed);
    std::thread::sleep(Duration::from_millis(SLOW.load(Relaxed) as u64));
    // SAFETY: the call that this stands in for, and a device that is as large as its first number says.
    unsafe {
        let result = transmute::<usize, Enumerate>(ORIGINAL.load(Relaxed))(input, class, callback, context, flags);
        let kind = KIND.load(Relaxed);
        if kind > 0 {
            let mut device = [0u8; 1100];
            device[..4].copy_from_slice(&1100u32.to_le_bytes());
            device[4..8].copy_from_slice(&kind.to_le_bytes());
            device[20..24].copy_from_slice(&(0x1234_0000 + kind).to_le_bytes());
            callback(&device, context);
        }
        result
    }
}

fn prepare() -> Option<()> {
    type Create = unsafe extern "system" fn(*mut c_void, u32, *const GUID, *mut *mut c_void, *mut c_void) -> i32;
    const DIRECT_INPUT: GUID = GUID::from_u128(0xBF798031_483A_4DA2_AA99_5D64ED369700);
    if ORIGINAL.load(Relaxed) != 0 {
        return Some(());
    }
    // SAFETY: an object that stays; all of its kind share one table.
    unsafe {
        let create = transmute::<unsafe extern "system" fn() -> isize, Create>(GetProcAddress(GetModuleHandleW(w!("dinput8.dll")).ok()?, s!("DirectInput8Create"))?);
        let mut input = null_mut();
        if create(GetModuleHandleW(None).ok()?.0, 0x800, &DIRECT_INPUT, &mut input, null_mut()) < 0 || input.is_null() {
            return None;
        }
        ORIGINAL.store(input.cast::<*const usize>().read().add(4).read(), Relaxed);
        hook::method(input, 4, enumerate as *const () as usize);
    }
    Some(())
}

pub fn command(slow: u32, kind: u32) -> Result<String, String> {
    #[repr(C)]
    struct Report(u32, u32, u32, GUID, [u16; 2]);
    prepare().ok_or("no DirectInput")?;
    SLOW.store(slow, Relaxed);
    KIND.store(kind, Relaxed);
    let window = HWND(crate::gpu::WINDOW.load(Relaxed) as *mut c_void);
    let report = Report(size_of::<Report>() as u32, 5, 0, GUID::from_u128(0x4D1E55B2_F16F_11CF_88CB_001111000030), [0; 2]);
    // SAFETY: the window reads the report before the call returns.
    unsafe { SendMessageTimeoutW(window, WM_DEVICECHANGE, WPARAM(0x8000), LPARAM(&raw const report as isize), SMTO_NORMAL, 3000, None) };
    std::thread::sleep(Duration::from_millis(1500 + 3 * slow as u64));
    let [main, others] = SEARCHES.each_ref().map(|s| s.swap(0, Relaxed));
    Ok(format!("searched {main} times on the main thread, {others} times elsewhere"))
}
