//! The game says how far each pixel moved only for the player. Without that, antialiasing over several frames smears
//! plants, animals and enemies. This changes the shaders themselves, in the readable form that Microsoft's compiler can
//! print and read again:
//!
//! - The vertex shader does its whole work twice. The second time it uses the time, the bones and the camera of the frame
//!   before, and only its position is kept.
//! - The pixel shader gets both positions and writes the difference into one more target.
//!
//! The picture itself stays the same, because the first run is untouched.
use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
};

mod water;
pub use water::water;

/// The rows that carry the two positions from one shader to the other. The game's shaders use the first dozen at most.
const ROW: u32 = 20;
/// The new target.
pub const TARGET: u32 = 5;

/// Constant buffers by register.
const INSTANCES: u32 = 4;
const BONES: u32 = 5;
const MORE_BONES: u32 = 12;
const SPEED_TREE_WIND: u32 = 13;
const SCENE: u32 = 8;
const PER_FRAME: u32 = 9;
/// `cbPerFrame`: this row holds the time and, two places further, how long the frame took.
const TIME_ROW: u32 = 27;

/// Rows of `cbSceneParam`: camera position and view-projection matrix, now and in the frame before.
fn row_before(row: u32) -> u32 {
    match row {
        3 => 28,
        24..=27 => row + 5,
        other => other,
    }
}

/// `sSpeedTreeWind` has 17 rows. Its ten clocks, and the ten unused places where the mod leaves how far each went since the
/// frame before (row, column).
pub const TREE_ROWS: u32 = 17;
pub const TREE_CLOCKS: [(u32, u32); 10] =
    [(2, 0), (4, 0), (6, 0), (8, 0), (8, 3), (10, 1), (11, 0), (11, 3), (13, 1), (14, 0)];
pub const TREE_SPARE: [(u32, u32); 10] =
    [(3, 3), (5, 3), (7, 3), (10, 2), (10, 3), (13, 2), (13, 3), (15, 1), (15, 2), (15, 3)];

/// What the game tells about each thing it draws has 13 rows. This one begins with the number of its first bone. The third
/// and the fourth place are unused; the mod puts `MARK` there if the thing moved, and the number of its first bone of the
/// frame before in a buffer of its own.
const INSTANCE_ROWS: u32 = 13;
pub const INSTANCE_ROW: u32 = 4;
pub const MARK: u32 = 0x4D4F_5645;
/// Where that buffer is bound: `register(t0, space100)`. A bone has three rows of 16 bytes, like in the game's.
pub const SPACE: u32 = 100;

/// A shader in LLVM's text form, taken apart.
struct Shader<'a> {
    /// Everything up to and with the line that begins the function.
    head: Vec<&'a str>,
    body: Vec<&'a str>,
    /// Everything from the closing brace on, without the notes that are made anew.
    tail: Vec<String>,
    notes: HashMap<u32, String>,
    next_note: u32,
}

fn number(text: &str) -> Option<u32> {
    text.trim().parse().ok()
}

impl<'a> Shader<'a> {
    fn read(text: &'a str) -> Result<Self, String> {
        let lines: Vec<&str> = text.lines().collect();
        let mut starts = lines.iter().enumerate().filter(|(_, l)| l.starts_with("define "));
        let start = starts.next().ok_or("no function")?.0;
        if starts.next().is_some() {
            return Err("more than one function".into());
        }
        let end = start + lines[start..].iter().position(|l| *l == "}").ok_or("the function has no end")?;
        let mut notes = HashMap::new();
        for line in &lines[end..] {
            if let Some((id, rest)) = line.strip_prefix('!').and_then(|l| l.split_once(" = ")) {
                if let Some(id) = number(id) {
                    notes.insert(id, rest.to_owned());
                }
            }
        }
        // It lists which output depends on which input. It isn't true anymore, and nobody needs it.
        let tail = lines[end..].iter().filter(|l| !l.starts_with("!dx.viewIdState")).map(|l| (*l).to_owned()).collect();
        let next_note = notes.keys().max().map_or(0, |m| m + 1);
        Ok(Self { head: lines[..=start].to_vec(), body: lines[start + 1..end].to_vec(), tail, notes, next_note })
    }

    /// The numbers of the notes a note refers to, in order; None for `null`.
    fn refers(&self, note: u32) -> Vec<Option<u32>> {
        let text = self.notes.get(&note).map_or("", String::as_str);
        let inner = text.split_once('{').and_then(|(_, r)| r.rsplit_once('}')).map_or("", |(i, _)| i);
        inner.split(", ").map(|p| p.trim().strip_prefix('!').and_then(number)).collect()
    }

    /// The notes that list the shader's inputs and outputs.
    fn signatures(&self) -> Result<[u32; 2], String> {
        let entry = self.tail.iter().find_map(|l| l.strip_prefix("!dx.entryPoints = !{!")).ok_or("no entry point")?;
        let entry = number(entry.trim_end_matches('}')).ok_or("the entry point isn't readable")?;
        let signature = *self.refers(entry).get(2).ok_or("the entry point is too short")?;
        let lists = self.refers(signature.ok_or("the shader has no inputs and outputs")?);
        match lists[..] {
            [Some(inputs), Some(outputs), ..] => Ok([inputs, outputs]),
            _ => Err("inputs or outputs are missing".into()),
        }
    }

    /// The elements of such a list, as the text of their notes.
    fn elements(&self, list: u32) -> Vec<&str> {
        self.refers(list).into_iter().flatten().filter_map(|n| self.notes.get(&n)).map(String::as_str).collect()
    }

    fn add_note(&mut self, text: String) -> u32 {
        let id = self.next_note;
        self.next_note += 1;
        self.tail.push(format!("!{id} = {text}"));
        self.notes.insert(id, text);
        id
    }

    /// Puts an element at the end of a list and returns its number there. All have four numbers.
    fn add_element(&mut self, list: u32, name: &str, index: u32, kind: u32, blend: u32, row: u32) -> u32 {
        let id = self.elements(list).len() as u32;
        let index = self.add_note(format!("!{{i32 {index}}}"));
        let all = self.add_note("!{i32 3, i32 15}".into());
        let element = self.add_note(format!(
            "!{{i32 {id}, !\"{name}\", i8 9, i8 {kind}, !{index}, i8 {blend}, i32 1, i8 4, i32 {row}, i8 0, !{all}}}"
        ));
        self.append(list, element);
        id
    }

    /// Adds a buffer for reading and returns its number in the list of those.
    fn add_buffer(&mut self, space: u32) -> Result<usize, String> {
        let all = self.tail.iter().find_map(|l| l.strip_prefix("!dx.resources = !{!")).ok_or("the shader has no resources")?;
        let all = number(all.trim_end_matches('}')).ok_or("the resources aren't readable")?;
        let list = self.refers(all).first().copied().flatten().ok_or("the shader reads no buffers")?;
        if !self.elements(list).iter().any(|e| e.contains("%struct.ByteAddressBuffer* undef")) {
            return Err("the shader reads no plain buffer".into());
        }
        let id = self.elements(list).len();
        let new = self.add_note(format!(
            "!{{i32 {id}, %struct.ByteAddressBuffer* undef, !\"\", i32 {space}, i32 0, i32 1, i32 11, i32 0, null}}"
        ));
        self.append(list, new);
        Ok(id)
    }

    /// Puts a note at the end of a list.
    fn append(&mut self, list: u32, note: u32) {
        let old = self.notes[&list].clone();
        let new = format!("{}, !{note}}}", old.trim_end().trim_end_matches('}'));
        let line = format!("!{list} = {old}");
        for l in &mut self.tail {
            if *l == line {
                *l = format!("!{list} = {new}");
            }
        }
        self.notes.insert(list, new);
    }

    fn declare(&mut self, start: &str, line: &str) {
        let known = self.head.iter().any(|l| l.starts_with(start)) || self.tail.iter().any(|l| l.starts_with(start));
        if !known {
            self.tail.insert(1, line.to_owned());
        }
    }

    fn write(&self, body: &str) -> String {
        let mut out = self.head.join("\n");
        out.push('\n');
        out.push_str(body);
        out.push_str(&self.tail.join("\n"));
        out.push('\n');
        out
    }
}

/// The name a line of code gives to its result.
fn result(line: &str) -> Option<&str> {
    let (name, _) = line.trim_start().split_once(" = ")?;
    name.strip_prefix('%').filter(|n| n.bytes().all(in_name))
}

fn in_name(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'$')
}

/// The label that a line sets. Without a name they are only mentioned in a remark.
fn label(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix("; <label>:") {
        return rest.split(|c: char| !c.is_ascii_digit()).next();
    }
    let (name, rest) = line.split_once(':')?;
    let real = !name.is_empty() && name.bytes().all(in_name) && (rest.is_empty() || rest.starts_with(' '));
    real.then_some(name)
}

/// What stands between the brackets of a call of one of the shader's basic operations.
fn arguments<'a>(line: &'a str, operation: &str) -> Option<Vec<&'a str>> {
    let at = line.find(operation)?;
    let inner = line[at..].split_once('(')?.1;
    Some(inner.split_once(')')?.0.split(", ").collect())
}

/// The last word of an argument: `i32 24` gives `24`, `%dx.types.Handle %8` gives `%8`.
fn value(argument: &str) -> &str {
    argument.rsplit(' ').next().unwrap_or_default()
}

/// Gives every name of the function that is in a line its second form.
fn renamed(line: &str, names: &HashSet<&str>) -> String {
    let code = line.split("  ;").next().unwrap_or(line);
    let mut out = String::with_capacity(code.len() + 16);
    let mut rest = code;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..=at]);
        rest = &rest[at + 1..];
        let end = rest.bytes().position(|b| !in_name(b)).unwrap_or(rest.len());
        let name = &rest[..end];
        if name == "0" {
            out.push_str("before");
        } else {
            if names.contains(name) {
                out.push_str("b.");
            }
            out.push_str(name);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Whether the shader moves things by itself, in a way that `vertex` can repeat for the frame before.
pub fn moves(text: &str) -> bool {
    let Ok(shader) = Shader::read(text) else { return false };
    let handles = handles(&shader.body);
    shader.body.iter().any(|l| {
        arguments(l, "@dx.op.cbufferLoadLegacy.f32(").is_some_and(|a| {
            let register = a.get(1).and_then(|h| handles.get(value(h)));
            register == Some(&SPEED_TREE_WIND) || register == Some(&PER_FRAME) && number(value(a[2])) == Some(TIME_ROW)
        })
    })
}

/// The constant buffers a function uses: the name it has for each, and the register.
fn handles<'a>(body: &[&'a str]) -> HashMap<&'a str, u32> {
    body.iter()
        .filter_map(|l| {
            let a = arguments(l, "@dx.op.createHandle(")?;
            let name = l.trim_start().split(' ').next()?;
            (value(a.get(1)?) == "2").then_some((name, number(value(a.get(3)?))?))
        })
        .collect()
}

/// The vertex shader: gives the position twice more, as it is and as it was in the frame before. With `bones`, that is
/// where the thing's bones were then, and only things with `MARK` have a position in the frame before.
pub fn vertex(text: &str, bones: bool) -> Result<String, String> {
    let mut shader = Shader::read(text)?;
    let [_, outputs] = shader.signatures()?;
    let position = shader
        .elements(outputs)
        .iter()
        .position(|e| e.contains("!\"SV_Position\""))
        .ok_or("the shader has no position")?
        .to_string();
    let now = shader.add_element(outputs, "MOTION", 0, 0, 2, ROW);
    let before = shader.add_element(outputs, "MOTION", 1, 0, 2, ROW + 1);

    let body = shader.body.clone();
    let handles = handles(&body);
    let names: HashSet<&str> = body.iter().filter_map(|l| result(l).or_else(|| label(l))).collect();
    // How each name is made, to find out which row is meant.
    let made: HashMap<&str, &str> = body.iter().filter_map(|l| Some((result(l)?, l.trim_start().split_once(" = ")?.1))).collect();
    let row_in = |row: &str, rows: u32| -> Option<(String, u32)> {
        let name = row.strip_prefix('%')?;
        let code = made.get(name)?.split("  ;").next()?.trim_end();
        let mut words = code.split([' ', ',']).filter(|w| !w.is_empty());
        let operation = words.next()?;
        let mut operands = words.filter(|w| w.starts_with('%') || w.parse::<u32>().is_ok());
        let (a, b) = (operands.next()?, operands.next()?);
        match (operation, number(b)) {
            ("mul", Some(n)) if n == rows => Some((row.to_owned(), 0)),
            ("add" | "or", Some(k)) if k < rows => Some((a.to_owned(), k)),
            _ => None,
        }
    };

    let mut first = String::new();
    let mut second = String::from("\nbefore:\n");
    // Loads of the second run whose parts have to be corrected.
    let mut times: HashSet<&str> = HashSet::new();
    let mut winds: HashMap<&str, (String, String, u32)> = HashMap::new();
    // Loads of the thing's data and of its bones, and what they lead to.
    let mut things: HashSet<&str> = HashSet::new();
    let mut past: HashSet<&str> = HashSet::new();
    let mut thing: Option<&str> = None;
    if bones {
        let id = shader.add_buffer(SPACE)?;
        let _ = writeln!(second, "  %past = call %dx.types.Handle @dx.op.createHandle(i32 57, i8 0, i32 {id}, i32 0, i1 false)");
    }
    let mut found = false;
    let mut reserved = String::new();
    let mut extra = 0;

    for line in body.iter().copied() {
        // First run.
        if line.trim() == "ret void" {
            first.push_str("  br label %before\n");
        } else {
            first.push_str(line);
            first.push('\n');
        }
        let store = arguments(line, "@dx.op.storeOutput.");
        if let Some(a) = &store {
            if value(a[1]) == position {
                let changed = line.replacen(&format!("i32 5, i32 {position}, "), &format!("i32 5, i32 {now}, "), 1);
                let _ = writeln!(first, "{changed}");
            }
        }

        // Second run.
        if let Some(name) = label(line) {
            let _ = writeln!(second, "\nb.{name}:");
            continue;
        }
        if line.trim_start().starts_with(';') || line.trim().is_empty() {
            continue;
        }
        if let Some(a) = &store {
            if value(a[1]) == position {
                let changed = line.replacen(&format!("i32 5, i32 {position}, "), &format!("i32 5, i32 {before}, "), 1);
                let changed = renamed(&changed, &names);
                // Behind the camera is where things are that have no past.
                if let (true, Some((start, w))) = (bones, changed.rsplit_once(", float ").filter(|_| value(a[3]) == "3")) {
                    let w = w.trim_end_matches(')');
                    let _ = writeln!(second, "  %y.{extra} = load i32, i32* %marked, align 4");
                    let _ = writeln!(second, "  %x.{extra} = icmp ne i32 %y.{extra}, 0");
                    let _ = writeln!(second, "  %w.{extra} = select i1 %x.{extra}, float {w}, float -1.000000e+00");
                    let _ = writeln!(second, "{start}, float %w.{extra})");
                    extra += 1;
                } else {
                    let _ = writeln!(second, "{changed}");
                }
            }
            continue;
        }
        if line.contains(" = alloca ") {
            let _ = writeln!(reserved, "{}", renamed(line, &names));
            continue;
        }
        if let (Some(a), Some(name)) = (arguments(line, "@dx.op.cbufferLoadLegacy.f32("), result(line)) {
            let (handle, row) = (value(a[1]), value(a[2]));
            match (handles.get(handle), number(row)) {
                (Some(&SCENE), Some(r)) if row_before(r) != r => {
                    found |= r != 3;
                    let changed = line.replacen(&format!("i32 {r})"), &format!("i32 {})", row_before(r)), 1);
                    let _ = writeln!(second, "{}", renamed(&changed, &names));
                    continue;
                }
                (Some(&PER_FRAME), Some(TIME_ROW)) => {
                    times.insert(name);
                }
                (Some(&SPEED_TREE_WIND), _) => {
                    if let Some((base, k)) = row_in(row, TREE_ROWS) {
                        winds.insert(name, (handle.to_owned(), base, k));
                    }
                }
                (Some(&BONES), _) if bones => {
                    past.insert(name);
                    let _ = writeln!(second, "  %o.{name} = shl i32 {}, 4", renamed(row, &names));
                    let _ = writeln!(
                        second,
                        "  %q.{name} = call %dx.types.ResRet.i32 @dx.op.bufferLoad.i32(i32 68, %dx.types.Handle %past, i32 %o.{name}, i32 undef)"
                    );
                    continue;
                }
                (Some(&MORE_BONES), _) if bones => {
                    // These are only there for this frame, so they are read from where they are now.
                    let thing = thing.ok_or("bones without a thing")?;
                    let _ = writeln!(second, "  %o.{name} = add i32 {}, %s.{thing}", renamed(row, &names));
                    let changed = line.replacen(&format!("i32 {row})"), &format!("i32 %o.{name})"), 1);
                    let _ = writeln!(second, "{}", renamed(&changed, &names));
                    continue;
                }
                _ => {}
            }
        }
        if let (true, Some(a), Some(name)) = (bones, arguments(line, "@dx.op.cbufferLoadLegacy.i32("), result(line)) {
            let instances = handles.get(value(a[1])) == Some(&INSTANCES);
            if instances && row_in(value(a[2]), INSTANCE_ROWS).is_some_and(|(_, k)| k == INSTANCE_ROW) {
                things.insert(name);
            }
        }
        if let Some((name, of)) = result(line).zip(line.split_once(" = extractvalue %dx.types.CBufRet.i32 %")) {
            let mut parts = of.1.split("  ;").next().unwrap_or_default().trim_end().split(", ");
            let (load, column) = (parts.next().unwrap_or_default(), parts.next().and_then(number));
            if things.contains(load) && column == Some(0) {
                if thing.replace(name).is_some() {
                    return Err("the bones are looked up more than once".into());
                }
                for (part, column) in [("c", 0), ("k", 2), ("p", 3)] {
                    let _ = writeln!(second, "  %{part}.{name} = extractvalue %dx.types.CBufRet.i32 %b.{load}, {column}");
                }
                let _ = writeln!(second, "  %v.{name} = icmp eq i32 %k.{name}, {MARK}");
                let _ = writeln!(second, "  %b.{name} = select i1 %v.{name}, i32 %p.{name}, i32 0");
                let _ = writeln!(second, "  %z.{name} = zext i1 %v.{name} to i32");
                let _ = writeln!(second, "  store i32 %z.{name}, i32* %marked, align 4");
                let _ = writeln!(second, "  %e.{name} = sub i32 %c.{name}, %b.{name}");
                let _ = writeln!(second, "  %s.{name} = mul i32 %e.{name}, 3");
                continue;
            }
        }
        // Parts of what was loaded: `%31 = extractvalue %dx.types.CBufRet.f32 %30, 0`.
        if let Some((name, of)) = result(line).zip(line.split_once(" = extractvalue %dx.types.CBufRet.f32 %")) {
            let mut parts = of.1.split("  ;").next().unwrap_or_default().trim_end().split(", ");
            let (load, column) = (parts.next().unwrap_or_default(), parts.next().and_then(number).unwrap_or(9));
            if past.contains(load) {
                let _ = writeln!(second, "  %i.{name} = extractvalue %dx.types.ResRet.i32 %q.{load}, {column}");
                let _ = writeln!(second, "  %b.{name} = bitcast i32 %i.{name} to float");
                continue;
            }
            if column == 0 && times.contains(load) {
                let _ = writeln!(second, "  %n.{name} = extractvalue %dx.types.CBufRet.f32 %b.{load}, 0");
                let _ = writeln!(second, "  %d.{name} = extractvalue %dx.types.CBufRet.f32 %b.{load}, 2");
                let _ = writeln!(second, "  %b.{name} = fsub fast float %n.{name}, %d.{name}");
                continue;
            }
            if let Some((handle, base, k)) = winds.get(load) {
                if let Some(clock) = TREE_CLOCKS.iter().position(|c| *c == (*k, column)) {
                    let (row, place) = TREE_SPARE[clock];
                    let _ = writeln!(second, "  %n.{name} = extractvalue %dx.types.CBufRet.f32 %b.{load}, {column}");
                    let _ = writeln!(second, "  %r.{extra} = add i32 {}, {row}", renamed(base, &names));
                    let _ = writeln!(
                        second,
                        "  %l.{extra} = call %dx.types.CBufRet.f32 @dx.op.cbufferLoadLegacy.f32(i32 59, %dx.types.Handle {}, i32 %r.{extra})",
                        renamed(handle, &names)
                    );
                    let _ = writeln!(second, "  %d.{name} = extractvalue %dx.types.CBufRet.f32 %l.{extra}, {place}");
                    let _ = writeln!(second, "  %b.{name} = fsub fast float %n.{name}, %d.{name}");
                    extra += 1;
                    continue;
                }
            }
        }
        let _ = writeln!(second, "{}", renamed(line, &names));
    }
    if !found {
        return Err("the shader doesn't use the camera's matrix".into());
    }
    if bones && (thing.is_none() || past.is_empty()) {
        return Err("the shader has no bones".into());
    }
    if bones {
        // The bones can be looked up in a part that isn't always run.
        reserved.push_str("  %marked = alloca i32, align 4\n  store i32 0, i32* %marked, align 4\n");
    }
    Ok(shader.write(&(reserved + &first + &second)))
}

/// The pixel shader: writes how far the pixel moved since the frame before, in parts of the picture (two wide and high),
/// how far away it is, and a one.
pub fn pixel(text: &str) -> Result<String, String> {
    let mut shader = Shader::read(text)?;
    let [inputs, outputs] = shader.signatures()?;
    let row = |e: &str| e.split(", ").nth(8).and_then(|r| number(value(r)));
    if shader.elements(inputs).iter().any(|e| row(e).is_some_and(|r| r >= ROW)) {
        return Err("the rows for the positions are in use".into());
    }
    let targets = shader.elements(outputs);
    if targets.iter().filter(|e| e.contains("!\"SV_Target\"")).count() != TARGET as usize {
        return Err(format!("the shader doesn't have {TARGET} targets"));
    }
    let now = shader.add_element(inputs, "MOTION", 0, 0, 2, ROW);
    let before = shader.add_element(inputs, "MOTION", 1, 0, 2, ROW + 1);
    let target = shader.add_element(outputs, "SV_Target", TARGET, 16, 0, TARGET);
    shader.declare(
        "declare float @dx.op.loadInput.f32(",
        "declare float @dx.op.loadInput.f32(i32, i32, i32, i8, i32) nounwind readnone",
    );
    shader.declare(
        "declare void @dx.op.storeOutput.f32(",
        "declare void @dx.op.storeOutput.f32(i32, i32, i32, i8, float) nounwind",
    );

    let mut body = String::new();
    for line in &shader.body {
        body.push_str(if line.trim() == "ret void" { "  br label %motion" } else { line });
        body.push('\n');
    }
    body.push_str("\nmotion:\n");
    for (name, element, column) in
        [("nx", now, 0), ("ny", now, 1), ("nw", now, 3), ("bx", before, 0), ("by", before, 1), ("bw", before, 3)]
    {
        let _ = writeln!(
            body,
            "  %m.{name} = call float @dx.op.loadInput.f32(i32 4, i32 {element}, i32 0, i8 {column}, i32 undef)"
        );
    }
    // What was behind the camera has no place in the frame before.
    body.push_str(
        "  %m.seen = fcmp fast ogt float %m.bw, 0x3F847AE140000000
  %m.nu = fdiv fast float %m.nx, %m.nw
  %m.nv = fdiv fast float %m.ny, %m.nw
  %m.bu = fdiv fast float %m.bx, %m.bw
  %m.bv = fdiv fast float %m.by, %m.bw
  %m.u = fsub fast float %m.nu, %m.bu
  %m.v = fsub fast float %m.nv, %m.bv
  %m.x = select i1 %m.seen, float %m.u, float 0.000000e+00
  %m.y = select i1 %m.seen, float %m.v, float 0.000000e+00
  %m.a = select i1 %m.seen, float 1.000000e+00, float 0.000000e+00
",
    );
    for (column, name) in ["x", "y", "nw", "a"].into_iter().enumerate() {
        let _ = writeln!(body, "  call void @dx.op.storeOutput.f32(i32 5, i32 {target}, i32 0, i8 {column}, float %m.{name})");
    }
    body.push_str("  ret void\n");
    Ok(shader.write(&body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let names: HashSet<&str> = ["30", "x.1"].into();
        assert_eq!(renamed("  %31 = add %dx.types.Handle %30, %0  ; hint %30", &names), "  %31 = add %dx.types.Handle %b.30, %before");
        assert_eq!(renamed("  %x.1 = load %\"class.A\"* %30", &names), "  %b.x.1 = load %\"class.A\"* %b.30");
        assert_eq!(label("; <label>:57                  ; preds = %0"), Some("57"));
        assert_eq!(label("next.1:    ; preds = %0"), Some("next.1"));
        assert_eq!(label("  %1 = add i32 1, 2"), None);
        assert_eq!(result("  %12 = call float @f(i32 1)"), Some("12"));
    }

    #[test]
    fn every_clock_has_a_place() {
        let mut all: Vec<_> = TREE_CLOCKS.iter().chain(&TREE_SPARE).collect();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), 20);
        assert!(all.iter().all(|(row, column)| *row < TREE_ROWS && *column < 4));
    }
}
