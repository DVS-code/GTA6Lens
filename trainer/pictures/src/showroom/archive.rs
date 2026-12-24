//! Reads vehicle showroom textures from a local game archive.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::{bcpack, bcn_decode};

const ETPF_VERSION: u32 = 634;
const MAX_CHUNKS: usize = 1_000_002;
const MAX_TEXTURES: usize = 250_000;

// AMD Gfx10/RDNA2 (RbPlus) intra-tile bit permutations for 8-byte (BC1) and 16-byte (BC3/BC7) blocks.
const PAT_4K_8B: [i8; 12] = [0, 0, 0, 1, -1, -2, 2, 3, -3, 4, -4, 5];
const PAT_4K_16B: [i8; 12] = [0, 0, 0, 0, -1, -2, 1, 2, -3, 3, -4, 4];
const PAT_64K_8B: [i8; 16] = [0, 0, 0, 1, -1, 2, 3, -2, -3, 4, -4, 5, -5, 6, -6, 7];
const PAT_64K_16B: [i8; 16] = [0, 0, 0, 0, 1, -1, 2, -2, -3, 3, -4, 4, -5, 5, -6, 6];


#[derive(Clone, Copy)]
struct Rds5Chunk {
    virt: u64,
    size: u32,
    phys: u64,
    packed: u32,
    codec: u8,
}

#[derive(Clone, Copy)]
struct EtpfDesc {
    width: u32,
    height: u32,
    format: u32,
    mode: u32,
    base: u64,
    span: u64,
}

pub(super) struct TtpfIndex {
    path: PathBuf,
    chunks: Vec<Rds5Chunk>,
    descs: Vec<EtpfDesc>,
    /// Sorted `asset_key` table matching `descs` 1:1 (binary-searchable!).
    asset_keys: Vec<u64>,
}


#[inline]
fn align_up(v: u64, a: u64) -> u64 {
    (v + a - 1) / a * a
}

#[inline]
fn read_u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

#[inline]
fn read_u64_le(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(b[off..off + 8].try_into().unwrap())
}

impl TtpfIndex {
    pub(super) fn open(path: &Path) -> Option<Self> {
        let mut f = File::open(path).ok()?;
        let file_len = f.metadata().ok()?.len();
        if file_len < 256 {
            return None;
        }
        let mut hdr = [0u8; 24];
        f.read_exact(&mut hdr).ok()?;
        if &hdr[0..4] != b"RDS5" {
            return None;
        }
        let count = read_u32_le(&hdr, 4) as usize;
        let size_word = read_u64_le(&hdr, 8);
        let virtual_size = size_word & 0x00FF_FFFF_FFFF_FFFF;
        if count < 3 || count > MAX_CHUNKS || (size_word >> 56) != 22 || virtual_size < 4096 {
            return None;
        }
        let chunk_count = count - 2;
        let table_bytes = (count - 1) * 8;
        let table_end = 24u64 + table_bytes as u64;
        let etpf_off = align_up(table_end, 256);
        if etpf_off + 16 > file_len {
            return None;
        }

        let mut table = vec![0u8; table_bytes];
        f.read_exact(&mut table).ok()?;

        let mut chunks = Vec::with_capacity(chunk_count);
        for i in 0..chunk_count {
            let v = read_u64_le(&table, i * 8);
            let nxt = read_u64_le(&table, (i + 1) * 8);
            let start = (v & 0x03FF_FFFF) * 256;
            let end = (nxt & 0x03FF_FFFF) * 256;
            let virt = ((v >> 30) & 0x003F_FFFF) * 4096;
            let vend = ((nxt >> 30) & 0x003F_FFFF) * 4096;
            let pad = v >> 52;
            let codec = ((v >> 26) & 15) as u8;
            if end < start + pad || vend <= virt || end > file_len
                || vend - virt > 8 * 1024 * 1024 || end - start > 8 * 1024 * 1024 {
                return None;
            }
            chunks.push(Rds5Chunk {
                virt,
                size: (vend - virt) as u32,
                phys: start,
                packed: (end - start - pad) as u32,
                codec,
            });
        }

        f.seek(SeekFrom::Start(etpf_off)).ok()?;
        let mut eh = [0u8; 16];
        f.read_exact(&mut eh).ok()?;
        if &eh[0..4] != b"ETPF" || read_u32_le(&eh, 4) != ETPF_VERSION {
            return None;
        }
        let tex_count = read_u32_le(&eh, 8) as usize;
        let area = read_u32_le(&eh, 12) as usize;
        if tex_count == 0 || tex_count > MAX_TEXTURES || area < tex_count * 16 {
            return None;
        }
        // Bounds the allocation and ensures that descriptor and key tables both fit.
        let meta_len = area.checked_add(tex_count.checked_mul(32)?)?;
        if meta_len > 32 * 1024 * 1024 || tex_count.checked_mul(24)? > meta_len {
            return None;
        }
        if etpf_off + 16 + meta_len as u64 > file_len {
            return None;
        }
        let mut meta = vec![0u8; meta_len];
        f.read_exact(&mut meta).ok()?;

        let mut descs = Vec::with_capacity(tex_count);
        let mut asset_keys = Vec::with_capacity(tex_count);
        let key_base = tex_count * 16;
        for i in 0..tex_count {
            let r = &meta[i * 16..i * 16 + 16];
            let a = read_u32_le(r, 0);
            let b = read_u32_le(r, 4);
            let c = read_u32_le(r, 8);
            let width = (a & 0x3FFF) + 1;
            let height = ((a >> 14) & 0x3FFF) + 1;
            let format = (b >> 3) & 0x7F;
            let mode = b >> 23;
            let base = u64::from(c & 0x001F_FFFF) * 4096;
            descs.push(EtpfDesc {
                width,
                height,
                format,
                mode,
                base,
                span: 0,
            });
            asset_keys.push(read_u64_le(&meta, key_base + i * 8));
        }
        for i in 0..tex_count {
            let next_base = if i + 1 < tex_count {
                descs[i + 1].base
            } else {
                virtual_size
            };
            descs[i].span = next_base.saturating_sub(descs[i].base);
        }

        Some(Self {
            path: path.to_path_buf(),
            chunks,
            descs,
            asset_keys,
        })
    }

    pub(super) fn find_by_key(&self, key: u64) -> Option<usize> {
        // ETPF asset_keys are sorted in ascending u64 order; fall back to linear scan if unsorted.
        if let Ok(i) = self.asset_keys.binary_search(&key) {
            return Some(i);
        }
        self.asset_keys.iter().position(|&k| k == key)
    }

    pub(super) fn decode(&self, idx: usize, bc_tables: &bcpack::Tables) -> Option<Vec<u8>> {
        let d = *self.descs.get(idx)?;
        if d.width != 512 || d.height != 256 || d.span == 0 {
            return None;
        }
        let eb = match d.format {
            71 | 72 => 8usize,
            77 | 78 | 98 | 99 => 16usize,
            _ => return None,
        };
        let bw_blocks = (d.width as usize).div_ceil(4);
        let bh_blocks = (d.height as usize).div_ceil(4);
        let tile_mode = (d.mode >> 1) & 0xF;
        let tile_bytes: usize = if tile_mode == 0 { 65536 } else { 4096 };
        let (tile_bw, tile_bh) = match (tile_bytes, eb) {
            (65536, 16) => (64usize, 64usize),
            (65536, 8) => (128usize, 64usize),
            (4096, 16) => (16usize, 16usize),
            (4096, 8) => (32usize, 16usize),
            _ => return None,
        };
        let padded_w = bw_blocks.div_ceil(tile_bw) * tile_bw;
        let padded_h = bh_blocks.div_ceil(tile_bh) * tile_bh;
        let top_mip_bytes = (padded_w / tile_bw) * (padded_h / tile_bh) * tile_bytes;
        if (top_mip_bytes as u64) > d.span {
            return None;
        }
        // In GFX10 compact mip layout, mip 0 sits at the END of the texture allocation!
        let mip0_virt_start = d.base + d.span - (top_mip_bytes as u64);
        let tiled = self.read_virtual_range(mip0_virt_start, top_mip_bytes, bc_tables)?;

        let linear = detile_2d(
            &tiled,
            bw_blocks,
            bh_blocks,
            padded_w,
            eb,
            tile_bytes,
            tile_bw,
            tile_bh,
        );
        let rgba = bcn_decode::decode_bcn_rgba(
            d.format,
            &linear,
            d.width as usize,
            d.height as usize,
        )?;

        let mut pixels = Vec::with_capacity(super::PIXEL_BYTES);
        for y in 0..256 / 2 {
            for x in 0..512 / 2 {
                let at = (y * 1024 + x * 2) * 4;
                for c in 0..4 {
                    let sum = u16::from(rgba[at + c])
                        + u16::from(rgba[at + 4 + c])
                        + u16::from(rgba[at + 2048 + c])
                        + u16::from(rgba[at + 2052 + c]);
                    pixels.push(((sum + 2) / 4) as u8);
                }
            }
        }
        Some(pixels)
    }

    fn read_virtual_range(
        &self,
        start: u64,
        size: usize,
        bc_tables: &bcpack::Tables,
    ) -> Option<Vec<u8>> {
        let end = start + size as u64;
        let mut i = self
            .chunks
            .partition_point(|c| c.virt <= start)
            .saturating_sub(1);
        let mut f = File::open(&self.path).ok()?;
        let mut out = vec![0u8; size];
        let mut covered = start;
        let mut packed_buf = Vec::new();
        let mut chunk_buf = Vec::new();

        while i < self.chunks.len() && self.chunks[i].virt < end {
            let c = self.chunks[i];
            if c.virt > covered {
                return None;
            }
            let csize = c.size as usize;
            packed_buf.resize(c.packed as usize, 0);
            f.seek(SeekFrom::Start(c.phys)).ok()?;
            f.read_exact(&mut packed_buf).ok()?;

            chunk_buf.resize(csize, 0);
            match c.codec {
                0 => {
                    if packed_buf.len() != csize {
                        return None;
                    }
                    chunk_buf.copy_from_slice(&packed_buf);
                }
                8 => {
                    let config = zlib_rs::InflateConfig::default();
                    let (decoded, rc) =
                        zlib_rs::decompress_slice(&mut chunk_buf, &packed_buf, config);
                    if rc != zlib_rs::ReturnCode::Ok || decoded.len() != csize {
                        return None;
                    }
                }
                1 | 3 | 4 | 5 | 6 | 7 => {
                    bcpack::decode(c.codec, &packed_buf, &mut chunk_buf, bc_tables).ok()?;
                }
                _ => return None,
            }

            let lo = covered.max(c.virt);
            let hi = end.min(c.virt + c.size as u64);
            let src_off = (lo - c.virt) as usize;
            let dst_off = (lo - start) as usize;
            let len = (hi - lo) as usize;
            out[dst_off..dst_off + len].copy_from_slice(&chunk_buf[src_off..src_off + len]);
            covered = hi;
            i += 1;
        }
        (covered == end).then_some(out)
    }
}

#[allow(clippy::too_many_arguments)]
fn detile_2d(
    tiled: &[u8],
    bw: usize,
    bh: usize,
    padded_w: usize,
    eb: usize,
    tile_bytes: usize,
    tile_bw: usize,
    tile_bh: usize,
) -> Vec<u8> {
    let pat: &[i8] = match (tile_bytes, eb) {
        (65536, 16) => &PAT_64K_16B,
        (65536, 8) => &PAT_64K_8B,
        (4096, 16) => &PAT_4K_16B,
        _ => &PAT_4K_8B,
    };
    let tiles_x = padded_w / tile_bw;
    let row_stride = tiles_x * tile_bytes;

    let mut x_offs = vec![0usize; bw];
    for (x, slot) in x_offs.iter_mut().enumerate() {
        let mut o = (x / tile_bw) * tile_bytes;
        for (bit, &s) in pat.iter().enumerate() {
            if s > 0 && ((x >> (s - 1)) & 1) != 0 {
                o |= 1usize << bit;
            }
        }
        *slot = o;
    }

    let mut out = vec![0u8; bw * bh * eb];
    for y in 0..bh {
        let mut y_base = (y / tile_bh) * row_stride;
        for (bit, &s) in pat.iter().enumerate() {
            if s < 0 && ((y >> (-s - 1)) & 1) != 0 {
                y_base |= 1usize << bit;
            }
        }
        let dst_row = y * bw * eb;
        for (x, &xo) in x_offs.iter().enumerate() {
            let src = y_base + xo;
            let dst = dst_row + x * eb;
            if src + eb <= tiled.len() {
                out[dst..dst + eb].copy_from_slice(&tiled[src..src + eb]);
            }
        }
    }
    out
}

