//! Complete R–W CD+G subchannel virtual machine (`300x216` RGBA, 300 packs/sec)
//! with 5-second keyframe snapshots for instant seek equivalence (HC03).

pub const CDG_WIDTH: usize = 300;
pub const CDG_HEIGHT: usize = 216;
pub const CDG_PACK_SIZE: usize = 24;
pub const CDG_PACKS_PER_SEC: usize = 300;
pub const CDG_COMMAND_MASK: u8 = 0x3F;
pub const CDG_COMMAND_ID: u8 = 0x09;

const KEYFRAME_INTERVAL_PACKS: usize = CDG_PACKS_PER_SEC * 5; // 5 seconds = 1500 packs
const TILE_W: usize = 6;
const TILE_H: usize = 12;
const BORDER_X: usize = 6;
const BORDER_Y: usize = 12;

pub const OP_MEMORY_PRESET: u8 = 1;
pub const OP_BORDER_PRESET: u8 = 2;
pub const OP_TILE_BLOCK: u8 = 6;
pub const OP_SCROLL_PRESET: u8 = 20;
pub const OP_SCROLL_COPY: u8 = 24;
pub const OP_DEFINE_TRANSPARENT: u8 = 28;
pub const OP_LOAD_CLUT_LOW: u8 = 30;
pub const OP_LOAD_CLUT_HIGH: u8 = 31;
pub const OP_TILE_BLOCK_XOR: u8 = 38;

#[derive(Clone, PartialEq, Eq)]
struct CdgState {
    pixels: Vec<u8>, // CDG_WIDTH * CDG_HEIGHT color indices (0..=15)
    clut: [[u8; 4]; 16],
    border_color: u8,
    transparent_color: Option<u8>,
    h_offset: u8,
    v_offset: u8,
    pack_index: usize,
}

impl Default for CdgState {
    fn default() -> Self {
        Self {
            pixels: vec![0u8; CDG_WIDTH * CDG_HEIGHT],
            clut: [[0, 0, 0, 255]; 16],
            border_color: 0,
            transparent_color: None,
            h_offset: 0,
            v_offset: 0,
            pack_index: 0,
        }
    }
}

/// Pure-Rust CD+G stream player with keyframe indexing for arbitrary seeking.
pub struct CdgPlayer {
    packs: Vec<[u8; CDG_PACK_SIZE]>,
    keyframes: Vec<CdgState>,
    state: CdgState,
    first_draw_ms: Option<u64>,
    last_draw_ms: Option<u64>,
    dirty: bool,
}

impl CdgPlayer {
    /// Parses raw `.cdg` bytes into 24-byte packs, pre-indexes 5-second keyframes,
    /// and records first/last visual draw timestamps for silence-trimming safety.
    #[must_use]
    pub fn from_bytes(raw: &[u8]) -> Self {
        let packs = raw.as_chunks::<CDG_PACK_SIZE>().0.to_vec();
        let count = packs.len();

        let mut scan_state = CdgState::default();
        let mut keyframes = Vec::with_capacity(count / KEYFRAME_INTERVAL_PACKS + 1);
        keyframes.push(scan_state.clone());

        let mut first_draw_ms: Option<u64> = None;
        let mut last_draw_ms: Option<u64> = None;

        for (idx, pack) in packs.iter().enumerate() {
            let is_draw = apply_pack(&mut scan_state, pack);
            scan_state.pack_index = idx + 1;
            if is_draw {
                let ms = pack_index_to_ms(idx);
                if first_draw_ms.is_none() {
                    first_draw_ms = Some(ms);
                }
                last_draw_ms = Some(ms);
            }
            if scan_state.pack_index % KEYFRAME_INTERVAL_PACKS == 0 {
                keyframes.push(scan_state.clone());
            }
        }

        Self {
            packs,
            keyframes,
            state: CdgState::default(),
            first_draw_ms,
            last_draw_ms,
            dirty: true,
        }
    }

    #[must_use]
    pub fn pack_count(&self) -> usize {
        self.packs.len()
    }

    #[must_use]
    pub fn duration_ms(&self) -> u64 {
        ((self.packs.len() as u64) * 1_000).div_ceil(CDG_PACKS_PER_SEC as u64)
    }

    #[must_use]
    pub fn first_draw_ms(&self) -> Option<u64> {
        self.first_draw_ms
    }

    #[must_use]
    pub fn last_draw_ms(&self) -> Option<u64> {
        self.last_draw_ms
    }

    /// Advances or seeks the VM to `target_ms`, returning true if visual state changed.
    pub fn seek_ms(&mut self, target_ms: u64) -> bool {
        let target_pack = ms_to_pack_index(target_ms).min(self.packs.len());
        if target_pack == self.state.pack_index {
            return false;
        }

        if target_pack < self.state.pack_index {
            let kf_idx = (target_pack / KEYFRAME_INTERVAL_PACKS).min(self.keyframes.len() - 1);
            self.state = self.keyframes[kf_idx].clone();
            self.dirty = true;
        } else if target_pack.saturating_sub(self.state.pack_index) >= KEYFRAME_INTERVAL_PACKS {
            let kf_idx = (target_pack / KEYFRAME_INTERVAL_PACKS).min(self.keyframes.len() - 1);
            if self.keyframes[kf_idx].pack_index > self.state.pack_index {
                self.state = self.keyframes[kf_idx].clone();
                self.dirty = true;
            }
        }

        while self.state.pack_index < target_pack {
            let pack = &self.packs[self.state.pack_index];
            apply_pack(&mut self.state, pack);
            self.state.pack_index += 1;
            self.dirty = true;
        }

        let changed = self.dirty;
        self.dirty = false;
        changed
    }

    /// Renders the current `300x216` framebuffer into RGBA8888 (`300 * 216 * 4` bytes),
    /// applying border masking, transparent color index, and pixel scroll offsets.
    #[must_use]
    pub fn render_rgba(&self) -> Vec<u8> {
        let mut out = vec![0u8; CDG_WIDTH * CDG_HEIGHT * 4];
        self.render_rgba_into(&mut out);
        out
    }

    pub fn render_rgba_into(&self, out: &mut [u8]) {
        assert_eq!(out.len(), CDG_WIDTH * CDG_HEIGHT * 4);
        let h_off = usize::from(self.state.h_offset);
        let v_off = usize::from(self.state.v_offset);

        for y in 0..CDG_HEIGHT {
            let in_border_y = !(BORDER_Y..(CDG_HEIGHT - BORDER_Y)).contains(&y);
            for x in 0..CDG_WIDTH {
                let in_border_x = !(BORDER_X..(CDG_WIDTH - BORDER_X)).contains(&x);
                let color_idx = if in_border_x || in_border_y {
                    self.state.border_color & 0x0F
                } else {
                    let sx = (x + h_off).min(CDG_WIDTH - 1);
                    let sy = (y + v_off).min(CDG_HEIGHT - 1);
                    self.state.pixels[sy * CDG_WIDTH + sx] & 0x0F
                };

                let dst = (y * CDG_WIDTH + x) * 4;
                if self.state.transparent_color == Some(color_idx) {
                    out[dst..dst + 4].copy_from_slice(&[0, 0, 0, 0]);
                } else {
                    out[dst..dst + 4].copy_from_slice(&self.state.clut[usize::from(color_idx)]);
                }
            }
        }
    }

    /// Renders a compact base64-encoded indexed frame (`17 * 4` RGBA CLUT bytes + `300 * 216`
    /// palette indices, where index 16 is transparent) to avoid serializing 259 KB RGBA JSON arrays.
    #[must_use]
    pub fn render_indexed_packet_base64(&self) -> String {
        let mut raw = Vec::with_capacity(68 + CDG_WIDTH * CDG_HEIGHT);
        for rgba in &self.state.clut {
            raw.extend_from_slice(rgba);
        }
        raw.extend_from_slice(&[0, 0, 0, 0]);
        let h_off = usize::from(self.state.h_offset);
        let v_off = usize::from(self.state.v_offset);
        for y in 0..CDG_HEIGHT {
            let in_border_y = !(BORDER_Y..(CDG_HEIGHT - BORDER_Y)).contains(&y);
            for x in 0..CDG_WIDTH {
                let in_border_x = !(BORDER_X..(CDG_WIDTH - BORDER_X)).contains(&x);
                let color_idx = if in_border_x || in_border_y {
                    self.state.border_color & 0x0F
                } else {
                    let sx = (x + h_off).min(CDG_WIDTH - 1);
                    let sy = (y + v_off).min(CDG_HEIGHT - 1);
                    self.state.pixels[sy * CDG_WIDTH + sx] & 0x0F
                };
                if self.state.transparent_color == Some(color_idx) {
                    raw.push(16);
                } else {
                    raw.push(color_idx);
                }
            }
        }
        encode_base64(&raw)
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[must_use]
pub fn pack_index_to_ms(pack_idx: usize) -> u64 {
    ((pack_idx as u64) * 1_000) / (CDG_PACKS_PER_SEC as u64)
}

#[must_use]
pub fn ms_to_pack_index(ms: u64) -> usize {
    (ms.saturating_mul(CDG_PACKS_PER_SEC as u64) / 1_000) as usize
}

/// Applies one 24-byte CD+G pack to `state`. Returns `true` if the packet performs
/// visible lyric/tile drawing (used for silence-trimming safety).
fn apply_pack(state: &mut CdgState, pack: &[u8; CDG_PACK_SIZE]) -> bool {
    if (pack[0] & CDG_COMMAND_MASK) != CDG_COMMAND_ID {
        return false;
    }
    let instruction = pack[1] & CDG_COMMAND_MASK;
    let data = &pack[4..20];

    match instruction {
        OP_MEMORY_PRESET => {
            let color = data[0] & 0x0F;
            let repeat = data[1] & 0x0F;
            if repeat == 0 {
                state.pixels.fill(color);
            }
            false
        }
        OP_BORDER_PRESET => {
            state.border_color = data[0] & 0x0F;
            false
        }
        OP_TILE_BLOCK | OP_TILE_BLOCK_XOR => {
            let color0 = data[0] & 0x0F;
            let color1 = data[1] & 0x0F;
            let row = usize::from(data[2] & 0x1F);
            let col = usize::from(data[3] & 0x3F);
            if row >= CDG_HEIGHT / TILE_H || col >= CDG_WIDTH / TILE_W {
                return false;
            }
            let is_xor = instruction == OP_TILE_BLOCK_XOR;
            let base_y = row * TILE_H;
            let base_x = col * TILE_W;
            let mut mutated = false;

            for dy in 0..TILE_H {
                let row_bits = data[4 + dy] & 0x3F;
                let py = base_y + dy;
                for dx in 0..TILE_W {
                    let bit = (row_bits >> (5 - dx)) & 1;
                    let color = if bit == 1 { color1 } else { color0 };
                    let idx = py * CDG_WIDTH + (base_x + dx);
                    let next = if is_xor {
                        state.pixels[idx] ^ color
                    } else {
                        color
                    };
                    if state.pixels[idx] != next {
                        state.pixels[idx] = next;
                        mutated = true;
                    }
                }
            }
            mutated
        }
        OP_SCROLL_PRESET | OP_SCROLL_COPY => {
            let fill_color = data[0] & 0x0F;
            let h_scroll = data[1] & 0x3F;
            let v_scroll = data[2] & 0x3F;

            let h_cmd = (h_scroll & 0x30) >> 4;
            let h_off = (h_scroll & 0x07).min(5);
            let v_cmd = (v_scroll & 0x30) >> 4;
            let v_off = (v_scroll & 0x0F).min(11);

            state.h_offset = h_off;
            state.v_offset = v_off;

            // CD+G R-W spec: h_cmd 1 = right (+6px), 2 = left (-6px);
            // v_cmd 1 = down (+12px), 2 = up (-12px).
            let h_shift: isize = match h_cmd {
                1 => TILE_W as isize,
                2 => -(TILE_W as isize),
                _ => 0,
            };
            let v_shift: isize = match v_cmd {
                1 => TILE_H as isize,
                2 => -(TILE_H as isize),
                _ => 0,
            };

            if h_shift != 0 || v_shift != 0 {
                let copy = instruction == OP_SCROLL_COPY;
                scroll_pixels(&mut state.pixels, h_shift, v_shift, copy, fill_color);
            }
            false
        }
        OP_DEFINE_TRANSPARENT => {
            state.transparent_color = Some(data[0] & 0x0F);
            false
        }
        OP_LOAD_CLUT_LOW => {
            load_clut(&mut state.clut, 0, data);
            false
        }
        OP_LOAD_CLUT_HIGH => {
            load_clut(&mut state.clut, 8, data);
            false
        }
        _ => false,
    }
}

fn load_clut(clut: &mut [[u8; 4]; 16], offset: usize, data: &[u8]) {
    for i in 0..8 {
        let high = data[i * 2] & 0x3F;
        let low = data[i * 2 + 1] & 0x3F;
        let r = (high >> 2) & 0x0F;
        let g = ((high & 0x03) << 2) | ((low >> 4) & 0x03);
        let b = low & 0x0F;
        clut[offset + i] = [r * 17, g * 17, b * 17, 255];
    }
}

fn scroll_pixels(
    pixels: &mut [u8],
    h_shift: isize,
    v_shift: isize,
    copy_wrap: bool,
    fill_color: u8,
) {
    let mut next = vec![fill_color; CDG_WIDTH * CDG_HEIGHT];
    for y in 0..CDG_HEIGHT {
        let src_y = (y as isize) - v_shift;
        let resolved_y = if copy_wrap {
            Some(src_y.rem_euclid(CDG_HEIGHT as isize) as usize)
        } else if (0..CDG_HEIGHT as isize).contains(&src_y) {
            Some(src_y as usize)
        } else {
            None
        };
        let Some(sy) = resolved_y else { continue };

        for x in 0..CDG_WIDTH {
            let src_x = (x as isize) - h_shift;
            let resolved_x = if copy_wrap {
                Some(src_x.rem_euclid(CDG_WIDTH as isize) as usize)
            } else if (0..CDG_WIDTH as isize).contains(&src_x) {
                Some(src_x as usize)
            } else {
                None
            };
            if let Some(sx) = resolved_x {
                next[y * CDG_WIDTH + x] = pixels[sy * CDG_WIDTH + sx];
            }
        }
    }
    pixels.copy_from_slice(&next);
}
