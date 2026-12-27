//! Microsoft Compound File Binary (MS-CFB) container: the structured-storage
//! format AAF files live in (also called OLE2 / "AAF 4K" for version 4).
//!
//! The writer always emits version 4 files (4096-byte sectors, 64-byte mini
//! sectors, 4096-byte mini-stream cutoff), the form the AAF SDK calls
//! "structured storage binary — AAF 4K". The reader accepts both version 3 and
//! version 4 so AAFs written by other tools can be imported.

const FREESECT: u32 = 0xFFFF_FFFF;
const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
const FATSECT: u32 = 0xFFFF_FFFD;
const DIFSECT: u32 = 0xFFFF_FFFC;
const NOSTREAM: u32 = 0xFFFF_FFFF;

const TYPE_STORAGE: u8 = 1;
const TYPE_STREAM: u8 = 2;
const TYPE_ROOT: u8 = 5;
const RED: u8 = 0;
const BLACK: u8 = 1;

const SECTOR: usize = 4096;
const MINI_SECTOR: usize = 64;
const MINI_CUTOFF: usize = 4096;
const ENTRIES_PER_SECTOR: usize = SECTOR / 128;
const FAT_PER_SECTOR: usize = SECTOR / 4;
const HEADER_DIFAT_SLOTS: usize = 109;

/// A directory entry of a compound file: a storage (folder) or a stream (file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Storage {
    pub name: String,
    pub clsid: [u8; 16],
    /// Child storages and streams in MS-CFB order (shorter UTF-16 name first,
    /// then upper-cased UTF-16 code units).
    children: Vec<(String, Child)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Child {
    Storage(Storage),
    Stream(Vec<u8>),
}

/// MS-CFB 2.6.4 ordering: shorter UTF-16 names first, then upper-cased UTF-16
/// code units (a code point whose upper-case form is not a single character is
/// compared unchanged).
fn sort_key(name: &str) -> (usize, Vec<u16>) {
    let len = name.encode_utf16().count();
    let upper: Vec<u16> = name
        .chars()
        .flat_map(|c| {
            let up: String = c.to_uppercase().collect();
            let mut mapped: Vec<u16> = if up.chars().count() == 1 {
                up.encode_utf16().collect()
            } else {
                c.to_string().encode_utf16().collect()
            };
            if mapped.is_empty() {
                mapped.push(0);
            }
            mapped
        })
        .collect();
    (len, upper)
}

impl Storage {
    pub fn new(name: &str, clsid: [u8; 16]) -> Self {
        Self {
            name: name.to_string(),
            clsid,
            children: Vec::new(),
        }
    }

    fn check_name(name: &str) -> Result<(), String> {
        let units = name.encode_utf16().count();
        if units == 0 || units > 31 {
            return Err(format!(
                "structured storage name {name:?} must be 1-31 characters"
            ));
        }
        if name
            .chars()
            .any(|c| matches!(c, '/' | '\\' | ':' | '!') || (c as u32) < 0x20)
        {
            return Err(format!(
                "structured storage name {name:?} contains a forbidden character"
            ));
        }
        Ok(())
    }

    /// Insertion position for a new child name; `Err` on an invalid or
    /// duplicate (case-insensitive) name.
    fn position(&self, name: &str) -> Result<usize, String> {
        Self::check_name(name)?;
        let key = sort_key(name);
        for (index, (existing, _)) in self.children.iter().enumerate() {
            if existing.eq_ignore_ascii_case(name) {
                return Err(format!(
                    "{name:?} already exists in storage {:?}",
                    self.name
                ));
            }
            if key < sort_key(existing) {
                return Ok(index);
            }
        }
        Ok(self.children.len())
    }

    pub fn add_storage(&mut self, storage: Storage) -> Result<(), String> {
        let index = self.position(&storage.name)?;
        self.children
            .insert(index, (storage.name.clone(), Child::Storage(storage)));
        Ok(())
    }

    pub fn add_stream(&mut self, name: &str, data: Vec<u8>) -> Result<(), String> {
        let index = self.position(name)?;
        self.children.insert(index, (name.to_string(), Child::Stream(data)));
        Ok(())
    }

    pub fn storage(&self, name: &str) -> Option<&Storage> {
        self.children.iter().find_map(|(n, child)| match child {
            Child::Storage(s) if n.eq_ignore_ascii_case(name) => Some(s),
            _ => None,
        })
    }

    pub fn stream(&self, name: &str) -> Option<&[u8]> {
        self.children.iter().find_map(|(n, child)| match child {
            Child::Stream(data) if n.eq_ignore_ascii_case(name) => Some(data.as_slice()),
            _ => None,
        })
    }

    pub fn children(&self) -> impl Iterator<Item = (&str, &Child)> {
        self.children.iter().map(|(n, c)| (n.as_str(), c))
    }
}

// ---------------------------------------------------------------------------
// Writer
// ---------------------------------------------------------------------------

struct Entry {
    name: String,
    kind: u8,
    clsid: [u8; 16],
    data: Vec<u8>,
    left: u32,
    right: u32,
    child: u32,
    color: u8,
    start: u32,
    size: u64,
}

impl Entry {
    fn new(name: &str, kind: u8, clsid: [u8; 16], data: Vec<u8>) -> Self {
        Self {
            name: name.to_string(),
            kind,
            clsid,
            data,
            left: NOSTREAM,
            right: NOSTREAM,
            child: NOSTREAM,
            color: BLACK,
            // MS-CFB 2.6.3: a storage's start sector is zero (streams and the
            // root set their own below).
            start: if kind == TYPE_STORAGE { 0 } else { ENDOFCHAIN },
            size: 0,
        }
    }

    fn pack(&self) -> [u8; 128] {
        let mut out = [0u8; 128];
        let units: Vec<u16> = self.name.encode_utf16().take(31).collect();
        for (i, unit) in units.iter().enumerate() {
            out[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
        }
        let name_len = ((units.len() + 1) * 2) as u16;
        out[64..66].copy_from_slice(&name_len.to_le_bytes());
        out[66] = self.kind;
        out[67] = self.color;
        out[68..72].copy_from_slice(&self.left.to_le_bytes());
        out[72..76].copy_from_slice(&self.right.to_le_bytes());
        out[76..80].copy_from_slice(&self.child.to_le_bytes());
        out[80..96].copy_from_slice(&self.clsid);
        // 96..100 state bits, 100..116 creation/modified times: all zero
        out[116..120].copy_from_slice(&self.start.to_le_bytes());
        out[120..128].copy_from_slice(&self.size.to_le_bytes());
        out
    }
}

fn unused_entry() -> [u8; 128] {
    let mut out = [0u8; 128];
    out[67] = RED;
    out[68..80].fill(0xFF);
    out
}

/// Link sorted entry ids as a balanced binary tree. Nodes on an incomplete
/// last level are red, which keeps every root-to-leaf path at the same black
/// height. Returns the root id.
fn build_tree(entries: &mut [Entry], ids: &[usize]) -> u32 {
    fn depth_of(count: usize) -> usize {
        let mut depth = 0usize;
        while (1usize << depth) - 1 < count {
            depth += 1;
        }
        depth
    }
    fn build(
        entries: &mut [Entry],
        part: &[usize],
        level: usize,
        total_depth: usize,
        full: bool,
    ) -> u32 {
        if part.is_empty() {
            return NOSTREAM;
        }
        let middle = part.len() / 2;
        let id = part[middle];
        let left = build(entries, &part[..middle], level + 1, total_depth, full);
        let right = build(entries, &part[middle + 1..], level + 1, total_depth, full);
        let node = &mut entries[id];
        node.left = left;
        node.right = right;
        node.color = if !full && level == total_depth - 1 {
            RED
        } else {
            BLACK
        };
        id as u32
    }
    if ids.is_empty() {
        return NOSTREAM;
    }
    let total_depth = depth_of(ids.len());
    let full = (1usize << total_depth) - 1 == ids.len();
    build(entries, ids, 0, total_depth, full)
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// Serialize `root` as a version 4 compound file whose root CLSID is
/// `root.clsid` (the AAF SDK uses the "AAF 4K" signature there).
pub fn write(root: &Storage) -> Result<Vec<u8>, String> {
    fn walk(storage: &Storage, index: usize, entries: &mut Vec<Entry>) -> Result<(), String> {
        if entries.len() > 0x007F_FFF0 {
            return Err("compound file has too many directory entries".into());
        }
        let mut ids = Vec::new();
        for (name, child) in storage.children() {
            match child {
                Child::Storage(s) => {
                    entries.push(Entry::new(&s.name, TYPE_STORAGE, s.clsid, Vec::new()));
                    let id = entries.len() - 1;
                    ids.push(id);
                    walk(s, id, entries)?;
                }
                Child::Stream(data) => {
                    entries.push(Entry::new(name, TYPE_STREAM, [0u8; 16], data.clone()));
                    ids.push(entries.len() - 1);
                }
            }
        }
        let tree = build_tree(entries, &ids);
        entries[index].child = tree;
        Ok(())
    }

    let mut entries: Vec<Entry> = vec![Entry::new("Root Entry", TYPE_ROOT, root.clsid, Vec::new())];
    walk(root, 0, &mut entries)?;

    // Small streams go to the mini stream; the rest to regular sectors.
    let mut mini: Vec<u8> = Vec::new();
    let mut minifat: Vec<u32> = Vec::new();
    let mut big: Vec<usize> = Vec::new();
    for index in 0..entries.len() {
        if entries[index].kind != TYPE_STREAM {
            continue;
        }
        let size = entries[index].data.len();
        entries[index].size = size as u64;
        if size == 0 {
            entries[index].start = ENDOFCHAIN;
        } else if size < MINI_CUTOFF {
            let count = size.div_ceil(MINI_SECTOR);
            let start = minifat.len() as u32;
            entries[index].start = start;
            for step in 1..count {
                minifat.push(start + step as u32);
            }
            minifat.push(ENDOFCHAIN);
            mini.extend_from_slice(&entries[index].data);
            mini.resize(start_next(&mini), 0);
            fn start_next(mini: &[u8]) -> usize {
                mini.len().div_ceil(MINI_SECTOR) * MINI_SECTOR
            }
        } else {
            big.push(index);
        }
    }
    let dir_sectors = entries.len().div_ceil(ENTRIES_PER_SECTOR);
    let minifat_sectors = (minifat.len() * 4).div_ceil(SECTOR);
    let mini_sectors = mini.len().div_ceil(SECTOR);
    let big_sectors: usize = big
        .iter()
        .map(|&i| entries[i].data.len().div_ceil(SECTOR))
        .sum();
    let data_sectors = dir_sectors + minifat_sectors + mini_sectors + big_sectors;
    let mut fat_sectors = 1usize;
    let mut difat_sectors = 0usize;
    loop {
        let need = (data_sectors + fat_sectors + difat_sectors).div_ceil(FAT_PER_SECTOR);
        let need_difat = need
            .saturating_sub(HEADER_DIFAT_SLOTS)
            .div_ceil(FAT_PER_SECTOR - 1);
        if (need, need_difat) == (fat_sectors, difat_sectors) {
            break;
        }
        fat_sectors = need;
        difat_sectors = need_difat;
        if fat_sectors > 8_000_000 {
            return Err("compound file is too large".into());
        }
    }
    let total = fat_sectors + difat_sectors + data_sectors;
    let mut fat = vec![FREESECT; fat_sectors * FAT_PER_SECTOR];
    let mut position = 0usize;
    let fat_ids: Vec<u32> = (position..position + fat_sectors).map(|s| s as u32).collect();
    for &sector in &fat_ids {
        fat[sector as usize] = FATSECT;
    }
    position += fat_sectors;
    let difat_ids: Vec<u32> = (position..position + difat_sectors)
        .map(|s| s as u32)
        .collect();
    for &sector in &difat_ids {
        fat[sector as usize] = DIFSECT;
    }
    position += difat_sectors;

    fn chain(fat: &mut [u32], first: usize, count: usize) {
        for offset in 0..count {
            fat[first + offset] = if offset + 1 < count {
                (first + offset + 1) as u32
            } else {
                ENDOFCHAIN
            };
        }
    }

    let dir_start = position;
    chain(&mut fat, position, dir_sectors);
    position += dir_sectors;
    let minifat_start = if minifat_sectors > 0 {
        let start = position;
        chain(&mut fat, position, minifat_sectors);
        position += minifat_sectors;
        start as u32
    } else {
        ENDOFCHAIN
    };
    if mini_sectors > 0 {
        entries[0].start = position as u32;
        entries[0].size = mini.len() as u64;
        chain(&mut fat, position, mini_sectors);
        position += mini_sectors;
    } else {
        entries[0].start = ENDOFCHAIN;
        entries[0].size = 0;
    }
    for &index in &big {
        let count = entries[index].data.len().div_ceil(SECTOR);
        entries[index].start = position as u32;
        chain(&mut fat, position, count);
        position += count;
    }
    if position != total {
        return Err("internal error: compound file sector accounting drifted".into());
    }

    // Header sector.
    let mut out: Vec<u8> = Vec::with_capacity((total + 1) * SECTOR);
    out.extend_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    out.extend_from_slice(&root.clsid);
    out.extend_from_slice(&0x003Eu16.to_le_bytes()); // minor version 3.62
    out.extend_from_slice(&4u16.to_le_bytes()); // major version 4
    out.extend_from_slice(&0xFFFEu16.to_le_bytes()); // little endian
    out.extend_from_slice(&12u16.to_le_bytes()); // sector shift: 4096-byte sectors
    out.extend_from_slice(&6u16.to_le_bytes()); // mini sector shift: 64 bytes
    out.extend_from_slice(&[0u8; 6]); // reserved
    put_u32(&mut out, 0); // number of directory sectors (0 for version 4)
    put_u32(&mut out, fat_sectors as u32);
    put_u32(&mut out, dir_start as u32);
    put_u32(&mut out, 0); // transaction signature
    put_u32(&mut out, MINI_CUTOFF as u32);
    put_u32(&mut out, minifat_start);
    put_u32(&mut out, minifat_sectors as u32);
    put_u32(&mut out, difat_ids.first().copied().unwrap_or(ENDOFCHAIN));
    put_u32(&mut out, difat_sectors as u32);
    for slot in 0..HEADER_DIFAT_SLOTS {
        put_u32(&mut out, fat_ids.get(slot).copied().unwrap_or(FREESECT));
    }
    out.resize(SECTOR, 0);

    // FAT sectors.
    for &sector in &fat {
        put_u32(&mut out, sector);
    }
    // DIFAT sectors list the FAT sectors past the 109 header slots.
    for number in 0..difat_ids.len() {
        let start = HEADER_DIFAT_SLOTS + number * (FAT_PER_SECTOR - 1);
        for slot in 0..FAT_PER_SECTOR - 1 {
            put_u32(
                &mut out,
                fat_ids.get(start + slot).copied().unwrap_or(FREESECT),
            );
        }
        let following = difat_ids.get(number + 1).copied().unwrap_or(ENDOFCHAIN);
        put_u32(&mut out, following);
    }
    // Directory sectors.
    for entry in &entries {
        out.extend_from_slice(&entry.pack());
    }
    for _ in entries.len()..dir_sectors * ENTRIES_PER_SECTOR {
        out.extend_from_slice(&unused_entry());
    }
    // Mini FAT. Unused slots past the last used mini sector must be FREESECT:
    // readers such as pyaaf2 derive the mini stream size from the last
    // non-free slot.
    for &next in &minifat {
        put_u32(&mut out, next);
    }
    for _ in minifat.len()..minifat_sectors * FAT_PER_SECTOR {
        put_u32(&mut out, FREESECT);
    }
    // Mini stream.
    out.extend_from_slice(&mini);
    out.resize(out.len() + (mini_sectors * SECTOR - mini.len()), 0);
    // Large streams.
    for &index in &big {
        out.extend_from_slice(&entries[index].data);
        let padded = entries[index].data.len().div_ceil(SECTOR) * SECTOR;
        out.resize(out.len() - entries[index].data.len() + padded, 0);
    }
    if out.len() != (total + 1) * SECTOR {
        return Err(format!(
            "internal error: compound file length {} does not match {} sectors",
            out.len(),
            total + 1
        ));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Reader
// ---------------------------------------------------------------------------

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    data.get(at..at + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    data.get(at..at + 8).map(|b| {
        u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    })
}

struct DirEntry {
    name: String,
    kind: u8,
    left: u32,
    right: u32,
    child: u32,
    clsid: [u8; 16],
    start: u32,
    size: u64,
}

/// Parse a compound file into its directory tree with every stream
/// materialised. Accepts version 3 (512-byte sectors) and version 4
/// (4096-byte sectors).
pub fn read(bytes: &[u8]) -> Result<Storage, String> {
    const SIGNATURE: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    if bytes.len() < 512 || bytes[..8] != SIGNATURE {
        return Err("not a compound file (bad signature)".into());
    }
    let major = u16_at(bytes, 26).ok_or("truncated compound file header")?;
    if u16_at(bytes, 28) != Some(0xFFFE) {
        return Err("compound file is big-endian or corrupt".into());
    }
    let sector_shift = u16_at(bytes, 30).ok_or("truncated header")? as usize;
    let mini_shift = u16_at(bytes, 32).ok_or("truncated header")? as usize;
    if !matches!((major, sector_shift, mini_shift), (3, 9, 6) | (4, 12, 6)) {
        return Err(format!(
            "unsupported compound file version {major} (sector shift {sector_shift}, mini shift {mini_shift})"
        ));
    }
    let sector = 1usize << sector_shift;
    let mini_sector = 1usize << mini_shift;
    let cutoff = u32_at(bytes, 56).ok_or("truncated header")? as usize;
    let num_fat = u32_at(bytes, 44).ok_or("truncated header")? as usize;
    let first_dir = u32_at(bytes, 48).ok_or("truncated header")?;
    let first_minifat = u32_at(bytes, 60).ok_or("truncated header")?;
    let num_minifat = u32_at(bytes, 64).ok_or("truncated header")? as usize;
    let first_difat = u32_at(bytes, 68).ok_or("truncated header")?;
    let num_difat = u32_at(bytes, 72).ok_or("truncated header")? as usize;
    if bytes.len() < sector {
        return Err("truncated compound file".into());
    }
    let sector_data = |id: u32| -> Result<&[u8], String> {
        let start = (id as usize)
            .checked_add(1)
            .and_then(|n| n.checked_mul(sector))
            .ok_or("sector id overflow")?;
        bytes
            .get(start..start + sector)
            .ok_or_else(|| format!("compound file sector {id} is outside the file"))
    };

    // DIFAT: 109 ids in the header, then the DIFAT sector chain.
    let mut fat_ids: Vec<u32> = Vec::with_capacity(num_fat);
    for slot in 0..HEADER_DIFAT_SLOTS {
        let id = u32_at(bytes, 76 + slot * 4).ok_or("truncated header")?;
        if id != FREESECT && id != ENDOFCHAIN {
            fat_ids.push(id);
        }
    }
    let per_difat = sector / 4 - 1;
    let mut next_difat = first_difat;
    let mut seen_difat = 0usize;
    while next_difat != ENDOFCHAIN
        && next_difat != FREESECT
        && seen_difat < num_difat
    {
        let block = sector_data(next_difat)?;
        for slot in 0..per_difat {
            let id = u32_at(block, slot * 4).ok_or("truncated DIFAT sector")?;
            if id != FREESECT && id != ENDOFCHAIN {
                fat_ids.push(id);
            }
        }
        next_difat = u32_at(block, per_difat * 4).ok_or("truncated DIFAT sector")?;
        seen_difat += 1;
    }
    if fat_ids.len() < num_fat || num_fat == 0 {
        return Err(format!(
            "compound file lists {num_fat} FAT sectors but only {} DIFAT entries resolve",
            fat_ids.len()
        ));
    }
    fat_ids.truncate(num_fat);
    let mut fat: Vec<u32> = Vec::with_capacity(num_fat * (sector / 4));
    for &id in &fat_ids {
        let block = sector_data(id)?;
        for chunk in block.chunks_exact(4) {
            fat.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
    }

    fn read_sector_chain<'a>(
        fat: &[u32],
        sector_data: &dyn Fn(u32) -> Result<&'a [u8], String>,
        first: u32,
        max_len: Option<usize>,
    ) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut current = first;
        let mut guard = 0usize;
        while current != ENDOFCHAIN && current != FREESECT {
            let next = *fat
                .get(current as usize)
                .ok_or_else(|| format!("compound file chain points to sector {current} beyond the FAT"))?;
            out.extend_from_slice(sector_data(current)?);
            if let Some(limit) = max_len {
                if out.len() >= limit {
                    break;
                }
            }
            current = next;
            guard += 1;
            if guard > fat.len() {
                return Err("compound file sector chain loops".into());
            }
        }
        Ok(out)
    }

    let dir_bytes = read_sector_chain(&fat, &sector_data, first_dir, None)?;
    let mut entries: Vec<DirEntry> = Vec::new();
    for chunk in dir_bytes.chunks_exact(128) {
        let name_len = u16::from_le_bytes([chunk[64], chunk[65]]) as usize;
        let units = (name_len / 2).saturating_sub(1).min(31);
        let name_units: Vec<u16> = chunk[..64]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take(units)
            .collect();
        let mut clsid = [0u8; 16];
        clsid.copy_from_slice(&chunk[80..96]);
        let size_raw = u64_at(chunk, 120).unwrap_or(0);
        entries.push(DirEntry {
            name: String::from_utf16_lossy(&name_units),
            kind: chunk[66],
            left: u32_at(chunk, 68).unwrap_or(NOSTREAM),
            right: u32_at(chunk, 72).unwrap_or(NOSTREAM),
            child: u32_at(chunk, 76).unwrap_or(NOSTREAM),
            clsid,
            start: u32_at(chunk, 116).unwrap_or(ENDOFCHAIN),
            size: if major == 3 {
                size_raw & 0xFFFF_FFFF
            } else {
                size_raw
            },
        });
    }
    if entries.is_empty() || entries[0].kind != TYPE_ROOT {
        return Err("compound file has no root directory entry".into());
    }

    // Mini FAT and the mini stream kept in the root entry.
    let mut minifat: Vec<u32> = Vec::new();
    if num_minifat > 0 && first_minifat != ENDOFCHAIN && first_minifat != FREESECT {
        let raw = read_sector_chain(&fat, &sector_data, first_minifat, Some(num_minifat * sector))?;
        for chunk in raw.chunks_exact(4).take(num_minifat * (sector / 4)) {
            minifat.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
    }
    let mini: Vec<u8> = if entries[0].size > 0
        && entries[0].start != ENDOFCHAIN
        && entries[0].start != FREESECT
    {
        let mut data = read_sector_chain(
            &fat,
            &sector_data,
            entries[0].start,
            Some(entries[0].size as usize),
        )?;
        data.truncate(entries[0].size as usize);
        data
    } else {
        Vec::new()
    };

    let stream_bytes = |entry: &DirEntry| -> Result<Vec<u8>, String> {
        if entry.size == 0 {
            return Ok(Vec::new());
        }
        let size = entry.size as usize;
        let mut data = if size < cutoff && entry.kind == TYPE_STREAM {
            let mut out = Vec::with_capacity(size);
            let mut current = entry.start;
            let mut guard = 0usize;
            while current != ENDOFCHAIN && current != FREESECT {
                let index = current as usize;
                let next = *minifat
                    .get(index)
                    .ok_or("compound file mini-stream chain is out of range")?;
                let start = index * mini_sector;
                out.extend_from_slice(
                    mini.get(start..start + mini_sector)
                        .ok_or("compound file mini stream is truncated")?,
                );
                current = next;
                guard += 1;
                if guard > minifat.len() || out.len() >= size {
                    break;
                }
            }
            out
        } else {
            read_sector_chain(&fat, &sector_data, entry.start, Some(size))?
        };
        if data.len() < size {
            return Err(format!(
                "compound file stream {:?} is truncated ({} of {} bytes)",
                entry.name,
                data.len(),
                size
            ));
        }
        data.truncate(size);
        Ok(data)
    };

    fn collect_siblings(entries: &[DirEntry], root_child: u32) -> Result<Vec<u32>, String> {
        let mut out = Vec::new();
        let mut stack = vec![(root_child, 0usize)];
        while let Some((id, depth)) = stack.pop() {
            if id == NOSTREAM || id == FREESECT {
                continue;
            }
            if depth > 128 {
                return Err("compound file sibling tree is too deep".into());
            }
            let entry = entries
                .get(id as usize)
                .ok_or("compound file sibling id out of range")?;
            out.push(id);
            stack.push((entry.left, depth + 1));
            stack.push((entry.right, depth + 1));
            if out.len() > entries.len() {
                return Err("compound file sibling tree loops".into());
            }
        }
        Ok(out)
    }

    fn build(
        entries: &[DirEntry],
        id: u32,
        stream_bytes: &dyn Fn(&DirEntry) -> Result<Vec<u8>, String>,
        depth: usize,
    ) -> Result<Storage, String> {
        if depth > 128 {
            return Err("compound file directory tree is too deep".into());
        }
        let entry = entries
            .get(id as usize)
            .ok_or("compound file directory id out of range")?;
        let mut storage = Storage::new(&entry.name, entry.clsid);
        for child_id in collect_siblings(entries, entry.child)? {
            let child = &entries[child_id as usize];
            match child.kind {
                TYPE_STORAGE => {
                    let nested = build(entries, child_id, stream_bytes, depth + 1)?;
                    storage.children.push((nested.name.clone(), Child::Storage(nested)));
                }
                TYPE_STREAM => {
                    let data = stream_bytes(child)?;
                    storage.children.push((child.name.clone(), Child::Stream(data)));
                }
                _ => {}
            }
        }
        storage
            .children
            .sort_by(|a, b| sort_key(&a.0).cmp(&sort_key(&b.0)));
        Ok(storage)
    }

    build(&entries, 0, &stream_bytes, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Storage {
        let mut root = Storage::new("Root Entry", [1u8; 16]);
        let mut s1 = Storage::new("Header-2", [2u8; 16]);
        s1.add_stream("properties", vec![7u8; 100]).unwrap();
        s1.add_stream("big", vec![9u8; 10_000]).unwrap();
        s1.add_stream("empty", Vec::new()).unwrap();
        root.add_storage(s1).unwrap();
        let mut s2 = Storage::new("MetaDictionary-1", [3u8; 16]);
        for index in 0..40 {
            let mut child = Storage::new(&format!("Items{{{index:x}}}"), [4u8; 16]);
            child
                .add_stream("properties", format!("item-{index}").into_bytes())
                .unwrap();
            s2.add_storage(child).unwrap();
        }
        root.add_storage(s2).unwrap();
        root.add_stream("referenced properties", vec![0x4C, 0, 0, 0, 0, 0, 0])
            .unwrap();
        root
    }

    #[test]
    fn version4_round_trip_preserves_tree_and_bytes() {
        let root = sample();
        let bytes = write(&root).unwrap();
        assert_eq!(bytes.len() % SECTOR, 0);
        assert_eq!(&bytes[..8], &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        assert_eq!(u16_at(&bytes, 26), Some(4));
        assert_eq!(u16_at(&bytes, 30), Some(12));
        let back = read(&bytes).unwrap();
        assert_eq!(back.name, "Root Entry");
        assert_eq!(back.clsid, [1u8; 16]);
        let header = back.storage("Header-2").unwrap();
        assert_eq!(header.clsid, [2u8; 16]);
        assert_eq!(header.stream("properties").unwrap(), &[7u8; 100][..]);
        assert_eq!(header.stream("big").unwrap(), &[9u8; 10_000][..]);
        assert!(header.stream("empty").unwrap().is_empty());
        let meta = back.storage("MetaDictionary-1").unwrap();
        for index in 0..40 {
            let child = meta.storage(&format!("Items{{{index:x}}}")).unwrap();
            assert_eq!(
                child.stream("properties").unwrap(),
                format!("item-{index}").into_bytes()
            );
        }
        assert_eq!(
            back.stream("referenced properties").unwrap(),
            &[0x4C, 0, 0, 0, 0, 0, 0]
        );
        assert!(back.storage("missing").is_none());
    }

    #[test]
    fn rejects_bad_names_and_non_compound_data() {
        let mut root = Storage::new("Root Entry", [0u8; 16]);
        assert!(root.add_stream("bad/name", vec![1]).is_err());
        assert!(root.add_stream("", vec![1]).is_err());
        assert!(root.add_stream(&"x".repeat(32), vec![1]).is_err());
        root.add_stream("dup", vec![1]).unwrap();
        assert!(root.add_stream("DUP", vec![2]).is_err());
        assert!(write(&root).is_ok());
        assert!(read(b"not a compound file").is_err());
        let mut bytes = write(&sample()).unwrap();
        bytes[30] = 10; // sector shift that matches neither version 3 nor 4
        assert!(read(&bytes).is_err());
        // Truncated file: sectors are missing.
        let short = &bytes[..SECTOR * 3];
        assert!(read(short).is_err());
    }
}
