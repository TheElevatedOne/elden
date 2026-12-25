//! The game's texture packages: a TPF with one DDS file per texture, for characters inside of a binder, wrapped in a DCX,
//! which may be packed in several ways.
use std::io::{Read, Write};

pub struct Texture {
    pub name: String,
    /// Format, type, number of levels, flags: numbers for the engine, taken over as they are but for the levels.
    pub kind: [u8; 4],
    pub dds: Vec<u8>,
}

pub struct Package {
    /// The binder around it, and which of its files this is.
    binder: Option<(Vec<u8>, usize)>,
    /// Platform, flag, encoding of the names, 0.
    pub head: [u8; 4],
    pub textures: Vec<Texture>,
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn u32_big(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// Takes the DCX off, if there is one.
pub fn unpack(data: &[u8]) -> Result<Vec<u8>, String> {
    if !data.starts_with(b"DCX\0") {
        return Ok(data.to_vec());
    }
    let size = u32_big(data, 0x1C).ok_or("cut off")? as usize;
    let packed = u32_big(data, 0x20).ok_or("cut off")? as usize;
    let body = data.windows(4).take(0x100).position(|w| w == b"DCA\0").ok_or("no body")? + 8;
    let body = data.get(body..body + packed).ok_or("cut off")?;
    let mut out = vec![0; size];
    match data.get(0x28..0x2C) {
        Some(b"KRAK") => {
            let done = oozextract::Extractor::new().read_from_slice(body, &mut out).map_err(|e| format!("{e:?}"))?;
            if done != size { Err(format!("{done} of {size} bytes")) } else { Ok(out) }
        }
        Some(b"DFLT") => {
            flate2::read::ZlibDecoder::new(body).read_exact(&mut out).map_err(|e| e.to_string())?;
            Ok(out)
        }
        kind => Err(format!("packed with {kind:?}")),
    }
}

/// Puts a DCX around the data without making it smaller: textures hardly get smaller, and the game has less to do.
pub fn pack(data: &[u8]) -> Vec<u8> {
    let mut body = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
    body.write_all(data).expect("memory");
    let body = body.finish().expect("memory");
    let mut out = Vec::with_capacity(body.len() + 0x4C);
    let big = |v: u32| v.to_be_bytes();
    out.extend(b"DCX\0");
    for v in [0x11000u32, 0x18, 0x24, 0x44, 0x4C] {
        out.extend(big(v));
    }
    out.extend(b"DCS\0");
    out.extend(big(data.len() as u32));
    out.extend(big(body.len() as u32));
    out.extend(b"DCP\0DFLT");
    for v in [0x20u32, 0x0900_0000, 0, 0, 0, 0x0001_0100] {
        out.extend(big(v));
    }
    out.extend(b"DCA\0");
    out.extend(big(8));
    out.extend(body);
    out
}

/// Where the size and the place of a file stand in a binder, and both.
fn file_of(binder: &[u8], index: usize) -> Option<(usize, usize, usize, usize)> {
    let entry = u32_at(binder, 0x20)? as usize;
    let at = 0x40 + entry * index;
    let place = if matches!(entry, 0x24 | 0x28) { at + 24 } else { at + 16 };
    Some((at + 8, place, u32_at(binder, place)? as usize, u32_at(binder, at + 8)? as usize))
}

/// The binder with other contents for one of its files.
fn exchange(binder: &[u8], index: usize, new: &[u8]) -> Option<Vec<u8>> {
    let count = u32_at(binder, 0xC)? as usize;
    let mut files = (0..count).map(|i| file_of(binder, i).map(|f| (f.2, i))).collect::<Option<Vec<_>>>()?;
    files.sort();
    let mut out = binder.get(..files.first()?.0)?.to_vec();
    for (_, i) in files {
        let (size_at, place_at, place, size) = file_of(binder, i)?;
        let data = if i == index { new } else { binder.get(place..place + size)? };
        out.resize(out.len().next_multiple_of(16), 0);
        let now = out.len() as u32;
        out[place_at..place_at + 4].copy_from_slice(&now.to_le_bytes());
        // The size as it is and the size unpacked, which are the same here.
        for at in [size_at, size_at + 8].into_iter().take(if place_at - size_at > 8 { 2 } else { 1 }) {
            out[at..at + 8].copy_from_slice(&(data.len() as u64).to_le_bytes());
        }
        out.extend(data);
    }
    Some(out)
}

impl Package {
    pub fn read(data: &[u8]) -> Result<Self, String> {
        if data.starts_with(b"BND4") {
            let count = u32_at(data, 0xC).ok_or("cut off")? as usize;
            for i in 0..count {
                let (_, _, place, size) = file_of(data, i).ok_or("cut off")?;
                let file = data.get(place..place + size).ok_or("cut off")?;
                if file.starts_with(b"TPF\0") {
                    return Ok(Self { binder: Some((data.to_vec(), i)), ..Self::read(file)? });
                }
            }
            return Err("a binder without textures".into());
        }
        if !data.starts_with(b"TPF\0") {
            return Err("not a TPF".into());
        }
        let cut = || "cut off".to_owned();
        let count = u32_at(data, 8).ok_or_else(cut)? as usize;
        let head: [u8; 4] = data.get(0xC..0x10).ok_or_else(cut)?.try_into().map_err(|_| cut())?;
        if head[0] != 0 {
            return Err(format!("for platform {}", head[0]));
        }
        let mut textures = Vec::new();
        for i in 0..count {
            let at = 0x10 + i * 0x14;
            let (offset, size) = (u32_at(data, at).ok_or_else(cut)? as usize, u32_at(data, at + 4).ok_or_else(cut)? as usize);
            let kind = data.get(at + 8..at + 12).ok_or_else(cut)?.try_into().map_err(|_| cut())?;
            let name_at = u32_at(data, at + 12).ok_or_else(cut)? as usize;
            if u32_at(data, at + 16) != Some(0) {
                return Err("a texture with extra numbers".into());
            }
            let name = data.get(name_at..).ok_or_else(cut)?;
            let name = if head[2] == 1 {
                let units: Vec<u16> = name.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
                String::from_utf16(&units).map_err(|e| e.to_string())?
            } else {
                name.iter().take_while(|&&c| c != 0).map(|&c| c as char).collect()
            };
            textures.push(Texture { name, kind, dds: data.get(offset..offset + size).ok_or_else(cut)?.to_vec() });
        }
        Ok(Self { binder: None, head, textures })
    }

    pub fn write(&self) -> Vec<u8> {
        let mut names = Vec::new();
        let first = 0x10 + self.textures.len() * 0x14;
        let mut places = Vec::new();
        for t in &self.textures {
            places.push(first + names.len());
            if self.head[2] == 1 {
                names.extend(t.name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
            } else {
                names.extend(t.name.bytes().chain([0]));
            }
        }
        let mut at = (first + names.len()).next_multiple_of(16);
        let begin = at;
        let mut table = Vec::new();
        for (t, name) in self.textures.iter().zip(&places) {
            for v in [at as u32, t.dds.len() as u32, u32::from_le_bytes(t.kind), *name as u32, 0] {
                table.extend(v.to_le_bytes());
            }
            at = (at + t.dds.len()).next_multiple_of(16);
        }
        let mut out = Vec::with_capacity(at);
        out.extend(b"TPF\0");
        out.extend(((at - begin) as u32).to_le_bytes());
        out.extend((self.textures.len() as u32).to_le_bytes());
        out.extend(self.head);
        out.extend(table);
        out.extend(names);
        for t in &self.textures {
            out.resize(out.len().next_multiple_of(16), 0);
            out.extend(&t.dds);
        }
        out.resize(out.len().next_multiple_of(16), 0);
        match &self.binder {
            Some((binder, index)) => exchange(binder, *index, &out).expect("read from it before"),
            None => out,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let texture = |name: &str, n| Texture { name: name.into(), kind: [0, 0, 1, 0], dds: vec![n; 100 + n as usize] };
        let package = Package { binder: None, head: [0, 3, 1, 0], textures: vec![texture("AET001_a", 7), texture("AET001_n", 9)] };
        let read = Package::read(&unpack(&pack(&package.write())).unwrap()).unwrap();
        assert_eq!(read.textures.len(), 2);
        for (a, b) in package.textures.iter().zip(&read.textures) {
            assert_eq!((&a.name, a.kind, &a.dds), (&b.name, b.kind, &b.dds));
        }
    }

    #[test]
    fn inside_of_a_binder() {
        let texture = Texture { name: "c1_a".into(), kind: [0, 0, 1, 0], dds: vec![5; 90] };
        let mut package = Package { binder: None, head: [0, 3, 1, 0], textures: vec![texture] };
        let inner = package.write();
        // Two files: this one and one behind it.
        let mut binder = vec![0u8; 0xA0];
        binder[..4].copy_from_slice(b"BND4");
        binder[0xC] = 2;
        binder[0x20] = 0x24;
        for (i, (size, place)) in [(inner.len(), 0xA0), (4, 0xA0 + inner.len())].into_iter().enumerate() {
            let at = 0x40 + 0x24 * i;
            binder[at + 8..at + 12].copy_from_slice(&(size as u32).to_le_bytes());
            binder[at + 16..at + 20].copy_from_slice(&(size as u32).to_le_bytes());
            binder[at + 24..at + 28].copy_from_slice(&(place as u32).to_le_bytes());
        }
        binder.extend(&inner);
        binder.extend(b"last");
        package = Package::read(&binder).unwrap();
        assert_eq!(package.write(), binder);
        package.textures[0].dds = vec![6; 300];
        let out = package.write();
        assert_eq!(Package::read(&out).unwrap().textures[0].dds, vec![6; 300]);
        let (_, _, place, size) = file_of(&out, 1).unwrap();
        assert_eq!(&out[place..place + size], b"last");
    }
}
