//! Makes a texture set for the game out of an existing one, see README.
//!
//!   textures show FILE NAME LEVEL OUT    a texture as a picture (.ppm)
//!   textures holes GAME                  how much of every colour texture is there and not a hole
//!   textures compare GAME SET            how the textures of a set differ from the game's own ones of the same name
//!   textures build PLAN GAME OUT SET...  a new set after a plan; of several sets the first one that has a file counts
//!
//! With UPSCALER="python upscale.py MODEL" in the environment, `build` makes itself what no set has.
//! What OUT has already stays, so a run can be stopped and started again.
//! GAME is a folder with the game's own packages, unpacked (`.tpf`, for characters `.texbnd`). THREADS says how many to use.
mod dds;
mod tpf;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use dds::Dds;
use rayon::prelude::*;
use tpf::Package;

/// Every package below a folder, by name.
fn packages(folder: &Path, found: &mut HashMap<String, PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            packages(&path, found);
        } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            let name = name.to_lowercase();
            if let Some(name) = name.strip_suffix(".tpf.dcx").or(name.strip_suffix(".texbnd.dcx")) {
                found.entry(name.to_owned()).or_insert(path);
            }
        }
    }
}

/// The system may forget the file again: these are many, and nobody reads them twice.
fn forget(file: &std::fs::File) {
    use std::os::fd::AsRawFd;
    // SAFETY: advice about an open file.
    unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
}

fn read(path: &Path) -> Result<Package, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    if let Ok(file) = std::fs::File::open(path) {
        forget(&file);
    }
    Package::read(&tpf::unpack(&data)?)
}

/// Which change of the brightness makes a picture of the set most like the game's, and how far apart they are then. Colour
/// behind holes doesn't matter.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Curve {
    Same,
    Brighter,
    Darker,
}

impl Curve {
    fn table(self) -> [f32; 256] {
        std::array::from_fn(|v| {
            let v = v as f32 / 255.0;
            255.0
                * match self {
                    Curve::Same => v,
                    Curve::Brighter => if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 },
                    Curve::Darker => if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) },
                }
        })
    }
}

fn nearest_curve(game: &dds::Picture, set: &dds::Picture) -> (Curve, f32) {
    let seen: Vec<_> = game.pixels.iter().zip(&set.pixels).filter(|(a, b)| a[3] >= 128 && b[3] >= 128).collect();
    [Curve::Same, Curve::Brighter, Curve::Darker]
        .map(|curve| {
            let table = curve.table();
            let far: f32 = seen.iter().map(|(a, b)| (0..3).map(|c| (a[c] as f32 - table[b[c] as usize]).abs()).sum::<f32>()).sum();
            (curve, far / seen.len().max(1) as f32 / 3.0)
        })
        .into_iter()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("three")
}

/// One texture that gets larger.
struct Wish {
    name: String,
    width: usize,
    height: usize,
    small: bool,
}

/// The program that makes pictures four times as large, see upscale.py.
struct Upscaler {
    to: std::process::ChildStdin,
    from: std::process::ChildStdout,
}

impl Upscaler {
    fn start(command: &str) -> Self {
        use std::process::{Command, Stdio};
        let mut child = Command::new("sh").args(["-c", command]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("the upscaler");
        Self { to: child.stdin.take().expect("piped"), from: child.stdout.take().expect("piped") }
    }

    fn ask(&mut self, width: usize, height: usize, pixels: &[u8]) -> std::io::Result<Vec<u8>> {
        use std::io::{Read, Write};
        self.to.write_all(&(width as u32).to_le_bytes())?;
        self.to.write_all(&(height as u32).to_le_bytes())?;
        self.to.write_all(pixels)?;
        self.to.flush()?;
        let mut out = vec![0; pixels.len() * 16];
        self.from.read_exact(&mut out)?;
        Ok(out)
    }

    /// Holes are a picture of their own.
    fn enlarge(&mut self, mut picture: dds::Picture) -> std::io::Result<dds::Picture> {
        let (width, height) = (picture.width, picture.height);
        let holes = picture.pixels.iter().any(|p| p[3] < 250);
        if holes {
            picture.fill_holes();
        }
        let colors: Vec<u8> = picture.pixels.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        let colors = self.ask(width, height, &colors)?;
        let alpha = if holes {
            let alpha: Vec<u8> = picture.pixels.iter().flat_map(|p| [p[3]; 3]).collect();
            self.ask(width, height, &alpha)?
        } else {
            vec![255; colors.len()]
        };
        let pixels = colors.chunks_exact(3).zip(alpha.chunks_exact(3)).map(|(c, a)| [c[0], c[1], c[2], a[1]]).collect();
        Ok(dds::Picture { width: width * 4, height: height * 4, pixels })
    }
}

/// The texture in the wished size out of the game's own one.
fn make_own(game: &tpf::Texture, wish: &Wish, upscaler: &std::sync::Mutex<Upscaler>) -> Result<tpf::Texture, String> {
    let picture = Dds::read(&game.dds)?.decode(0).ok_or("cut off")?;
    let picture = upscaler.lock().map_err(|_| "the upscaler is gone")?.enlarge(picture).map_err(|e| format!("the upscaler: {e}"))?;
    finish(game, wish, picture, None)
}

/// The texture in the wished size, made of the picture that a set has. Says why if that can't be.
fn make(game: &tpf::Texture, wish: &Wish, set: &tpf::Texture) -> Result<tpf::Texture, String> {
    let (old, new) = (Dds::read(&game.dds)?, Dds::read(&set.dds)?);
    let same = (0..new.levels).find_map(|l| (0..old.levels).find(|&k| old.size_of(k) == new.size_of(l)).map(|k| (k, l)));
    // Compared in the size that both have; if there is none, in the one that halving leads to.
    let mut first = new.decode(0).ok_or("cut off")?;
    let (then, now) = match same {
        Some((k, l)) => (old.decode(k).ok_or("cut off")?, new.decode(l).ok_or("cut off")?),
        None => {
            let mut now = new.decode(new.levels - 1).ok_or("cut off")?;
            while now.width > old.width {
                now = now.half(false);
            }
            if (now.width, now.height) != (old.width, old.height) {
                return Err(format!("another shape: {}x{}", new.width, new.height));
            }
            (old.decode(0).ok_or("cut off")?, now)
        }
    };
    let (curve, far) = nearest_curve(&then, &now);
    if far > 24.0 {
        return Err(format!("not the same picture: {far:.0} apart"));
    }
    if curve != Curve::Same {
        first.change(&curve.table());
    }
    let whole = old.decode(0).ok_or("cut off")?;
    let fits = first.width >= whole.width && first.width % whole.width == 0 && first.height * whole.width == first.width * whole.height;
    let tuned = fits && first.tune(&whole);
    // Packed already, exactly like this: nothing gets better by doing it again.
    let color = matches!(old.number, 72 | 78 | 99);
    let ready = (0..new.levels).find(|&l| new.size_of(l) == (wish.width, wish.height)).filter(|_| {
        !tuned && curve == Curve::Same && !wish.small && new.format == dds::Format::Bc7 && (new.number == 99) == color
    });
    finish(game, wish, first, ready.and_then(|l| new.level(l)))
}

/// Every level of the picture, packed. `ready`: the first level, if it is there already.
fn finish(game: &tpf::Texture, wish: &Wish, mut first: dds::Picture, ready: Option<&[u8]>) -> Result<tpf::Texture, String> {
    let old = Dds::read(&game.dds)?;
    // What the graphics card makes of the numbers stays as the game has it.
    let color = matches!(old.number, 72 | 78 | 99);
    while first.width > wish.width {
        first = first.half(color);
    }
    if (first.width, first.height) != (wish.width, wish.height) {
        return Err(format!("only {}x{}", first.width, first.height));
    }
    let holes = color && first.pixels.iter().any(|p| p[3] < 128);
    // Four bits per pixel have no room for good holes.
    let small = wish.small && !holes;
    let mut levels = Vec::new();
    let encode = |p: &dds::Picture| if small { p.bc1() } else { p.bc7(color) };
    let count = dds::all_levels(wish.width, wish.height);
    for level in 0..count {
        match ready.filter(|_| level == 0) {
            Some(blocks) => levels.push(blocks.to_vec()),
            None => levels.push(encode(&first)),
        }
        if level + 1 < count {
            first = first.half(color);
            if holes {
                if let Some(theirs) = (0..old.levels).find(|&k| old.size_of(k) == (first.width, first.height)).and_then(|k| old.decode(k)) {
                    first.cover(theirs.covered());
                }
            }
        }
    }
    let number = match (small, color) {
        (true, true) => 72,
        (true, false) => 71,
        (false, true) => 99,
        (false, false) => 98,
    };
    // The numbers that the game's own packages have beside these formats.
    let format = match (small, color, game.kind[0]) {
        (true, ..) => game.kind[0],
        (false, false, n @ (106 | 107)) => n,
        (false, false, 108) => 106,
        (false, ..) => 102,
    };
    let kind = [format, game.kind[1], count as u8, game.kind[3]];
    Ok(tpf::Texture { name: game.name.clone(), kind, dds: dds::write(wish.width, wish.height, number, &levels) })
}

fn build(plan: &Path, game: &Path, out: &Path, sets: &[&str]) {
    let plan = std::fs::read_to_string(plan).expect("the plan");
    let mut files: std::collections::BTreeMap<&str, Vec<Wish>> = Default::default();
    for line in plan.lines() {
        let [file, name, width, height, format] = line.split_whitespace().collect::<Vec<_>>()[..] else { panic!("the plan: {line}") };
        let size = |s: &str| s.parse().expect("a size");
        files.entry(file).or_default().push(Wish { name: name.into(), width: size(width), height: size(height), small: format == "bc1" });
    }
    let sets: Vec<_> = sets
        .iter()
        .map(|set| {
            let mut found = HashMap::new();
            packages(Path::new(set), &mut found);
            found
        })
        .collect();
    let upscaler = std::env::var("UPSCALER").ok().map(|command| std::sync::Mutex::new(Upscaler::start(&command)));
    let (done, bytes) = (std::sync::atomic::AtomicUsize::new(0), std::sync::atomic::AtomicUsize::new(0));
    files.par_iter().for_each(|(file, wishes)| {
        let character = file.ends_with("_h");
        let to = out.join(match character {
            true => format!("chr/{file}.texbnd.dcx"),
            false => format!("asset/aet/{}/{file}.tpf.dcx", file.split('_').next().unwrap_or(file)),
        });
        // Done already in an earlier run.
        if to.exists() {
            return;
        }
        let own = read(&game.join(format!("{file}.{}", if character { "texbnd" } else { "tpf" })));
        let mut own = match own {
            Ok(own) => own,
            Err(e) => return eprintln!("{file}: {e}"),
        };
        let theirs: Vec<Package> = sets
            .iter()
            .filter_map(|set| read(set.get(*file)?).ok())
            .collect();
        let mut changed = false;
        for wish in wishes {
            let Some(at) = own.textures.iter().position(|t| t.name.eq_ignore_ascii_case(&wish.name)) else {
                eprintln!("{} is not in the game's package", wish.name);
                continue;
            };
            let mut why = String::from("no set has it");
            for set in &theirs {
                let Some(t) = set.textures.iter().find(|t| t.name.eq_ignore_ascii_case(&wish.name)) else { continue };
                match make(&own.textures[at], wish, t) {
                    Ok(new) => {
                        own.textures[at] = new;
                        (changed, why) = (true, String::new());
                        break;
                    }
                    Err(e) => why = e,
                }
            }
            if let (false, Some(upscaler)) = (why.is_empty(), &upscaler) {
                match make_own(&own.textures[at], wish, upscaler) {
                    Ok(new) => {
                        own.textures[at] = new;
                        (changed, why) = (true, String::new());
                    }
                    Err(e) => why = format!("{why}, {e}"),
                }
            }
            if !why.is_empty() {
                eprintln!("{} {why}", wish.name);
            }
        }
        if changed {
            let data = tpf::pack(&own.write());
            std::fs::create_dir_all(to.parent().expect("a folder")).expect("the folder");
            // Never half a file under the right name.
            let part = to.with_extension("new");
            std::fs::write(&part, &data).expect("the file");
            if let Ok(file) = std::fs::File::open(&part) {
                let _ = file.sync_data();
                forget(&file);
            }
            std::fs::rename(&part, &to).expect("the file");
            bytes.fetch_add(data.len(), std::sync::atomic::Ordering::Relaxed);
            done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
    println!("{} files, {} MB", done.into_inner(), bytes.into_inner() >> 20);
}

fn holes(game: &Path) {
    let files: Vec<PathBuf> = std::fs::read_dir(game).expect("the folder").flatten().map(|e| e.path()).collect();
    let lines: Vec<String> = files
        .par_iter()
        .filter(|f| !f.to_string_lossy().ends_with("_l.tpf"))
        .flat_map_iter(|file| {
            let textures = read(file).map(|p| p.textures).unwrap_or_default();
            textures.into_iter().filter_map(|t| {
                let dds = Dds::read(&t.dds).ok()?;
                matches!(dds.number, 72 | 78 | 99).then_some(())?;
                let level = (0..dds.levels).find(|&l| dds.size_of(l).0.max(dds.size_of(l).1) <= 512).unwrap_or(dds.levels - 1);
                Some(format!("{} {:.4}", t.name.to_lowercase(), dds.decode(level)?.covered()))
            })
        })
        .collect();
    println!("{}", lines.join("\n"));
}

fn compare(game: &Path, set: &Path) {
    let mut found = HashMap::new();
    packages(set, &mut found);
    let mut files: Vec<_> = found.into_iter().filter(|(n, _)| !n.ends_with("_l")).collect();
    files.sort();
    let lines: Vec<String> = files
        .par_iter()
        .flat_map_iter(|(name, path)| {
            let both = (read(&game.join(format!("{name}.tpf"))), read(path));
            let mut lines = Vec::new();
            match both {
                (Ok(old), Ok(new)) => {
                    for t in &new.textures {
                        let Some(o) = old.textures.iter().find(|o| o.name.eq_ignore_ascii_case(&t.name)) else {
                            lines.push(format!("{} only-new", t.name));
                            continue;
                        };
                        match (Dds::read(&o.dds), Dds::read(&t.dds)) {
                            (Ok(a), Ok(b)) => {
                                // The largest level that both have in the same size.
                                let same = (0..b.levels).find_map(|l| (0..a.levels).find(|&k| a.size_of(k) == b.size_of(l)).map(|k| (k, l)));
                                let Some((k, l)) = same else {
                                    lines.push(format!("{} no-common {}x{} {} {}x{} {}", t.name, a.width, a.height, a.levels, b.width, b.height, b.levels));
                                    continue;
                                };
                                let (Some(p), Some(q)) = (a.decode(k), b.decode(l)) else {
                                    lines.push(format!("{} cut-off", t.name));
                                    continue;
                                };
                                let (m, n) = p.means(&q);
                                let (curve, far) = nearest_curve(&p, &q);
                                lines.push(format!(
                                    "{} both {}x{} {} {:?} {} -> {}x{} {} {:?} {} mean {:.0} {:.0} {:.0} {:.0} -> {:.0} {:.0} {:.0} {:.0} far {:.1} {curve:?}",
                                    t.name, a.width, a.height, a.levels, a.format, a.number, b.width, b.height, b.levels, b.format, b.number,
                                    m[0], m[1], m[2], m[3], n[0], n[1], n[2], n[3], far
                                ));
                            }
                            (a, b) => lines.push(format!("{} unread {:?} {:?}", t.name, a.err(), b.err())),
                        }
                    }
                }
                (a, b) => lines.push(format!("{name} failed {:?} {:?}", a.err(), b.err())),
            }
            lines
        })
        .collect();
    println!("{}", lines.join("\n"));
}

fn main() {
    let threads = std::env::var("THREADS").ok().and_then(|t| t.parse().ok()).unwrap_or(4);
    rayon::ThreadPoolBuilder::new().num_threads(threads).build_global().expect("threads");
    let words: Vec<String> = std::env::args().skip(1).collect();
    match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["show", file, name, level, out] => {
            let package = read(Path::new(file)).expect("a package");
            let texture = package.textures.iter().find(|t| t.name.eq_ignore_ascii_case(name)).expect("a texture of that name");
            let picture = Dds::read(&texture.dds).expect("a DDS").decode(level.parse().expect("a level")).expect("that level");
            let mut data = format!("P6 {} {} 255\n", picture.width, picture.height).into_bytes();
            data.extend(picture.pixels.iter().flat_map(|p| [p[0], p[1], p[2]]));
            std::fs::write(out, data).expect("the picture");
        }
        ["build", plan, game, out, ref sets @ ..] => build(Path::new(plan), Path::new(game), Path::new(out), sets),
        ["holes", game] => holes(Path::new(game)),
        ["compare", game, set] => compare(Path::new(game), Path::new(set)),
        _ => {
            eprintln!("textures show FILE NAME LEVEL OUT | compare GAME SET | build PLAN GAME OUT [SET...]");
            std::process::exit(2);
        }
    }
}
