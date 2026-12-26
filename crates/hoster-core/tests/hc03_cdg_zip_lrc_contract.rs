use std::io::{Cursor, Write};

use hoster_core::media::cdg::{
    CDG_COMMAND_ID, CDG_HEIGHT, CDG_PACK_SIZE, CDG_WIDTH, CdgPlayer, OP_BORDER_PRESET,
    OP_DEFINE_TRANSPARENT, OP_LOAD_CLUT_HIGH, OP_LOAD_CLUT_LOW, OP_MEMORY_PRESET, OP_SCROLL_COPY,
    OP_SCROLL_PRESET, OP_TILE_BLOCK, OP_TILE_BLOCK_XOR,
};
use hoster_core::media::lrc::LrcDocument;
use hoster_core::media::zip_archive::{
    ZipMediaError, load_cdg_zip_from_bytes, load_cdg_zip_from_path,
};
use tempfile::tempdir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn make_pack(opcode: u8, data: [u8; 16]) -> [u8; CDG_PACK_SIZE] {
    let mut pack = [0u8; CDG_PACK_SIZE];
    pack[0] = CDG_COMMAND_ID;
    pack[1] = opcode;
    pack[4..20].copy_from_slice(&data);
    pack
}

fn encode_clut_color(r4: u8, g4: u8, b4: u8) -> (u8, u8) {
    let high = ((r4 & 0x0F) << 2) | ((g4 >> 2) & 0x03);
    let low = ((g4 & 0x03) << 4) | (b4 & 0x0F);
    (high, low)
}

#[test]
fn hc03_cdg_renders_all_opcodes_and_seeks_identically_to_linear_replay() {
    let mut stream = Vec::new();

    // 1. Load CLUT low (color 0 = black, color 1 = bright yellow #FFFF00, color 2 = cyan #00FFFF)
    let mut low_data = [0u8; 16];
    let (h1, l1) = encode_clut_color(15, 15, 0);
    low_data[2] = h1;
    low_data[3] = l1;
    let (h2, l2) = encode_clut_color(0, 15, 15);
    low_data[4] = h2;
    low_data[5] = l2;
    stream.extend_from_slice(&make_pack(OP_LOAD_CLUT_LOW, low_data));

    // 2. Load CLUT high (color 9 = red #FF0000)
    let mut high_data = [0u8; 16];
    let (h9, l9) = encode_clut_color(15, 0, 0);
    high_data[2] = h9;
    high_data[3] = l9;
    stream.extend_from_slice(&make_pack(OP_LOAD_CLUT_HIGH, high_data));

    // 3. Memory preset (color 0) + border preset (color 9 = red)
    let mut mem = [0u8; 16];
    mem[0] = 0;
    stream.extend_from_slice(&make_pack(OP_MEMORY_PRESET, mem));
    let mut border = [0u8; 16];
    border[0] = 9;
    stream.extend_from_slice(&make_pack(OP_BORDER_PRESET, border));

    // Pad past 5-second keyframe boundary (1500 packs) so seek exercises keyframe snapshots
    for _ in 0..1600 {
        stream.extend_from_slice(&[0u8; CDG_PACK_SIZE]);
    }

    // 4. Normal tile block at (row=2, col=2) -> pixel (12, 24) with color1 = yellow (1)
    let mut tile = [0u8; 16];
    tile[0] = 0;
    tile[1] = 1;
    tile[2] = 2; // row 2 -> y = 24..36
    tile[3] = 2; // col 2 -> x = 12..18
    for item in tile.iter_mut().skip(4) {
        *item = 0x3F; // all 6 pixels set to color1
    }
    stream.extend_from_slice(&make_pack(OP_TILE_BLOCK, tile));

    // 5. XOR tile block at same tile with color1 = 3 -> 1 ^ 3 = 2 (cyan!)
    let mut xor_tile = tile;
    xor_tile[1] = 3;
    stream.extend_from_slice(&make_pack(OP_TILE_BLOCK_XOR, xor_tile));

    // 6. Scroll copy right by 1 tile (h_cmd = 1 -> col 2 to col 3, x = 18..24)
    //    and scroll preset down by 1 tile (v_cmd = 1 -> row 2 to row 3, y = 36..48) filling top with color 0.
    let mut scroll_copy = [0u8; 16];
    scroll_copy[1] = 1 << 4; // h_cmd = 1 (right by 6px)
    stream.extend_from_slice(&make_pack(OP_SCROLL_COPY, scroll_copy));

    let mut scroll_preset = [0u8; 16];
    scroll_preset[0] = 0; // fill newly exposed top row with color 0
    scroll_preset[2] = 1 << 4; // v_cmd = 1 (down by 12px)
    stream.extend_from_slice(&make_pack(OP_SCROLL_PRESET, scroll_preset));

    // 7. Define transparent color = 0
    let mut trans = [0u8; 16];
    trans[0] = 0;
    stream.extend_from_slice(&make_pack(OP_DEFINE_TRANSPARENT, trans));

    let mut linear = CdgPlayer::from_bytes(&stream);
    let end_ms = linear.duration_ms();
    assert!(linear.first_draw_ms().is_some());
    assert!(linear.last_draw_ms().is_some());
    linear.seek_ms(end_ms);
    let golden_rgba = linear.render_rgba();
    assert_eq!(golden_rgba.len(), CDG_WIDTH * CDG_HEIGHT * 4);

    // Border pixel (0, 0) must be red (color 9 = [255, 0, 0, 255])
    assert_eq!(&golden_rgba[0..4], &[255, 0, 0, 255]);
    // Scrolled XOR tile at (x=18, y=36) must be cyan (color 2 = [0, 255, 255, 255])
    let cyan_offset = (36 * CDG_WIDTH + 18) * 4;
    assert_eq!(
        &golden_rgba[cyan_offset..cyan_offset + 4],
        &[0, 255, 255, 255]
    );
    // Background pixel inside visible area (x=12, y=24) is color 0 -> transparent [0, 0, 0, 0]
    let bg_offset = (24 * CDG_WIDTH + 12) * 4;
    assert_eq!(&golden_rgba[bg_offset..bg_offset + 4], &[0, 0, 0, 0]);

    // Seek forward, backward across 5s keyframe, and back to end: must match golden_rgba byte-for-byte
    let mut seeker = CdgPlayer::from_bytes(&stream);
    seeker.seek_ms(end_ms);
    seeker.seek_ms(500);
    seeker.seek_ms(end_ms);
    assert_eq!(seeker.render_rgba(), golden_rgba);
}

#[test]
fn hc03_zip_pairs_mismatched_basenames_in_memory_without_temp_files() {
    let dir = tempdir().expect("tempdir");
    let zip_path = dir.path().join("SC8812-04 - Queen - Bohemian Rhapsody.zip");

    let mut raw_zip = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut raw_zip);
        let opts = SimpleFileOptions::default();
        writer.start_file("__MACOSX/._junk.cdg", opts).unwrap();
        writer.write_all(b"mac-junk").unwrap();
        writer.start_file("TRACK_01.CDG", opts).unwrap();
        writer.write_all(&[0u8; CDG_PACK_SIZE * 4]).unwrap();
        writer.start_file("DifferentNameBacking.MP3", opts).unwrap();
        writer.write_all(b"fake-mp3-data").unwrap();
        writer.finish().unwrap();
    }
    std::fs::write(&zip_path, raw_zip.get_ref()).expect("write zip");

    let loaded = load_cdg_zip_from_path(&zip_path).expect("load zip in memory");
    assert_eq!(loaded.cdg_name, "TRACK_01.CDG");
    assert_eq!(loaded.audio_name, "DifferentNameBacking.MP3");
    assert_eq!(loaded.audio_ext, "mp3");
    assert_eq!(loaded.cdg_bytes.len(), CDG_PACK_SIZE * 4);
    assert_eq!(loaded.audio_bytes, b"fake-mp3-data");

    // Verify zero temp files were created alongside the archive.
    let entries: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(entries.len(), 1);

    // Corrupt zip must return a typed error without panicking.
    let err = load_cdg_zip_from_bytes(b"not-a-zip-archive").unwrap_err();
    assert!(matches!(err, ZipMediaError::Zip(_)));
}

#[test]
fn hc03_lrc_parses_standard_multi_timestamp_and_enhanced_word_lyrics() {
    let sample = "\u{FEFF}\
[ar:Queen]
[ti:Bohemian Rhapsody]
[00:01.éé]Malformed UTF-8 timestamp ignored safely
[00:05.50]<00:05.50>Is <00:05.80>this <00:06.10>the <00:06.50>real <00:07.00>life?
[00:12.00][01:12.00][Chorus] Mama, just killed a man
";
    let doc = LrcDocument::parse(sample);
    assert_eq!(doc.lines.len(), 3);
    assert_eq!(doc.first_lyric_ms(), Some(5_500));
    assert_eq!(doc.last_lyric_ms(), Some(72_000));
    assert_eq!(doc.lines[0].text, "Is this the real life?");
    assert_eq!(doc.lines[1].text, "[Chorus] Mama, just killed a man");
    assert_eq!(doc.lines[0].words.len(), 5);
    assert_eq!(doc.lines[0].words[4].time_ms, 7_000);
    assert_eq!(doc.active_line_index(4_000), None);
    assert_eq!(doc.active_line_index(6_000), Some(0));
    assert_eq!(doc.active_line_index(12_500), Some(1));
    assert_eq!(doc.active_line_index(80_000), Some(2));
}
