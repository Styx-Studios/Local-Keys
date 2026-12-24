//! The tray glyph: drawn for each size the tray uses (16, 20, 24 and 32 px; the sources live in the
//! studio's `tray-icons`), dark for a light bar and white for a dark one.

/// The sizes drawn, ascending.
pub const SIZES: [u32; 4] = [16, 20, 24, 32];

/// The theme of the bar the icon sits on (the Windows taskbar, the Linux panel), not the app's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bar {
    Light,
    Dark,
}

/// An app's glyph: one PNG per size in [`SIZES`], for each bar theme. Build it with [`crate::art!`].
#[derive(Clone, Copy, Debug)]
pub struct Art {
    /// For a light bar: the dark glyph (`light-<size>.png`).
    pub light: [&'static [u8]; 4],
    /// For a dark bar: the white glyph (`dark-<size>.png`).
    pub dark: [&'static [u8]; 4],
}

/// The [`Art`] in a folder of the app, by the studio's file names: `light-16.png` … `light-32.png`
/// and `dark-16.png` … `dark-32.png`. The path is relative to the file that calls the macro.
///
/// ```ignore
/// const ART: craft_tray::Art = craft_tray::art!("../icons/tray");
/// ```
#[macro_export]
macro_rules! art {
    ($dir:literal) => {
        $crate::Art {
            light: [
                include_bytes!(concat!($dir, "/light-16.png")),
                include_bytes!(concat!($dir, "/light-20.png")),
                include_bytes!(concat!($dir, "/light-24.png")),
                include_bytes!(concat!($dir, "/light-32.png")),
            ],
            dark: [
                include_bytes!(concat!($dir, "/dark-16.png")),
                include_bytes!(concat!($dir, "/dark-20.png")),
                include_bytes!(concat!($dir, "/dark-24.png")),
                include_bytes!(concat!($dir, "/dark-32.png")),
            ],
        }
    };
}

/// The drawing for the size the bar asks: the smallest that covers it (the shell scales down better
/// than up); above the largest, the largest.
pub fn pick_size(target: u32) -> u32 {
    SIZES[pick_index(target)]
}

fn pick_index(target: u32) -> usize {
    SIZES.iter().position(|&s| s >= target).unwrap_or(SIZES.len() - 1)
}

/// The small-icon size at a DPI, when the system does not say: 16 px at 96 dpi.
pub fn small_icon_px(dpi: u32) -> u32 {
    (16 * dpi + 48) / 96
}

/// Windows: the `SystemUsesLightTheme` registry value → the taskbar's theme. Without the value (old
/// Windows, missing key) the taskbar is dark, the system default.
pub fn bar_from_registry(system_uses_light_theme: Option<u32>) -> Bar {
    match system_uses_light_theme {
        Some(v) if v != 0 => Bar::Light,
        _ => Bar::Dark,
    }
}

/// The desktop's colour preference, as the XDG Settings portal reports it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scheme {
    Light,
    Dark,
}

/// Linux: the panel's theme, from `XDG_CURRENT_DESKTOP` and the desktop's colour preference. GNOME
/// keeps its top bar dark in both schemes; the other desktops paint the panel with the scheme. With
/// no known preference the panel is taken as dark (the common default of the standalone bars).
pub fn bar_for_desktop(current_desktop: Option<&str>, scheme: Option<Scheme>) -> Bar {
    let gnome = current_desktop.is_some_and(|d| d.split(':').any(|part| part.eq_ignore_ascii_case("GNOME")));
    match scheme {
        Some(Scheme::Light) if !gnome => Bar::Light,
        _ => Bar::Dark,
    }
}

/// A decoded glyph: 8-bit RGBA, rows top to bottom.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Pixels {
    /// The same picture as ARGB32 in network byte order, what a StatusNotifierItem pixmap carries.
    pub fn into_argb(mut self) -> Vec<u8> {
        for pixel in self.rgba.as_chunks_mut::<4>().0 {
            pixel.rotate_right(1);
        }
        self.rgba
    }
}

/// Decodes a PNG to RGBA. `None`: not a PNG this crate reads.
pub fn decode(png_bytes: &[u8]) -> Option<Pixels> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        // `normalize_to_color8` expands a palette to RGB(A).
        png::ColorType::Indexed => return None,
    };
    let expected = usize::try_from(info.width).ok()?.checked_mul(usize::try_from(info.height).ok()?)?.checked_mul(4)?;
    (rgba.len() == expected).then_some(Pixels { width: info.width, height: info.height, rgba })
}

impl Art {
    /// The PNG for the bar and the size asked (see [`pick_size`]).
    pub fn png(&self, bar: Bar, target: u32) -> &'static [u8] {
        self.set(bar)[pick_index(target)]
    }

    /// Every size for a bar, ascending.
    pub fn set(&self, bar: Bar) -> [&'static [u8]; 4] {
        match bar {
            Bar::Light => self.light,
            Bar::Dark => self.dark,
        }
    }

    /// The decoded glyph for the bar and the size asked.
    pub fn pixels(&self, bar: Bar, target: u32) -> Option<Pixels> {
        decode(self.png(bar, target))
    }

    /// For the app's own test: every PNG decodes, has the size its name says and contrasts with its
    /// bar (a dark glyph on the light one, a white glyph on the dark one).
    pub fn check(&self) -> Result<(), String> {
        for (bar, name) in [(Bar::Light, "light"), (Bar::Dark, "dark")] {
            for (png_bytes, size) in self.set(bar).into_iter().zip(SIZES) {
                let px = decode(png_bytes).ok_or_else(|| format!("{name}-{size}.png does not decode"))?;
                if (px.width, px.height) != (size, size) {
                    return Err(format!("{name}-{size}.png is {}x{}", px.width, px.height));
                }
                let ink: Vec<u32> = px
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[3] > 200)
                    .map(|p| (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) / 3)
                    .collect();
                let Ok(count) = u32::try_from(ink.len()) else { return Err(format!("{name}-{size}.png is too large")) };
                if count == 0 {
                    return Err(format!("{name}-{size}.png has no opaque pixel"));
                }
                let mean = ink.iter().sum::<u32>() / count;
                match bar {
                    Bar::Light if mean >= 64 => return Err(format!("{name}-{size}.png: a light bar needs a dark glyph (mean {mean})")),
                    Bar::Dark if mean <= 192 => return Err(format!("{name}-{size}.png: a dark bar needs a white glyph (mean {mean})")),
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_scale_gets_the_size_drawn_for_it() {
        // 100%, 125%, 150% and 200% of the bar: the exact drawing.
        for (target, size) in [(16, 16), (20, 20), (24, 24), (32, 32)] {
            assert_eq!(pick_size(target), size);
        }
    }

    #[test]
    fn between_sizes_the_next_one_up_is_used() {
        assert_eq!(pick_size(18), 20);
        assert_eq!(pick_size(28), 32, "175%");
        assert_eq!(pick_size(1), 16);
    }

    #[test]
    fn above_the_largest_the_largest_is_used() {
        assert_eq!(pick_size(40), 32, "250%");
    }

    #[test]
    fn the_small_icon_follows_the_dpi() {
        assert_eq!(small_icon_px(96), 16);
        assert_eq!(small_icon_px(120), 20);
        assert_eq!(small_icon_px(144), 24);
        assert_eq!(small_icon_px(168), 28);
        assert_eq!(small_icon_px(192), 32);
    }

    #[test]
    fn the_registry_value_picks_the_taskbar_theme() {
        assert_eq!(bar_from_registry(Some(1)), Bar::Light);
        assert_eq!(bar_from_registry(Some(0)), Bar::Dark);
        assert_eq!(bar_from_registry(None), Bar::Dark, "without the value the taskbar is dark");
    }

    #[test]
    fn the_panel_follows_the_scheme_except_on_gnome() {
        assert_eq!(bar_for_desktop(Some("KDE"), Some(Scheme::Light)), Bar::Light);
        assert_eq!(bar_for_desktop(Some("KDE"), Some(Scheme::Dark)), Bar::Dark);
        assert_eq!(bar_for_desktop(Some("GNOME"), Some(Scheme::Light)), Bar::Dark, "the top bar stays dark");
        assert_eq!(bar_for_desktop(Some("ubuntu:GNOME"), Some(Scheme::Light)), Bar::Dark);
        assert_eq!(bar_for_desktop(Some("XFCE"), None), Bar::Dark, "no known preference");
        assert_eq!(bar_for_desktop(None, Some(Scheme::Light)), Bar::Light);
    }

    /// A PNG of one colour, in the colour type asked.
    fn png_of(width: u32, height: u32, color: png::ColorType, pixel: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(color);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            let data: Vec<u8> = pixel.iter().copied().cycle().take(pixel.len() * (width * height) as usize).collect();
            writer.write_image_data(&data).unwrap();
        }
        out
    }

    #[test]
    fn every_colour_type_decodes_to_rgba() {
        let rgba = decode(&png_of(2, 3, png::ColorType::Rgba, &[1, 2, 3, 4])).unwrap();
        assert_eq!((rgba.width, rgba.height, rgba.rgba.len()), (2, 3, 24));
        assert_eq!(&rgba.rgba[..4], &[1, 2, 3, 4]);
        assert_eq!(&decode(&png_of(1, 1, png::ColorType::Rgb, &[9, 8, 7])).unwrap().rgba, &[9, 8, 7, 255]);
        assert_eq!(&decode(&png_of(1, 1, png::ColorType::GrayscaleAlpha, &[5, 6])).unwrap().rgba, &[5, 5, 5, 6]);
        assert_eq!(&decode(&png_of(1, 1, png::ColorType::Grayscale, &[5])).unwrap().rgba, &[5, 5, 5, 255]);
    }

    #[test]
    fn what_is_not_a_png_does_not_decode() {
        assert_eq!(decode(b"not a png"), None);
        assert_eq!(decode(&[]), None);
    }

    #[test]
    fn the_pixmap_is_argb_in_network_order() {
        let px = Pixels { width: 2, height: 1, rgba: vec![1, 2, 3, 4, 5, 6, 7, 8] };
        assert_eq!(px.into_argb(), vec![4, 1, 2, 3, 8, 5, 6, 7]);
    }
}
