//! `stand MS`: where the main thread is in frames that take longer than that. Every 2 ms it is paused for an instant and its stack
//! copied; the addresses are worked out later, because it might hold a lock.
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
    time::Duration,
};

use elden_common::{log, module};
use windows::Win32::System::{
    Diagnostics::Debug::{CONTEXT, CONTEXT_CONTROL_AMD64, GetThreadContext},
    Threading::{OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME},
};

static LIMIT: AtomicU32 = AtomicU32::new(0);
const WORDS: usize = 4096;
/// Addresses of one stack that are told.
const DEPTH: usize = 14;

/// Whether a call ends right before this address.
fn after_call(address: usize) -> bool {
    // SAFETY: the bytes lie in the code of a loaded module, which `module_of` has just found.
    let b = unsafe { std::slice::from_raw_parts((address - 7) as *const u8, 7) };
    b[2] == 0xe8 || (b[1] == 0xff && b[2] == 0x15) || (b[5] == 0xff && b[6] & 0xf8 == 0xd0) || (b[4] == 0xff && b[5] & 0x38 == 0x10) || (b[1] == 0xff && b[2] & 0xf8 == 0x90)
}

fn places(rip: usize, stack: &[usize]) -> String {
    let mut out = vec![crate::crash::place(rip)];
    let game = module::game();
    for &word in stack {
        let known = game.is_code(word) || (word > 0x10000 && word < 0x8000_0000_0000 && module::module_of(word).is_some());
        if known && after_call(word) {
            let name = crate::crash::place(word).replace("eldenring.exe", "").replace(".dll", "");
            if out.last() != Some(&name) {
                out.push(name);
            }
            if out.len() == DEPTH {
                break;
            }
        }
    }
    out.join(" ")
}

fn work() {
    let mut stack = vec![0usize; WORDS];
    let mut thread = None;
    let mut frame = 0;
    let mut seen: HashMap<String, u32> = HashMap::new();
    let mut longest = 0.0f64;
    loop {
        std::thread::sleep(Duration::from_millis(2));
        let limit = LIMIT.load(Relaxed);
        let (began, ms, id, base) = crate::bench::now();
        if began != frame {
            if !seen.is_empty() {
                let all: u32 = seen.values().sum();
                let mut stacks: Vec<_> = seen.drain().collect();
                stacks.sort_unstable_by_key(|(_, n)| std::cmp::Reverse(*n));
                log!("stand: a frame of {longest:.0} ms and more, looked {all} times");
                for (stack, n) in stacks.iter().take(4) {
                    log!("stand:   {n} x {stack}");
                }
            }
            (frame, longest) = (began, 0.0);
        }
        if limit == 0 || id == 0 || ms < f64::from(limit) || ms > 60_000.0 {
            continue;
        }
        longest = ms;
        // SAFETY: the id belongs to the running main thread; the handle has the rights that are used. Between pausing and going on
        // nothing allocates or takes a lock. The stack is readable from its pointer to its base.
        let found = unsafe {
            let handle = *thread.get_or_insert_with(|| {
                OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, false, id).unwrap_or_default()
            });
            if SuspendThread(handle) == u32::MAX {
                continue;
            }
            let mut context = CONTEXT { ContextFlags: CONTEXT_CONTROL_AMD64, ..Default::default() };
            let mut n = 0;
            if GetThreadContext(handle, &mut context).is_ok() && (context.Rsp as usize) < base {
                n = ((base - context.Rsp as usize) / 8).min(WORDS);
                std::ptr::copy_nonoverlapping(context.Rsp as *const usize, stack.as_mut_ptr(), n);
            }
            ResumeThread(handle);
            (context.Rip as usize, n)
        };
        *seen.entry(places(found.0, &stack[..found.1])).or_default() += 1;
    }
}

pub fn command(limit: u32) -> Result<String, String> {
    if LIMIT.swap(limit, Relaxed) == 0 && limit > 0 {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            std::thread::spawn(work);
        });
    }
    Ok(format!("frames over {limit} ms are looked at"))
}
