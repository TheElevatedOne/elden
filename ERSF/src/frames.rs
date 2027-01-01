//! The game's library for effects (fire, spells, fog, rain, sparks) was built without optimisation and with the compiler's checks for
//! mistakes. Half of its time goes into filling the stack with a pattern before each of its 8,400 functions. This replaces
//! the fill by a few plain stores that write the same, and leaves out the check at the end.
//!
//! FunnyFxrFix does nearly the same. Whoever comes second finds less to do.
use std::{ops::Range, sync::Mutex};

use crate::{log, settings::EFFECTS};
use elden_common::{
    hook::{self, Piece},
    module,
    pattern::{Pattern, find_function},
};
use ersf_core::frames::{FILL, Filler, Frame, LENGTH};

/// The check that nobody wrote over the pattern between a function's variables. It ends with a jump over its work when there is none.
const CHECK_CODE: &str = "48 89 5C 24 08 48 89 6C 24 10 48 89 74 24 18 57 48 83 EC 20 33 DB 48 8B F2 48 8B E9 39 1A 7E";
/// Longer functions don't matter, the fill is nothing against the rest of them.
const LONGEST: usize = 0x4000;
const ROOM: usize = 0x8000;
/// What FunnyFxrFix makes of the end of a fill.
const ALREADY: &str = "48 8B FC B9 ?? ?? ?? ?? B8 CC CC CC CC 66 90";

/// Everything that changes, and what it was before.
struct Work {
    fills: Vec<Piece<LENGTH>>,
    /// The code that the new ones call.
    room: Range<usize>,
    check: Option<Piece<2>>,
    on: bool,
}

/// `None` until it is needed for the first time, and then `Some(None)` if there is nothing to do.
static WORK: Mutex<Option<Option<Work>>> = Mutex::new(None);

fn find() -> Option<Work> {
    let game = module::game();
    let mut places = Pattern::new(FILL).find_all(game);
    // All of them get writable together, so they have to be in one section.
    if let Some(first) = places.first()
        && let Some(section) = game.sections.iter().find(|s| (s.start..s.start + s.size).contains(first))
    {
        places.retain(|at| *at < section.start + section.size);
    }
    // A handful could be something else. The library has thousands.
    if places.len() < 1000 {
        let others = Pattern::new(ALREADY).find_all(game).len();
        if others < 1000 {
            log!("only {} unoptimised functions, they stay as they are", places.len());
        } else {
            log!("another mod has already made {others} functions of the effects faster");
        }
        return None;
    }
    let Some(room) = hook::code_room(places[0], ROOM) else {
        log!("no room for the code of the effects");
        return None;
    };
    let mut filler = Filler::new(room);
    let mut fills = Vec::with_capacity(places.len());
    for at in places {
        let left = (game.base + game.size - at).min(LONGEST);
        // SAFETY: within the game's code.
        let code = unsafe { std::slice::from_raw_parts(at as *const u8, left) };
        if let Some(to) = Frame::read(code).and_then(|f| filler.piece(at, f))
            && let Some(from) = code.first_chunk()
        {
            fills.push(Piece { at, from: *from, to });
        }
    }
    if filler.code.len() > ROOM {
        log!("the code for the effects is too long: {}", filler.code.len());
        return None;
    }
    // SAFETY: our own room, which is large enough and which nobody knows yet.
    unsafe { std::ptr::copy_nonoverlapping(filler.code.as_ptr(), room as *mut u8, filler.code.len()) };
    Some(Work { fills, room: room..room + filler.code.len(), check: check(), on: false })
}

/// The check looks at something only if there is something. Behind that question it now always goes where it goes when there is nothing.
/// Its beginning stays as it is: FunnyFxrFix looks for it, and does nothing without it.
fn check() -> Option<Piece<2>> {
    const QUESTION: usize = 30;
    let at = find_function("the check of the effects", CHECK_CODE)? + QUESTION;
    // SAFETY: within a function that is longer than that.
    let code: [u8; 4] = unsafe { (at as *const [u8; 4]).read() };
    // jle over; mov edi, ebx. In place of the latter: jmp over
    let [0x7E, over @ 3..0x80, 0x8B, 0xFB] = code else {
        log!("the check of the effects looks different, it stays");
        return None;
    };
    Some(Piece { at: at + 2, from: [0x8B, 0xFB], to: [0xEB, over - 2] })
}

impl Work {
    fn change(&self, on: bool) -> Result<usize, String> {
        fn way<const N: usize>(piece: &Piece<N>, on: bool) -> Piece<N> {
            let Piece { at, from, to } = *piece;
            if on { Piece { at, from, to } } else { Piece { at, from: to, to: from } }
        }
        let fills: Vec<_> = self.fills.iter().map(|p| way(p, on)).collect();
        let check: Vec<_> = self.check.iter().map(|p| way(p, on)).collect();
        // SAFETY: each piece does what the other one does, see `ersf_core::frames`. The check has no result and only looks for mistakes.
        unsafe {
            let n = hook::replace_all(&fills, self.room.clone())?;
            hook::replace_all(&check, 0..0)?;
            Ok(n)
        }
    }
}

/// Changes the code to how it should be now.
pub fn apply() {
    let mut work = WORK.lock().unwrap_or_else(|e| e.into_inner());
    let on = EFFECTS.on();
    if work.is_none() && !on {
        return;
    }
    let Some(work) = work.get_or_insert_with(find) else { return };
    if work.on == on {
        return;
    }
    match work.change(on) {
        Ok(n) => {
            work.on = on;
            log!("{n} functions of the effects start {}", if on { "faster" } else { "as before" });
        }
        Err(e) => log!("the effects stay as they are: {e}"),
    }
}
