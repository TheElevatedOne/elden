//! DDS files with the formats that the game uses, their levels, and the way to pixels and back.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    /// Colour with four bits per pixel, with eight, and one channel with four.
    Bc1,
    Bc3,
    Bc4,
    Bc5,
    Bc7,
}

pub struct Dds<'a> {
    pub width: usize,
    pub height: usize,
    pub levels: usize,
    pub format: Format,
    /// As the file says: the number of DXGI, or 0 for an old kind of file.
    pub number: u32,
    data: &'a [u8],
}

pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 4]>,
}

impl Format {
    pub fn block(self) -> usize {
        match self {
            Format::Bc1 | Format::Bc4 => 8,
            _ => 16,
        }
    }

    pub fn size(self, width: usize, height: usize) -> usize {
        width.div_ceil(4) * height.div_ceil(4) * self.block()
    }
}

/// How many levels a picture has down to a single pixel.
pub fn all_levels(width: usize, height: usize) -> usize {
    width.max(height).ilog2() as usize + 1
}

impl<'a> Dds<'a> {
    pub fn read(data: &'a [u8]) -> Result<Self, String> {
        let number = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().expect("four")));
        if !data.starts_with(b"DDS ") {
            return Err("not a DDS".into());
        }
        let (Some(height), Some(width), Some(levels)) = (number(12), number(16), number(28)) else { return Err("cut off".into()) };
        if number(112).is_some_and(|caps| caps & 0x20_FE00 != 0) {
            return Err("a cube or a volume".into());
        }
        let four = &data[84..88];
        let (format, dxgi, start) = match four {
            b"DXT1" => (Format::Bc1, 0, 128),
            b"DXT5" => (Format::Bc3, 0, 128),
            b"ATI1" | b"BC4U" => (Format::Bc4, 0, 128),
            b"ATI2" | b"BC5U" => (Format::Bc5, 0, 128),
            b"DX10" => {
                let dxgi = number(128).ok_or("cut off")?;
                if number(140) != Some(1) {
                    return Err("an array".into());
                }
                let format = match dxgi {
                    70..=72 => Format::Bc1,
                    76..=78 => Format::Bc3,
                    79 | 80 => Format::Bc4,
                    82 | 83 => Format::Bc5,
                    97..=99 => Format::Bc7,
                    other => return Err(format!("format {other}")),
                };
                (format, dxgi, 148)
            }
            other => return Err(format!("format {other:?}")),
        };
        let levels = (levels.max(1) as usize).min(all_levels(width as usize, height as usize));
        Ok(Self { width: width as usize, height: height as usize, levels, format, number: dxgi, data: &data[start..] })
    }

    pub fn size_of(&self, level: usize) -> (usize, usize) {
        ((self.width >> level).max(1), (self.height >> level).max(1))
    }

    /// The packed pixels of a level.
    pub fn level(&self, level: usize) -> Option<&'a [u8]> {
        let size = |l| {
            let (w, h) = self.size_of(l);
            self.format.size(w, h)
        };
        let start: usize = (0..level).map(size).sum();
        (level < self.levels).then(|| self.data.get(start..start + size(level)))?
    }

    pub fn decode(&self, level: usize) -> Option<Picture> {
        let (width, height) = self.size_of(level);
        let blocks = self.level(level)?;
        let (across, down) = (width.div_ceil(4), height.div_ceil(4));
        let mut pixels = vec![[0u8, 0, 0, 255]; width * height];
        for (i, block) in blocks.chunks_exact(self.format.block()).take(across * down).enumerate() {
            let mut out = [[0u8, 0, 0, 255]; 16];
            let raw: &mut [u8] = out.as_flattened_mut();
            match self.format {
                Format::Bc1 => bcdec_rs::bc1(block, raw, 16),
                Format::Bc3 => bcdec_rs::bc3(block, raw, 16),
                Format::Bc7 => bcdec_rs::bc7(block, raw, 16),
                Format::Bc4 => {
                    let mut one = [0u8; 16];
                    bcdec_rs::bc4(block, &mut one, 4, false);
                    for (o, v) in out.iter_mut().zip(one) {
                        *o = [v, v, v, 255];
                    }
                }
                Format::Bc5 => {
                    let mut two = [0u8; 32];
                    bcdec_rs::bc5(block, &mut two, 8, false);
                    for (o, v) in out.iter_mut().zip(two.chunks_exact(2)) {
                        *o = [v[0], v[1], 0, 255];
                    }
                }
            }
            let (bx, by) = (i % across * 4, i / across * 4);
            for y in 0..4.min(height - by) {
                for x in 0..4.min(width - bx) {
                    pixels[(by + y) * width + bx + x] = out[y * 4 + x];
                }
            }
        }
        Some(Picture { width, height, pixels })
    }
}

/// A file with these levels, largest first.
pub fn write(width: usize, height: usize, dxgi: u32, levels: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0u8; 148];
    let mut put = |at: usize, v: u32| out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(0, u32::from_le_bytes(*b"DDS "));
    put(4, 124);
    // Which fields are filled in: size, format, levels, bytes of the first level.
    put(8, 0x000A_1007);
    put(12, height as u32);
    put(16, width as u32);
    put(20, levels[0].len() as u32);
    put(24, 1);
    put(28, levels.len() as u32);
    put(76, 32);
    put(80, 4);
    put(84, u32::from_le_bytes(*b"DX10"));
    put(108, 0x0040_1008);
    put(128, dxgi);
    put(132, 3);
    put(140, 1);
    for level in levels {
        out.extend(level);
    }
    out
}

impl Picture {
    /// Half as wide and high. `color`: the numbers are made for the eye, light has to be added up differently.
    pub fn half(&self, color: bool) -> Picture {
        let (width, height) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let table: Vec<f32> = (0..256).map(|v| if color { (v as f32 / 255.0).powf(2.2) } else { v as f32 / 255.0 }).collect();
        let (sx, sy) = (self.width / width, self.height / height);
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let mut sum = [0.0f32; 4];
                let mut weight = 0.0;
                for v in 0..sy {
                    for u in 0..sx {
                        let p = self.pixels[(y * sy + v) * self.width + x * sx + u];
                        // Colours behind holes don't count.
                        let a = if color { p[3] as f32 / 255.0 + 1e-3 } else { 1.0 };
                        for c in 0..3 {
                            sum[c] += table[p[c] as usize] * a;
                        }
                        sum[3] += p[3] as f32 / 255.0;
                        weight += a;
                    }
                }
                let n = (sx * sy) as f32;
                let back = |v: f32| ((if color { v.powf(1.0 / 2.2) } else { v }) * 255.0 + 0.5) as u8;
                pixels.push([back(sum[0] / weight), back(sum[1] / weight), back(sum[2] / weight), (sum[3] / n * 255.0 + 0.5) as u8]);
            }
        }
        Picture { width, height, pixels }
    }

    /// Gives the holes the colours around them. What the game's files have there is black, and that would creep over the edges.
    pub fn fill_holes(&mut self) {
        fn fill(width: usize, height: usize, known: &mut [([f32; 3], f32)]) {
            if width == 1 && height == 1 || known.iter().all(|k| k.1 > 0.0) {
                return;
            }
            let (w, h) = ((width / 2).max(1), (height / 2).max(1));
            let mut less = vec![([0.0; 3], 0.0); w * h];
            for (i, (color, share)) in known.iter().enumerate() {
                let to = &mut less[(i / width * h / height) * w + i % width * w / width];
                (0..3).for_each(|c| to.0[c] += color[c] * share);
                to.1 += share;
            }
            for (color, share) in &mut less {
                if *share > 0.0 {
                    *color = color.map(|c| c / *share);
                    *share = 1.0;
                }
            }
            fill(w, h, &mut less);
            for (i, k) in known.iter_mut().enumerate() {
                if k.1 == 0.0 {
                    *k = (less[(i / width * h / height) * w + i % width * w / width].0, 1.0);
                }
            }
        }
        let solid = |p: &[u8; 4]| p[3] >= 128;
        if !self.pixels.iter().any(solid) {
            return;
        }
        let mut known: Vec<_> =
            self.pixels.iter().map(|p| ([p[0] as f32, p[1] as f32, p[2] as f32], if solid(p) { 1.0 } else { 0.0 })).collect();
        fill(self.width, self.height, &mut known);
        for (p, (color, _)) in self.pixels.iter_mut().zip(known) {
            if !solid(p) {
                (0..3).for_each(|c| p[c] = color[c] as u8);
            }
        }
    }

    /// The pixels in whole blocks, as the library wants them.
    fn blocks(&self, alpha: bool) -> (Vec<u8>, u32, u32) {
        let (width, height) = (self.width.next_multiple_of(4), self.height.next_multiple_of(4));
        let mut data = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let p = self.pixels[y.min(self.height - 1) * self.width + x.min(self.width - 1)];
                data.extend(if alpha { p } else { [p[0], p[1], p[2], 255] });
            }
        }
        (data, width as u32, height as u32)
    }

    /// `color`: with colours the quickest way is as good as the others, normals need more care.
    pub fn bc7(&self, color: bool) -> Vec<u8> {
        use intel_tex_2::bc7::*;
        let holes = self.pixels.iter().any(|p| p[3] < 250);
        let (data, width, height) = self.blocks(holes);
        let settings = match (holes, color) {
            (true, true) => alpha_very_fast_settings(),
            (true, false) => alpha_fast_settings(),
            (false, true) => opaque_very_fast_settings(),
            (false, false) => opaque_basic_settings(),
        };
        compress_blocks(&settings, &intel_tex_2::RgbaSurface { data: &data, width, height, stride: width * 4 })
    }

    /// Half the size of `bc7`, without holes, with coarser colours.
    pub fn bc1(&self) -> Vec<u8> {
        let (data, width, height) = self.blocks(false);
        intel_tex_2::bc1::compress_blocks(&intel_tex_2::RgbaSurface { data: &data, width, height, stride: width * 4 })
    }

    /// How much of the picture is there and not a hole.
    pub fn covered(&self) -> f32 {
        self.pixels.iter().filter(|p| p[3] >= 128).count() as f32 / self.pixels.len() as f32
    }

    /// Makes the holes smaller or larger until as much is there as asked for: halving a picture with thin leaves would
    /// thin them out in the distance.
    pub fn cover(&mut self, wanted: f32) {
        let mut count = [0usize; 256];
        for p in &self.pixels {
            count[p[3] as usize] += 1;
        }
        // The alpha that has exactly the wanted share of the picture above it becomes the middle.
        let wanted = (wanted * self.pixels.len() as f32) as usize;
        let mut above = 0;
        let middle = (1..256).rev().find(|&a| {
            above += count[a];
            above >= wanted
        });
        let factor = 128.0 / middle.unwrap_or(1).max(16) as f32;
        for p in &mut self.pixels {
            p[3] = (p[3] as f32 * factor).min(255.0) as u8;
        }
    }

    pub fn change(&mut self, table: &[f32; 256]) {
        let table = table.map(|v| (v + 0.5) as u8);
        for p in &mut self.pixels {
            for c in 0..3 {
                p[c] = table[p[c] as usize];
            }
        }
    }

    /// Mean of every channel here and there, where both have no hole.
    pub fn means(&self, other: &Picture) -> ([f32; 4], [f32; 4]) {
        let (mut sums, mut count) = ([[0u64; 4]; 2], 0u64);
        for (p, q) in self.pixels.iter().zip(&other.pixels).filter(|(p, q)| p[3] >= 128 && q[3] >= 128) {
            (0..4).for_each(|c| {
                sums[0][c] += p[c] as u64;
                sums[1][c] += q[c] as u64;
            });
            count += 1;
        }
        let [a, b] = sums.map(|s| s.map(|s| s as f32 / count.max(1) as f32));
        (a, b)
    }

    /// Makes the colours those of `right`, a smaller picture of the same thing: what is broad comes from there, only what is
    /// fine stays. Sets sometimes have another taste, and the rest of the game has to fit. False if they were right already.
    pub fn tune(&mut self, right: &Picture) -> bool {
        // Differences in blocks of 8 pixels of the smaller picture, smoothly spread.
        const BLOCK: usize = 8;
        let step = self.width / right.width;
        let (across, down) = (right.width.div_ceil(BLOCK), right.height.div_ceil(BLOCK));
        let mut off = vec![([0.0f32; 3], 0.0f32); across * down];
        for y in 0..right.height {
            for x in 0..right.width {
                let p = right.pixels[y * right.width + x];
                if p[3] < 128 {
                    continue;
                }
                let to = &mut off[y / BLOCK * across + x / BLOCK];
                for v in 0..step {
                    for u in 0..step {
                        let q = self.pixels[(y * step + v) * self.width + x * step + u];
                        if q[3] >= 128 {
                            (0..3).for_each(|c| to.0[c] += p[c] as f32 - q[c] as f32);
                            to.1 += 1.0;
                        }
                    }
                }
            }
        }
        // Blocks that are only holes take what is around them.
        for _ in 0..across.max(down) {
            let before = off.clone();
            let mut missing = false;
            for (i, o) in off.iter_mut().enumerate().filter(|(_, o)| o.1 == 0.0) {
                missing = true;
                let (x, y) = (i % across, i / across);
                for (u, v) in [(x + across - 1, y), (x + 1, y), (x, y + down - 1), (x, y + 1)] {
                    let near = before[v % down * across + u % across];
                    (0..3).for_each(|c| o.0[c] += near.0[c]);
                    o.1 += near.1;
                }
            }
            if !missing {
                break;
            }
        }
        let off: Vec<[f32; 3]> = off.iter().map(|(sum, n)| sum.map(|s| s / n.max(1.0))).collect();
        if off.iter().flatten().all(|o| o.abs() < 3.0) {
            return false;
        }
        let size = (BLOCK * step) as f32;
        for y in 0..self.height {
            // Textures repeat, so the blocks do too.
            let v = (y as f32 + 0.5) / size - 0.5 + down as f32;
            let (v0, fv) = (v as usize, v.fract());
            for x in 0..self.width {
                let u = (x as f32 + 0.5) / size - 0.5 + across as f32;
                let (u0, fu) = (u as usize, u.fract());
                let at = |a: usize, b: usize| off[(v0 + b) % down * across + (u0 + a) % across];
                let (a, b, c, d) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
                let p = &mut self.pixels[y * self.width + x];
                for i in 0..3 {
                    let o = (a[i] * (1.0 - fu) + b[i] * fu) * (1.0 - fv) + (c[i] * (1.0 - fu) + d[i] * fu) * fv;
                    p[i] = (p[i] as f32 + o + 0.5) as u8;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_as_in_the_game() {
        let game = Picture { width: 32, height: 32, pixels: (0..1024).map(|i| [100, 80 + (i % 32) as u8, 60, 255]).collect() };
        // Greener than it should be, with a fine pattern.
        let pixels = (0..64 * 64).map(|i| [90, 120 + (i % 64 / 2) as u8 + if i % 2 == 0 { 0 } else { 8 }, 40, 255]).collect();
        let mut set = Picture { width: 64, height: 64, pixels };
        assert!(set.tune(&game));
        assert!(!set.tune(&game));
        let (a, b) = game.means(&set.half(false));
        assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1.0), "{a:?} {b:?}");
        assert!((set.pixels[64 * 9 + 21][1] as i32 - set.pixels[64 * 9 + 20][1] as i32 - 8).abs() <= 1);
    }

    #[test]
    fn holes_get_the_colours_around() {
        let pixels = (0..256).map(|i| if i % 16 < 5 { [200, 40, 10, 255] } else { [0, 0, 0, 0] }).collect();
        let mut picture = Picture { width: 16, height: 16, pixels };
        picture.fill_holes();
        assert!(picture.pixels.iter().all(|p| p[..3] == [200, 40, 10]));
        assert_eq!(picture.covered(), 5.0 / 16.0);
    }

    #[test]
    fn there_and_back() {
        let pixels = (0..64 * 32).map(|i| [(i % 64 * 4) as u8, (i / 64 * 8) as u8, 90, 255]).collect();
        let picture = Picture { width: 64, height: 32, pixels };
        let mut levels = vec![picture.bc7(true)];
        let mut small = picture.half(true);
        while small.width > 1 || small.height > 1 {
            levels.push(small.bc7(true));
            small = small.half(true);
        }
        levels.push(small.bc7(true));
        let file = write(64, 32, 99, &levels);
        let read = Dds::read(&file).unwrap();
        assert_eq!((read.width, read.height, read.levels, read.format), (64, 32, all_levels(64, 32), Format::Bc7));
        let back = read.decode(0).unwrap();
        for (a, b) in picture.pixels.iter().zip(&back.pixels) {
            assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) < 8), "{a:?} {b:?}");
        }
        assert_eq!(read.level(read.levels - 1).unwrap().len(), 16);
    }
}
