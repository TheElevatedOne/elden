//! Redirects functions of the game: the first instructions become a jump to our function, and their copy ("the
//! original") continues behind the jump. Works on top of other mods that did the same before.
use std::{
    ffi::c_void,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering::*},
    },
};

use iced_x86::{BlockEncoder, BlockEncoderOptions, Decoder, DecoderOptions, FlowControl, Instruction, InstructionBlock, code_asm::*};
use windows::Win32::{
    Foundation::CloseHandle,
    System::{
        Diagnostics::{
            Debug::{CONTEXT, CONTEXT_CONTROL_AMD64, CONTEXT_FLAGS, CONTEXT_INTEGER_AMD64, GetThreadContext},
            ToolHelp::{CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next},
        },
        Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, VirtualQuery},
        Threading::{GetCurrentProcessId, GetCurrentThreadId, OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_SUSPEND_RESUME},
    },
};

use crate::memory;

const JUMP: usize = 5;
const CHUNK: usize = 0x10000;

/// Room for our code near the game's, so that five bytes are enough to jump there.
struct Room {
    next: usize,
    end: usize,
}

static ROOMS: Mutex<Vec<Room>> = Mutex::new(Vec::new());

/// Where the mod's own code near the game's is, the copied beginnings of functions among it.
pub fn rooms() -> Vec<std::ops::Range<usize>> {
    ROOMS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|r| r.end.saturating_sub(CHUNK)..r.end).collect()
}

fn room(near: usize, size: usize) -> Option<usize> {
    let size = size.next_multiple_of(16);
    let mut rooms = ROOMS.lock().unwrap_or_else(|e| e.into_inner());
    let reach = |r: &Room| r.next.abs_diff(near) < 0x7F00_0000 && r.end.abs_diff(near) < 0x7F00_0000;
    if let Some(r) = rooms.iter_mut().find(|r| r.end - r.next >= size && reach(r)) {
        r.next += size;
        return Some(r.next - size);
    }
    let start = memory::allocate_near(near, CHUNK.max(size))?;
    rooms.push(Room { next: start + size, end: start + CHUNK.max(size) });
    Some(start)
}

/// The whole instructions that cover at least `need` bytes.
fn whole_instructions(target: usize, need: usize) -> Result<(Vec<Instruction>, usize), String> {
    // SAFETY: a function of a loaded module; no function that is worth a hook ends within 32 bytes of a section's end.
    let code = unsafe { std::slice::from_raw_parts(target as *const u8, 32) };
    let mut decoder = Decoder::with_ip(64, code, target as u64, DecoderOptions::NONE);
    let (mut list, mut len) = (Vec::new(), 0);
    while len < need {
        let i = decoder.decode();
        if i.is_invalid() {
            return Err(format!("no instruction at {:x}", target + len));
        }
        len += i.len();
        let ends = matches!(i.flow_control(), FlowControl::Return | FlowControl::UnconditionalBranch | FlowControl::IndirectBranch);
        list.push(i);
        if ends && len < need {
            return Err(format!("the function at {target:x} is only {len} bytes long"));
        }
    }
    Ok((list, len))
}

/// Copies instructions to another place, with everything that is relative to their address corrected.
fn relocate(list: &[Instruction], to: usize) -> Result<Vec<u8>, String> {
    let block = InstructionBlock::new(list, to as u64);
    BlockEncoder::encode(64, block, BlockEncoderOptions::NONE).map(|r| r.code_buffer).map_err(|e| e.to_string())
}

fn absolute_jump(to: usize) -> [u8; 14] {
    let mut code = [0u8; 14];
    code[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    code[6..].copy_from_slice(&(to as u64).to_le_bytes());
    code
}

/// The jump that takes the place of the first `len` bytes at `target`.
struct Jump {
    target: usize,
    len: usize,
    code: [u8; 32],
}

impl Jump {
    fn new(target: usize, len: usize, to: usize) -> Result<Self, String> {
        let offset = i32::try_from(to.wrapping_sub(target + JUMP) as i64).map_err(|_| "our code is out of reach")?;
        let mut code = [0xCC; 32];
        code[0] = 0xE9;
        code[1..JUMP].copy_from_slice(&offset.to_le_bytes());
        if len > code.len() { Err("the replaced instructions are too long".into()) } else { Ok(Self { target, len, code }) }
    }
}

/// Writes them while no other thread is running, unless one is right in the middle of the replaced instructions.
fn write_jumps(all: &[Jump]) -> Result<(), String> {
    for _ in 0..50 {
        let threads = Suspended::all();
        if !threads.any(|at| all.iter().any(|j| (j.target + 1..j.target + j.len).contains(&at))) {
            // SAFETY: nobody runs there, and the bytes are valid jumps.
            let ok = all.iter().all(|j| unsafe { memory::patch(j.target, &j.code[..j.len]) });
            drop(threads);
            return if ok { Ok(()) } else { Err("the code can't be written".into()) };
        }
        drop(threads);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    Err("a thread never leaves the function".into())
}

/// Room for `size` bytes of code of our own within reach of a 32-bit jump from `near`.
pub fn code_room(near: usize, size: usize) -> Option<usize> {
    room(near, size)
}

/// A piece of code, and what takes its place.
pub struct Piece<const N: usize> {
    pub at: usize,
    pub from: [u8; N],
    pub to: [u8; N],
}

/// Replaces many pieces of code, sorted by address, at once: they get writable together and no other thread is within one of
/// them, or in `called`, code that returns into them. What isn't as expected stays, somebody else changed it. Says how many were
/// replaced.
///
/// # Safety
/// The bytes must make sense where they go, and all must lie in the same section of the module.
pub unsafe fn replace_all<const N: usize>(pieces: &[Piece<N>], called: std::ops::Range<usize>) -> Result<usize, String> {
    let (Some(first), Some(last)) = (pieces.first(), pieces.last()) else { return Ok(0) };
    let (start, size) = (first.at, last.at + N - first.at);
    for _ in 0..500 {
        let threads = Suspended::all();
        let inside = |at: usize| pieces[..pieces.partition_point(|p| p.at < at)].last().is_some_and(|p| at < p.at + N);
        if !threads.any(|at| called.contains(&at) || inside(at)) {
            // SAFETY: nobody runs there, and the caller says that the bytes are right.
            let done = unsafe {
                let expected = pieces.iter().filter(|p| (p.at as *const [u8; N]).read() == p.from);
                memory::patch_many(start, size, expected.map(|p| (p.at, p.to)))
            };
            drop(threads);
            return done.ok_or("the code can't be written".into());
        }
        drop(threads);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    Err("a thread never leaves the code".into())
}

/// Every other thread of the process, stopped until this is dropped. Nothing may be allocated meanwhile: a stopped
/// thread may hold the heap's lock. So the list is made first, and nothing else happens while they are stopped.
struct Suspended(Vec<(windows::Win32::Foundation::HANDLE, u32)>);

/// CONTEXT has to begin at a multiple of 16.
#[repr(align(16))]
struct Aligned(CONTEXT);

/// A thread that stands still.
pub struct Stopped<'a> {
    pub number: u32,
    /// What it does next.
    pub at: usize,
    /// The registers that every function has to leave as they were.
    pub registers: [usize; 8],
    /// The part of its stack that is in use, the newest first.
    pub stack: &'a [usize],
}

/// Stops all other threads, shows them to `look` one by one, and calls `then` before they go on. False, without `then`, if not all of
/// them could be looked at.
///
/// Neither function may allocate anything or wait for a lock: a stopped thread may have it.
pub fn look_at_threads(mut look: impl FnMut(&Stopped), then: impl FnOnce()) -> bool {
    let threads = Suspended::all();
    let all = threads.0.len() < threads.0.capacity()
        && threads.0.iter().all(|(thread, number)| {
            let flags = CONTEXT_FLAGS(CONTEXT_CONTROL_AMD64.0 | CONTEXT_INTEGER_AMD64.0);
            let mut context = Aligned(CONTEXT { ContextFlags: flags, ..Default::default() });
            // SAFETY: the thread is stopped and the context is aligned.
            if unsafe { GetThreadContext(*thread, &mut context.0) }.is_err() {
                return false;
            }
            let c = &context.0;
            let (from, mut about) = (c.Rsp as usize & !7, MEMORY_BASIC_INFORMATION::default());
            // SAFETY: a plain question. The stack is there from its newest part up to its beginning, and its thread stands still.
            let stack = unsafe {
                let known = VirtualQuery(Some(from as *const c_void), &mut about, size_of_val(&about)) != 0 && about.State == MEM_COMMIT;
                let end = if known { about.BaseAddress as usize + about.RegionSize } else { from };
                std::slice::from_raw_parts(from as *const usize, (end - from) / 8)
            };
            let registers = [c.Rbx, c.Rbp, c.Rsi, c.Rdi, c.R12, c.R13, c.R14, c.R15].map(|r| r as usize);
            look(&Stopped { number: *number, at: c.Rip as usize, registers, stack });
            true
        });
    if all {
        then();
    }
    drop(threads);
    all
}

impl Suspended {
    fn all() -> Self {
        let mut threads = Vec::with_capacity(512);
        // SAFETY: plain calls with valid arguments.
        unsafe {
            let (process, own) = (GetCurrentProcessId(), GetCurrentThreadId());
            if let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) {
                let mut entry = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
                let mut more = Thread32First(snapshot, &mut entry).is_ok();
                while more {
                    if entry.th32OwnerProcessID == process && entry.th32ThreadID != own && threads.len() < 512 {
                        let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT;
                        if let Ok(handle) = OpenThread(access, false, entry.th32ThreadID) {
                            threads.push((handle, entry.th32ThreadID));
                        }
                    }
                    more = Thread32Next(snapshot, &mut entry).is_ok();
                }
                let _ = CloseHandle(snapshot);
            }
            for (thread, _) in &threads {
                SuspendThread(*thread);
            }
        }
        Self(threads)
    }

    fn any(&self, stands: impl Fn(usize) -> bool) -> bool {
        self.0.iter().any(|(thread, _)| {
            let mut context = Aligned(CONTEXT { ContextFlags: CONTEXT_CONTROL_AMD64, ..Default::default() });
            // SAFETY: the thread is stopped and the context is aligned.
            unsafe { GetThreadContext(*thread, &mut context.0) }.is_ok() && stands(context.0.Rip as usize)
        })
    }
}

impl Drop for Suspended {
    fn drop(&mut self) {
        for (thread, _) in &self.0 {
            // SAFETY: handles opened above.
            unsafe {
                ResumeThread(*thread);
                let _ = CloseHandle(*thread);
            }
        }
    }
}

/// Redirects a function to `detour`, which must have the same signature. Returns the address that runs the original.
///
/// # Safety
/// `target` must be the start of a function, and `detour` must stay loaded.
pub unsafe fn function(target: usize, detour: usize) -> Result<usize, String> {
    let original = AtomicUsize::new(0);
    // SAFETY: as promised by the caller.
    unsafe { function_into(target, detour, &original) }?;
    Ok(original.load(Relaxed))
}

/// The same, with the address of the original written to `original` before the first call can come.
///
/// # Safety
/// As above.
pub unsafe fn function_into(target: usize, detour: usize, original: &AtomicUsize) -> Result<(), String> {
    write_jumps(&[prepare(target, detour, original)?])
}

/// The same for several functions, while which the other threads have to stand still only once. All of them are replaced or none.
///
/// # Safety
/// As above.
pub unsafe fn functions_into(all: &[(usize, usize, &AtomicUsize)]) -> Result<(), String> {
    let jumps: Result<Vec<_>, _> = all.iter().map(|(target, detour, original)| prepare(*target, *detour, original)).collect();
    write_jumps(&jumps?)
}

/// Makes everything but the jump.
fn prepare(target: usize, detour: usize, original: &AtomicUsize) -> Result<Jump, String> {
    let (list, len) = whole_instructions(target, JUMP)?;
    let at = room(target, 14 + 128).ok_or("no free memory near the game's code")?;
    let copy = at + 16;
    let mut code = relocate(&list, copy)?;
    code.extend(absolute_jump(target + len));
    if code.len() > 126 {
        return Err("the copied instructions are too long".into());
    }
    // SAFETY: our own memory.
    unsafe {
        memory::patch(at, &absolute_jump(detour));
        memory::patch(copy, &code);
    }
    original.store(copy, Release);
    Jump::new(target, len, at)
}

/// The registers at a place in the middle of a function. Changes are taken over.
#[repr(C)]
pub struct Registers {
    pub xmm: [[f32; 4]; 16],
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
    pub flags: u64,
}

impl Registers {
    /// The stack pointer at that place.
    pub fn stack(&self) -> usize {
        std::ptr::from_ref(self) as usize + size_of::<Self>() + ABOVE
    }
}

/// Between the saved registers and the game's own stack: a word for `branch`, and what lies below the stack pointer.
const ABOVE: usize = 8 + 128;

/// Calls `callback` each time the game reaches `target`, which can be any instruction, then goes on with the game's
/// code.
///
/// # Safety
/// No jump of the game may lead into the five bytes behind `target`.
pub unsafe fn place(target: usize, callback: unsafe extern "system" fn(&mut Registers)) -> Result<(), String> {
    call_out(target, callback as usize, false)
}

/// The same, but the callback says where to go on: 0 means here, anything else is an address. There `rax` is undefined.
///
/// # Safety
/// As above, and the code at the other address must find everything as it expects.
pub unsafe fn branch(target: usize, callback: unsafe extern "system" fn(&mut Registers) -> usize) -> Result<(), String> {
    call_out(target, callback as usize, true)
}

fn call_out(target: usize, callback: usize, branches: bool) -> Result<(), String> {
    let (list, len) = whole_instructions(target, JUMP)?;
    let at = room(target, 512).ok_or("no free memory near the game's code")?;
    let build = || -> Result<Vec<u8>, IcedError> {
        let mut a = CodeAssembler::new(64)?;
        let mut here = a.create_label();
        a.lea(rsp, rsp - ABOVE as i32)?; // (the red zone isn't used on Windows, but Wine's own code may)
        a.pushfq()?;
        for r in [rax, rcx, rdx, rbx, rbp, rsi, rdi, r8, r9, r10, r11, r12, r13, r14, r15] {
            a.push(r)?;
        }
        a.sub(rsp, 256)?;
        let all = [xmm0, xmm1, xmm2, xmm3, xmm4, xmm5, xmm6, xmm7, xmm8, xmm9, xmm10, xmm11, xmm12, xmm13, xmm14, xmm15];
        for (i, x) in all.into_iter().enumerate() {
            a.movups(xmmword_ptr(rsp + i as i32 * 16), x)?;
        }
        a.mov(rcx, rsp)?;
        a.mov(rbp, rsp)?;
        a.and(rsp, -16)?;
        a.sub(rsp, 32)?;
        a.mov(rax, callback as u64)?;
        a.call(rax)?;
        a.mov(rsp, rbp)?;
        if branches {
            a.mov(qword_ptr(rsp + size_of::<Registers>() as i32), rax)?;
        }
        for (i, x) in all.into_iter().enumerate() {
            a.movups(x, xmmword_ptr(rsp + i as i32 * 16))?;
        }
        a.add(rsp, 256)?;
        for r in [r15, r14, r13, r12, r11, r10, r9, r8, rdi, rsi, rbp, rbx, rdx, rcx, rax] {
            a.pop(r)?;
        }
        a.popfq()?;
        if branches {
            // Nothing here changes the flags, which the game's next instruction may look at.
            a.xchg(qword_ptr(rsp), rcx)?;
            a.jrcxz(here)?;
            a.mov(rax, rcx)?;
            a.pop(rcx)?;
            a.lea(rsp, rsp + 128)?;
            a.jmp(rax)?;
            a.set_label(&mut here)?;
            a.pop(rcx)?;
            a.lea(rsp, rsp + 128)?;
        } else {
            a.lea(rsp, rsp + ABOVE as i32)?;
        }
        a.assemble(at as u64)
    };
    let mut code = build().map_err(|e| e.to_string())?;
    code.extend(relocate(&list, at + code.len())?);
    code.extend(absolute_jump(target + len));
    if code.len() > 512 {
        return Err("the copied instructions are too long".into());
    }
    // SAFETY: our own memory.
    unsafe { memory::patch(at, &code) };
    write_jumps(&[Jump::new(target, len, at)?])
}

/// Replaces an entry of an object's function table, for all objects of that class. Returns the original.
///
/// # Safety
/// `object` must be a live object with a function table of at least `index + 1` entries.
pub unsafe fn method(object: *const c_void, index: usize, detour: usize) -> Option<usize> {
    unsafe {
        let table = object.cast::<*mut usize>().read();
        table_entry(table as usize, index, detour)
    }
}

/// The same for a function table found by class name.
///
/// # Safety
/// As above.
pub unsafe fn table_entry(table: usize, index: usize, detour: usize) -> Option<usize> {
    unsafe {
        let slot = (table as *mut usize).add(index);
        let original = slot.read();
        if original == detour {
            return None;
        }
        memory::patch(slot as usize, &(detour as u64).to_le_bytes()).then_some(original)
    }
}
