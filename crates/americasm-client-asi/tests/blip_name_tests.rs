//! Blip names as handed to the game's own blip-name functions.

use americasm::world_sync::{BLIP_NAME_MAX, blip_name_text};

#[test]
fn names_lose_control_characters_and_blank_ones_go() {
    assert_eq!(
        blip_name_text("Gas station").unwrap().as_bytes(),
        b"Gas station"
    );
    assert_eq!(blip_name_text("a\0b\nc\x07").unwrap().as_bytes(), b"abc");
    assert_eq!(
        blip_name_text("Café ★").unwrap().as_bytes(),
        "Café ★".as_bytes()
    );
    assert!(blip_name_text("").is_none());
    assert!(blip_name_text("\0\r\n  ").is_none());
}

#[test]
fn long_names_are_cut_on_a_character_boundary() {
    let long = "é".repeat(BLIP_NAME_MAX);
    let cut = blip_name_text(&long).unwrap();
    assert!(cut.as_bytes().len() <= BLIP_NAME_MAX);
    assert!(std::str::from_utf8(cut.as_bytes()).is_ok());
    assert_eq!(cut.as_bytes().len(), BLIP_NAME_MAX);
}
