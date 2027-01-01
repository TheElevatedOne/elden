//! The limit of the frame rate. The game itself knows only 60 frames per second (and 30 for some films), and waits for each one from
//! the end of the last wait, so every late frame moves the ones after it. Here any rate is possible, the one of the display by
//! itself, and frames begin on an even beat.
use std::{
    cell::RefCell,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
    time::{Duration, Instant},
};

use elden_common::{
    config::Kind,
    hook::{self, Registers},
    log, module,
    pattern::Pattern,
};
use ersf_core::limit::{Asks, Beat, Early, real_rate};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::Gdi::{
            DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW,
            MonitorFromWindow,
        },
        System::Threading::GetCurrentProcessId,
        UI::WindowsAndMessaging::{EnumWindows, GetClientRect, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible},
    },
    core::{BOOL, PCWSTR},
};

use crate::settings::LIMIT;

/// In the flipper: which rate the game wants. 2 and 5 are 60, what it runs with.
const RATE: usize = 0x0C;
const SIXTY: [u32; 2] = [2, 5];
/// It wants 30 for the next frame.
const SLOW: usize = 0x16;
/// How many seconds a frame lasts.
const TIME: usize = 0x1C;

/// In full screen the game asks for a display mode with 60 pictures per second. Other mods look for these two instructions and
/// complain when they are gone, so they stay, and what they wrote is replaced right after them.
const MODE: &str = "C7 45 EF 3C 00 00 00 C7 45 F3 01 00 00 00";
const MODE_LEN: usize = 14;
/// Where they write to, from rbp.
const MODE_RATE: u64 = 0x11;

pub const GAME: usize = 0;
pub const DISPLAY: usize = 1;

/// Pictures per second of the display that shows the game, 0 as long as nobody knows.
static SHOWN: AtomicU32 = AtomicU32::new(0);

struct Pace {
    begin: Instant,
    beat: Beat,
    early: Early,
}

thread_local! {
    static PACE: RefCell<Pace> = RefCell::new(Pace { begin: Instant::now(), beat: Beat::default(), early: Early::new() });
}

unsafe extern "system" fn any_rate(registers: &mut Registers) {
    if LIMIT.index() != GAME {
        // SAFETY: the display mode in the game's frame, which it has just begun to fill in. 0 leaves the choice to the system.
        unsafe { ((registers.rbp - MODE_RATE) as *mut u32).write_unaligned(0) };
    }
}

pub fn start() {
    if let [at] = Pattern::new(MODE).find_all(module::game())[..] {
        // SAFETY: whole instructions follow there, and nothing jumps between them.
        if let Err(e) = unsafe { hook::place(at + MODE_LEN, any_rate) } {
            log!("full screen stays at 60 pictures per second: {e}");
        }
    }
    std::thread::spawn(|| {
        let (mut asks, mut last) = (Asks::default(), None);
        loop {
            if LIMIT.index() == DISPLAY {
                let sight = Sight::now();
                // Whoever changes the mode of the display by hand leaves the game for that, and comes back.
                if asks.due(last.as_ref() != Some(&sight)) {
                    let rate = sight.rate();
                    if SHOWN.swap(rate, Relaxed) != rate {
                        log!("the display shows {rate} pictures per second");
                    }
                }
                last = Some(sight);
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

/// How long a frame lasts. None: as the game does it.
///
/// # Safety
/// The living flipper.
pub unsafe fn time(flipper: *const u8) -> Option<Duration> {
    // SAFETY: as promised.
    let (wanted, slow) = unsafe { (flipper.add(RATE).cast::<u32>().read(), *flipper.add(SLOW) != 0) };
    if slow || !SIXTY.contains(&wanted) {
        return None;
    }
    let rate = match LIMIT.index() {
        GAME => return None,
        DISPLAY => real_rate(SHOWN.load(Relaxed)),
        i => match LIMIT.kind {
            Kind::Choice(rates) => rates[i].0.parse().unwrap_or(0.0),
            _ => return None,
        },
    };
    (rate >= 24.0).then(|| Duration::from_secs_f64(1.0 / rate))
}

/// Waits until the next frame is meant to begin.
pub fn wait(time: Duration) {
    PACE.with_borrow_mut(|pace| {
        let next = pace.begin + pace.beat.next(pace.begin.elapsed(), time);
        loop {
            let left = next.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match pace.early.sleep(left) {
                Some(long) => {
                    let begin = Instant::now();
                    std::thread::sleep(long);
                    pace.early.slept(long, begin.elapsed());
                }
                None => std::hint::spin_loop(),
            }
        }
    });
}

/// Tells the game how long its frames are.
///
/// # Safety
/// The living flipper.
pub unsafe fn tell(flipper: *mut u8, time: Duration) {
    // SAFETY: as promised.
    unsafe { flipper.add(TIME).cast::<f32>().write(time.as_secs_f32()) };
}

/// This frame wasn't waited for.
pub fn forget() {
    PACE.with_borrow_mut(|pace| pace.beat.forget());
}

/// The game's window and the display it is on, as far as that is quickly asked for.
#[derive(PartialEq)]
struct Sight {
    window: HWND,
    size: [i32; 2],
    in_front: bool,
    display: HMONITOR,
    area: RECT,
    name: [u16; 32],
}

impl Sight {
    fn now() -> Self {
        struct Largest(HWND, [i32; 2]);
        unsafe extern "system" fn look(window: HWND, largest: LPARAM) -> BOOL {
            // SAFETY: plain calls with the window that the system hands over, and the struct from below.
            unsafe {
                let largest = &mut *(largest.0 as *mut Largest);
                let (mut owner, mut area) = (0, RECT::default());
                GetWindowThreadProcessId(window, Some(&mut owner));
                if owner == GetCurrentProcessId() && IsWindowVisible(window).as_bool() && GetClientRect(window, &mut area).is_ok() {
                    let pixels = |s: [i32; 2]| i64::from(s[0]) * i64::from(s[1]);
                    if pixels([area.right, area.bottom]) > pixels(largest.1) {
                        *largest = Largest(window, [area.right, area.bottom]);
                    }
                }
            }
            true.into()
        }
        let mut largest = Largest(HWND::default(), [0; 2]);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: plain calls; the struct says how large it is.
        unsafe {
            let _ = EnumWindows(Some(look), LPARAM(&raw mut largest as isize));
            let Largest(window, size) = largest;
            let display = if window.is_invalid() { HMONITOR::default() } else { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
            if !display.is_invalid() && !GetMonitorInfoW(display, &mut info.monitorInfo).as_bool() {
                info.szDevice = [0; 32];
            }
            let in_front = !window.is_invalid() && GetForegroundWindow() == window;
            Self { window, size, in_front, display, area: info.monitorInfo.rcMonitor, name: info.szDevice }
        }
    }

    /// Pictures per second of that display, or of the main one if it isn't known. 0: the system doesn't say.
    fn rate(&self) -> u32 {
        let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        let name = if self.name[0] != 0 { PCWSTR(self.name.as_ptr()) } else { PCWSTR::null() };
        // SAFETY: a plain call; the struct says how large it is, and the name ends with a 0.
        if unsafe { EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool() { mode.dmDisplayFrequency } else { 0 }
    }
}
