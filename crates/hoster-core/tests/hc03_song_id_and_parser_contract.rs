use std::path::Path;

use hoster_core::library::identity::{canonical_key, compute_song_id};
use hoster_core::library::parser::{parse_filename, resolve_brand_from_disc};

#[test]
fn hc03_song_id_matches_server_compiler_byte_for_byte() {
    // Vectors verified against ../server/internal/catalog/compiler.go::trackID
    let cases = [
        (
            "Queen",
            "Bohemian Rhapsody",
            "Rock",
            "SC8812-04",
            "",
            "Sound Choice",
            "trk_71744a9d4792d1f10beff3fd",
        ),
        (
            "  Toto  ",
            "  Africa\t ",
            "",
            "",
            "",
            "",
            "trk_aff4b2e3ab28de110004fac8",
        ),
        (
            "Toto",
            "Africa",
            "",
            "",
            "",
            "",
            "trk_aff4b2e3ab28de110004fac8",
        ),
        (
            "Queen",
            "Bohemian Rhapsody",
            "",
            "",
            "https://youtu.be/fJ9rUzIMcZQ",
            "",
            "trk_5e24b3e23c4c9af572e38a9b",
        ),
        (
            "José González",
            "Heartbeats",
            "Indie",
            "KV-101",
            "",
            "Karaoke Version",
            "trk_265433a399a32b3e93c0f153",
        ),
    ];

    for (artist, title, genre, disc, video_url, source, expected) in cases {
        let got = compute_song_id(artist, title, genre, disc, video_url, source);
        assert_eq!(
            got, expected,
            "song_id mismatch for ({artist}, {title}, {disc}, {source})"
        );
    }

    // Internal whitespace collapsing must match compiler.go::normalize.
    assert_eq!(
        compute_song_id("Toto\t  Band", "Africa  \n Live", "", "", "", ""),
        compute_song_id("Toto Band", "Africa Live", "", "", "", "")
    );

    // Distinct publishers for the same song produce distinct song_ids,
    // while sharing the same canonical_key for UI version grouping.
    let sc = compute_song_id(
        "Queen",
        "Bohemian Rhapsody",
        "",
        "SC8812-04",
        "",
        "Sound Choice",
    );
    let sf = compute_song_id("Queen", "Bohemian Rhapsody", "", "SF120-01", "", "Sunfly");
    assert_ne!(sc, sf);
    assert_eq!(
        canonical_key("Queen", "Bohemian Rhapsody"),
        canonical_key("  QUEEN ", "Bohemian-Rhapsody!")
    );
}

#[test]
fn hc03_filename_parser_extracts_disc_brand_artist_and_title() {
    let sc = parse_filename(Path::new(
        "/karaoke/SC8812-04 - Queen - Bohemian Rhapsody.zip",
    ));
    assert_eq!(sc.disc, "SC8812-04");
    assert_eq!(sc.brand, "Sound Choice");
    assert_eq!(sc.artist, "Queen");
    assert_eq!(sc.title, "Bohemian Rhapsody");

    let bracket = parse_filename(Path::new("/videos/Toto - Africa [Zoom].mp4"));
    assert_eq!(bracket.artist, "Toto");
    assert_eq!(bracket.title, "Africa");
    assert_eq!(bracket.brand, "Zoom");
    assert_eq!(bracket.disc, "");

    let trailing_disc = parse_filename(Path::new(
        "/tracks/Journey - Don't Stop Believin' - CB9012-03.zip",
    ));
    assert_eq!(trailing_disc.artist, "Journey");
    assert_eq!(trailing_disc.title, "Don't Stop Believin'");
    assert_eq!(trailing_disc.disc, "CB9012-03");
    assert_eq!(trailing_disc.brand, "Chartbuster");

    let acoustic = parse_filename(Path::new("/tracks/Nirvana - About A Girl (Acoustic).mp4"));
    assert_eq!(acoustic.artist, "Nirvana");
    assert_eq!(acoustic.title, "About A Girl (Acoustic)");
    assert_eq!(acoustic.brand, "");

    let feat = parse_filename(Path::new(
        "/tracks/Daft Punk - Get Lucky (feat. Pharrell).mp4",
    ));
    assert_eq!(feat.title, "Get Lucky (feat. Pharrell)");
    assert_eq!(feat.brand, "");

    let multi_dash = parse_filename(Path::new(
        "/tracks/SC8812-04 - Pink Floyd - Another Brick in the Wall - Part 2.zip",
    ));
    assert_eq!(multi_dash.disc, "SC8812-04");
    assert_eq!(multi_dash.artist, "Pink Floyd");
    assert_eq!(multi_dash.title, "Another Brick in the Wall - Part 2");
    assert_eq!(multi_dash.brand, "Sound Choice");

    let bracket_disc = parse_filename(Path::new("/tracks/Queen - Killer Queen [SC8100-01].mp4"));
    assert_eq!(bracket_disc.disc, "SC8100-01");
    assert_eq!(bracket_disc.brand, "Sound Choice");

    assert_eq!(resolve_brand_from_disc("KV-9921"), Some("Karaoke Version"));
    assert_eq!(
        resolve_brand_from_disc("PHM0901-05"),
        Some("Pop Hits Monthly")
    );
    assert_eq!(resolve_brand_from_disc("SF210-11"), Some("Sunfly"));
}
