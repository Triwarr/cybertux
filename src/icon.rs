//! The CyberTux app icon, embedded in the binary so the window and in-app logos
//! never depend on files being installed.

const ICON_256: &[u8] = include_bytes!("../assets/icons/cybertux-256.png");
const ICON_128: &[u8] = include_bytes!("../assets/icons/cybertux-128.png");

fn decode(png: &[u8]) -> (Vec<u8>, u32, u32) {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .expect("embedded icon is a valid PNG")
        .into_rgba8();
    let (w, h) = img.dimensions();
    (img.into_raw(), w, h)
}

/// Window / taskbar icon.
pub fn icon_data() -> egui::IconData {
    let (rgba, width, height) = decode(ICON_256);
    egui::IconData { rgba, width, height }
}

/// Logo shown inside the app (welcome screen, login prompt, About).
pub fn logo_image() -> egui::ColorImage {
    let (rgba, w, h) = decode(ICON_128);
    egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba)
}

#[cfg(test)]
mod tests {
    #[test]
    fn embedded_icons_decode() {
        let i = super::icon_data();
        assert_eq!((i.width, i.height), (256, 256));
        assert_eq!(super::logo_image().resolution(), [128, 128]);
    }
}
