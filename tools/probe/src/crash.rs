//! Says where the game crashed: the exception, the registers and what looks like return addresses on the stack.
use std::{
    fmt::Write as _,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

use elden_common::{log, module};
use windows::Win32::{
    Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS},
    System::Diagnostics::Debug::{AddVectoredExceptionHandler, EXCEPTION_POINTERS},
};

const FATAL: [u32; 8] =
    [0xC000_0005, 0xC000_001D, 0xC000_0094, 0xC000_00FD, 0xC000_0374, 0xC000_0409, 0xC000_0096, 0x8000_0003];

pub fn watch() {
    // SAFETY: the handler only reads and always passes the exception on.
    unsafe { AddVectoredExceptionHandler(1, Some(on_exception)) };
}

pub fn place(address: usize) -> String {
    match module::module_of(address) {
        Some(m) => {
            let name = module::path_of(m).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            format!("{name}+{:x}", address - m.0 as usize)
        }
        None => format!("{address:x}"),
    }
}

unsafe extern "system" fn on_exception(info: *mut EXCEPTION_POINTERS) -> i32 {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    // SAFETY: Windows hands over valid pointers; the stack of the thread can be read up to its base.
    unsafe {
        let (record, context) = (&*(*info).ExceptionRecord, &*(*info).ContextRecord);
        let code = record.ExceptionCode;
        // One of the user's mods reads where nothing is, and catches that itself.
        if FATAL.contains(&(code.0 as u32)) && place(context.Rip as usize).starts_with("bettercamera") {
            return 0;
        }
        if FATAL.contains(&(code.0 as u32)) && COUNT.fetch_add(1, Relaxed) < 6 {
            let mut text = format!("exception {:x} at {}", code.0, place(context.Rip as usize));
            if code == NTSTATUS(EXCEPTION_ACCESS_VIOLATION.0) {
                let _ = write!(text, " accessing {:x} ({})", record.ExceptionInformation[1], record.ExceptionInformation[0]);
            }
            let c = context;
            let _ = write!(
                text,
                "\n  rax {:x} rbx {:x} rcx {:x} rdx {:x} rsi {:x} rdi {:x} rbp {:x} rsp {:x}\n  r8 {:x} r9 {:x} r10 {:x} r11 {:x} r12 {:x} r13 {:x} r14 {:x} r15 {:x}\n ",
                c.Rax, c.Rbx, c.Rcx, c.Rdx, c.Rsi, c.Rdi, c.Rbp, c.Rsp, c.R8, c.R9, c.R10, c.R11, c.R12, c.R13, c.R14, c.R15
            );
            let end: usize;
            std::arch::asm!("mov {}, gs:[8]", out(reg) end);
            let mut found = 0;
            for at in (c.Rsp as usize..end.min(c.Rsp as usize + 0x4000)).step_by(8) {
                let value = (at as *const usize).read();
                if module::game().is_code(value) || (value > 0x7000_0000_0000 && module::module_of(value).is_some()) {
                    let _ = write!(text, " {}", place(value));
                    found += 1;
                    if found == 40 {
                        break;
                    }
                }
            }
            log!("{text}");
            elden_common::log::flush();
        }
    }
    0
}
