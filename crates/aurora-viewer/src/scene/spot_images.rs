//! The projector images built into the viewer for My Lights' spots
//! (assets/my_lights/README.md): served by their own ids like a fetched
//! texture, to the scene, the window's thumbnails and the texture
//! pipeline's lost-texture recovery, on every grid and offline. Viewer-only:
//! a My Light is never sent, so neither is its image.

use std::sync::OnceLock;
use uuid::Uuid;

/// The image of a new spot: Circle 40–50.
pub const DEFAULT: Uuid = Uuid::from_u128(0x6b1c_52e4_7a90_4d3f_9e21_30a4_0c1d_4050);

/// One image: its id, its name's catalogue key, its PNG.
pub struct SpotImage {
    pub id: Uuid,
    pub key: &'static str,
    png: &'static [u8],
}

/// In the order the window offers them.
pub const IMAGES: [SpotImage; 5] = [
    SpotImage {
        id: Uuid::from_u128(0x6b1c_52e4_7a90_4d3f_9e21_30a4_0c1d_c1c0),
        key: "my-lights-image-circle",
        png: include_bytes!("../../../../assets/my_lights/circle.png"),
    },
    SpotImage {
        id: DEFAULT,
        key: "my-lights-image-circle-40-50",
        png: include_bytes!("../../../../assets/my_lights/circle-40-50.png"),
    },
    SpotImage {
        id: Uuid::from_u128(0x6b1c_52e4_7a90_4d3f_9e21_30a4_0c1d_5070),
        key: "my-lights-image-circle-50-70",
        png: include_bytes!("../../../../assets/my_lights/circle-50-70.png"),
    },
    SpotImage {
        id: Uuid::from_u128(0x6b1c_52e4_7a90_4d3f_9e21_30a4_0c1d_90b0),
        key: "my-lights-image-gobo-window",
        png: include_bytes!("../../../../assets/my_lights/gobo-window.png"),
    },
    SpotImage {
        id: Uuid::from_u128(0x6b1c_52e4_7a90_4d3f_9e21_30a4_0c1d_7e57),
        key: "my-lights-image-test-pattern",
        png: include_bytes!("../../../../assets/my_lights/test-pattern.png"),
    },
];

/// `id` is one of these images.
pub fn is_spot_image(id: &Uuid) -> bool {
    IMAGES.iter().any(|image| image.id == *id)
}

/// The image's RGBA pixels and size, decoded once (a few milliseconds, at
/// its first use).
pub fn pixels(id: &Uuid) -> Option<(Vec<u8>, u32, u32)> {
    static DECODED: [OnceLock<Option<(Vec<u8>, u32, u32)>>; IMAGES.len()] = [const { OnceLock::new() }; IMAGES.len()];
    let n = IMAGES.iter().position(|image| image.id == *id)?;
    DECODED[n]
        .get_or_init(
            || match image::load_from_memory_with_format(IMAGES[n].png, image::ImageFormat::Png) {
                Ok(image) => {
                    let rgba = image.to_rgba8();
                    let (w, h) = rgba.dimensions();
                    Some((rgba.into_raw(), w, h))
                }
                Err(error) => {
                    log::warn!("My Lights image {}: {error}", IMAGES[n].key);
                    None
                }
            },
        )
        .clone()
}

/// Pixels of a texture the viewer makes itself: a spot image, or one of
/// the offline demo's procedural textures.
pub fn built_in(id: &Uuid) -> Option<(Vec<u8>, u32, u32)> {
    pixels(id).or_else(|| crate::demo::local_texture(id))
}

/// Whether such a texture takes a mip chain.
pub fn built_in_mips(id: &Uuid) -> bool {
    is_spot_image(id) || crate::demo::local_texture_mips(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spot_image_decodes_and_is_opaque() {
        for image in &IMAGES {
            let (rgba, w, h) = pixels(&image.id).expect("the image decodes");
            assert!(rgba.chunks(4).all(|p| p[3] == 255), "{}", image.key);
            let at = |x: u32, y: u32| &rgba[((y * w + x) * 4) as usize..][..3];
            if image.key.contains("circle") {
                // a soft circle: white in the middle, black in the corners
                assert_eq!((w, h), (512, 512), "{}", image.key);
                assert_eq!((at(w / 2, h / 2), at(0, 0)), (&[255u8; 3][..], &[0u8; 3][..]), "{}", image.key);
            } else if image.key.contains("gobo") {
                // the window: 512 × 1024, black bars round white panes
                assert_eq!((w, h), (512, 1024), "{}", image.key);
                assert_eq!(
                    (at(w / 4, h / 8), at(0, 0), at(w / 2, h / 2)),
                    (&[255u8; 3][..], &[0u8; 3][..], &[0u8; 3][..])
                );
            } else {
                // the test pattern: a colour per quarter, so a roll shows
                assert_eq!(w, h, "{}", image.key);
                assert_eq!(at(w / 2, h / 2), [255; 3], "{}", image.key);
                assert_eq!((at(0, 0), at(w - 1, h - 1)), (&[230, 40, 40][..], &[230, 210, 40][..]));
            }
        }
        assert!(pixels(&Uuid::nil()).is_none());
    }

    #[test]
    fn the_ids_are_distinct_and_never_a_demo_texture() {
        for (n, image) in IMAGES.iter().enumerate() {
            assert!(IMAGES[n + 1..].iter().all(|other| other.id != image.id));
            assert!(crate::demo::local_texture(&image.id).is_none());
        }
    }
}
