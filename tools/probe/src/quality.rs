//! The game's quality tables: what "Maximum" and the other choices of its graphics menu mean, five rows for each entry.
use elden_common::module;

/// The object with everything about drawing.
const CONTEXT: usize = 0x47f67c8;
/// Levels in use, levels that are wanted, and the tables.
const USED: usize = 0x139e0;
const WANTED: usize = 0x13a18;
const TABLES: usize = 0x13a58;

/// Entry of the menu, field, first row, size of a row, place in it, type.
#[rustfmt::skip]
const FIELDS: &[(usize, &str, usize, usize, usize, char)] = &[
    (0, "filter.kind", 0x0, 8, 0, 'i'), (0, "filter.aniso", 0x0, 8, 4, 'i'),
    (2, "ssao.on", 0x32, 7, 0, 'b'), (2, "ssao.reproject", 0x32, 7, 1, 'b'), (2, "ssao.upscale", 0x32, 7, 2, 'b'),
    (2, "ssao.normal", 0x32, 7, 3, 'b'), (2, "ssao.reproject!", 0x32, 7, 4, 'b'), (2, "ssao.upscale!", 0x32, 7, 5, 'b'),
    (2, "ssao.normal!", 0x32, 7, 6, 'b'),
    (3, "dof.on", 0x58, 12, 0, 'b'), (3, "dof.sharp", 0x58, 12, 4, 'i'), (3, "dof.level", 0x58, 12, 8, 'i'),
    (5, "shadow.on", 0xf8, 0x1c, 0, 'b'), (5, "shadow.times", 0xf8, 0x1c, 4, 'i'), (5, "shadow.over", 0xf8, 0x1c, 8, 'i'),
    (5, "shadow.min", 0xf8, 0x1c, 0xc, 'i'), (5, "shadow.max", 0xf8, 0x1c, 0x10, 'i'), (5, "shadow.blur", 0xf8, 0x1c, 0x14, 'i'),
    (5, "shadow.filter", 0xf8, 0x1c, 0x18, 'i'),
    (6, "lamp.distance", 0x184, 12, 0, 'f'), (6, "lamp.shadow", 0x184, 12, 4, 'b'), (6, "lamp.forward", 0x184, 12, 5, 'b'),
    (6, "lamp.shadows", 0x184, 12, 8, 'i'),
    (7, "effect.soft", 0x1c0, 0x28, 0, 'b'), (7, "effect.glow", 0x1c0, 0x28, 1, 'b'), (7, "effect.distortion", 0x1c0, 0x28, 2, 'b'),
    (7, "effect.upscale", 0x1c0, 0x28, 3, 'b'), (7, "effect.upscale!", 0x1c0, 0x28, 4, 'b'),
    (7, "effect.number", 0x1c0, 0x28, 0xc, 'f'), (7, "effect.span", 0x1c0, 0x28, 0x10, 'f'),
    (7, "effect.lod1", 0x1c0, 0x28, 0x14, 'f'), (7, "effect.lod2", 0x1c0, 0x28, 0x18, 'f'), (7, "effect.lod3", 0x1c0, 0x28, 0x1c, 'f'),
    (7, "effect.lod4", 0x1c0, 0x28, 0x20, 'f'), (7, "effect.small", 0x1c0, 0x28, 0x24, 'f'),
    (8, "decal.on", 0x288, 1, 0, 'b'),
    (9, "mirror.on", 0x290, 0x1c, 0, 'b'), (9, "mirror.lamps", 0x290, 0x1c, 1, 'b'), (9, "mirror.lamps!", 0x290, 0x1c, 2, 'b'),
    (9, "mirror.over", 0x290, 0x1c, 4, 'i'), (9, "mirror.ssr", 0x290, 0x1c, 8, 'b'), (9, "mirror.blur", 0x290, 0x1c, 9, 'b'),
    (9, "mirror.reject", 0x290, 0x1c, 0xc, 'f'), (9, "mirror.step", 0x290, 0x1c, 0x10, 'f'), (9, "mirror.fade", 0x290, 0x1c, 0x14, 'f'),
    (9, "mirror.fresnel", 0x290, 0x1c, 0x18, 'f'),
    (10, "water.waves", 0x31c, 1, 0, 'b'),
    (11, "shader.skin", 0x321, 3, 0, 'b'), (11, "shader.tessellation", 0x321, 3, 1, 'b'), (11, "shader.normals", 0x321, 3, 2, 'b'),
    (12, "fog.on", 0x330, 0x24, 0, 'b'), (12, "fog.shadow", 0x330, 0x24, 1, 'b'), (12, "fog.samples", 0x330, 0x24, 4, 'i'),
    (12, "fog.lamps", 0x330, 0x24, 8, 'f'), (12, "fog.times", 0x330, 0x24, 0xc, 'i'), (12, "fog.over", 0x330, 0x24, 0x10, 'i'),
    (12, "fog.deep_times", 0x330, 0x24, 0x14, 'i'), (12, "fog.deep_over", 0x330, 0x24, 0x18, 'i'),
    (12, "fog.clouds", 0x330, 0x24, 0x1c, 'b'), (12, "fog.up1", 0x330, 0x24, 0x1d, 'b'), (12, "fog.up2", 0x330, 0x24, 0x1e, 'b'),
    (12, "fog.up3", 0x330, 0x24, 0x1f, 'b'), (12, "fog.edge", 0x330, 0x24, 0x20, 'b'), (12, "fog.march", 0x330, 0x24, 0x21, 'b'),
    (12, "fog.selfshadow", 0x330, 0x24, 0x22, 'b'), (12, "fog.selfshadow!", 0x330, 0x24, 0x23, 'b'),
    (13, "rt.ao", 0x3e4, 0x1c, 0, 'b'), (13, "rt.shadows", 0x3e4, 0x1c, 1, 'b'), (13, "rt.2", 0x3e4, 0x1c, 2, 'b'),
    (13, "rt.3", 0x3e4, 0x1c, 3, 'b'), (13, "rt.4", 0x3e4, 0x1c, 4, 'f'), (13, "rt.8", 0x3e4, 0x1c, 8, 'i'),
    (13, "rt.c", 0x3e4, 0x1c, 12, 'f'), (13, "rt.10", 0x3e4, 0x1c, 16, 'i'), (13, "rt.14", 0x3e4, 0x1c, 20, 'f'),
    (13, "rt.18", 0x3e4, 0x1c, 24, 'f'),
];

/// `quality`: all values of the levels that are set. `quality NAME VALUE ...`: changes values. `quality level N V`: a level.
pub fn command(words: &[String]) -> Result<String, String> {
    // SAFETY: this version of the game (the probe checks it) has its tables there.
    unsafe {
        let context = (module::game().base as *const u8).add(CONTEXT).cast::<*mut u8>().read();
        if context.is_null() {
            return Err("not yet".into());
        }
        let tables = context.add(TABLES).cast::<*mut u8>().read();
        let level = |entry: usize| context.add(WANTED + entry * 4).cast::<u32>();
        let at = |f: &(usize, &str, usize, usize, usize, char)| tables.add(f.2 + level(f.0).read() as usize * f.3 + f.4);
        let mut words = words;
        while let [name, value, others @ ..] = words {
            if let (Some(entry), Ok(new)) = (name.strip_prefix("level").and_then(|n| n.parse::<usize>().ok()), value.parse()) {
                level(entry.min(13)).write(new);
            } else {
                let field = FIELDS.iter().find(|f| f.1 == name).ok_or(format!("no value {name}"))?;
                let number: f64 = value.parse().map_err(|_| format!("no number: {value}"))?;
                match field.5 {
                    'f' => at(field).cast::<f32>().write_unaligned(number as f32),
                    'i' => at(field).cast::<i32>().write_unaligned(number as i32),
                    _ => at(field).write(number as u8),
                }
                context.add(USED + field.0 * 4).cast::<u32>().write(u32::MAX);
            }
            words = others;
        }
        let levels: Vec<_> = (0..14).map(|i| level(i).read()).collect();
        let values: Vec<_> = FIELDS
            .iter()
            .map(|f| match f.5 {
                'f' => format!("{} {}", f.1, at(f).cast::<f32>().read_unaligned()),
                'i' => format!("{} {}", f.1, at(f).cast::<i32>().read_unaligned()),
                _ => format!("{} {}", f.1, at(f).read()),
            })
            .collect();
        Ok(format!("levels {levels:?}; {}", values.join(", ")))
    }
}
