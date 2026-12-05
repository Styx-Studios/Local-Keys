//! `art!` as an app uses it: from another crate, with a path relative to the calling file.

const ART: craft_tray::Art = craft_tray::art!("art");

#[test]
fn the_macro_reads_the_folder_next_to_the_caller() {
    assert_eq!(ART.check(), Ok(()));
}

#[test]
fn the_size_asked_picks_its_drawing() {
    for (target, size) in [(16, 16), (18, 20), (24, 24), (40, 32)] {
        for bar in [craft_tray::Bar::Light, craft_tray::Bar::Dark] {
            let px = ART.pixels(bar, target).expect("the glyph decodes");
            assert_eq!((px.width, px.height), (size, size));
        }
    }
}

#[test]
fn a_swapped_set_fails_the_check() {
    let swapped = craft_tray::Art { light: ART.dark, dark: ART.light };
    assert!(swapped.check().is_err(), "a white glyph on a light bar must not pass");
    let mut wrong_size = ART;
    wrong_size.light[0] = ART.light[3];
    assert!(wrong_size.check().is_err(), "a 32 px drawing in the 16 px slot must not pass");
}
