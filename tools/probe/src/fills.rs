//! `fills`: does to the library for effects what the mod FunnyFxrFix does, so that both orders can be tried: looks for the beginning of the
//! check of the stack and leaves it at once, and takes the filling out of every function that still has it. Says what is there.
use elden_common::{memory, module, pattern::Pattern};

const CHECK: &str = "48 89 5C 24 08 48 89 6C 24 10 48 89 74 24 18 57 48 83 EC 20 33 DB 48 8B F2 48 8B E9 39 1A 7E";
const FILL: &str = "B8 CC CC CC CC F3 AB";

pub fn command(change: bool) -> Result<String, String> {
    let game = module::game();
    let (checks, fills) = (Pattern::new(CHECK).find_all(game), Pattern::new(FILL).find_all(game));
    let found = format!("{} checks, {} fills", checks.len(), fills.len());
    if !change {
        return Ok(found);
    }
    let [check] = checks[..] else { return Ok(format!("{found}: nothing to do without one check")) };
    // SAFETY: what that mod does, which many people use: a `ret` at the start of a function, and two bytes for a `rep stosd`.
    unsafe {
        memory::patch(check, &[0xC3]);
        for at in &fills {
            memory::patch(at + 5, &[0x66, 0x90]);
        }
    }
    Ok(format!("{found}: changed"))
}
