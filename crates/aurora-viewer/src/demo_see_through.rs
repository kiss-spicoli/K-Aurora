//! `AURORA_DEMO_SEE_THROUGH=white|black|pattern`: how much is seen through
//! the water and through see-through faces, to measure whether the weather
//! changes it (#3611).
//!
//! Boards stand in the lagoon in three rows, 12, 30 and 60 m north of
//! [`EYE`]. Left of the middle, three a row, wholly under the water, their
//! tops 0.3, 1 and 2 m below it. Right of the middle, four a row above the
//! water: bare, behind a half see-through card, behind a card cut out of an
//! alpha-masked texture, and behind a card of soft strands as hair is. A
//! striped post stands 40 m ahead, half in the water. South of the eye a
//! row of eleven grey boards, 0 to 100 %, tells which light a pixel is.
//! For hair close to the camera, a wall stands 90 m west of [`NEAR`], in the
//! water, with a card of strands 2 m before the camera over its left half,
//! and a glowing post half in the water beside the wall.
//!
//! `white` and `black` make every board that colour, fullbright: the light
//! of a board's pixels in the one picture less that in the other is what
//! comes through; what a surface reflects, and the haze before it, is in
//! both and falls out. `pattern` gives them light and dark squares in the
//! scene's own light, to look at. `AURORA_DEMO_CONTROL` takes
//! `boards white|black|pattern` while the viewer runs.

use super::{BLANK_TEXTURE, HANDLE, prim, shape};
use aurora_net::NetEvent;
use aurora_net::objects::ObjectUpdate;
use aurora_prim::params::{LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_CIRCLE, LL_PCODE_PROFILE_SQUARE};
use aurora_prim::{ExtraParams, TextureEntry};
use glam::{Quat, Vec3};
use std::sync::Arc;
use uuid::Uuid;

/// Where the rows are laid out from, on the water.
pub const EYE: Vec3 = Vec3::new(35.0, 60.0, 20.0);
/// Where the camera looks west from, through the near strands.
pub const NEAR: Vec3 = Vec3::new(10.0, 75.0, 22.0);
const ROWS: [f32; 3] = [12.0, 30.0, 60.0];
/// A board's place left or right of the middle and its width, per metre of
/// distance: each row looks as wide as the others.
const UNDER: [f32; 3] = [-0.52, -0.36, -0.20];
const ABOVE: [f32; 4] = [0.14, 0.28, 0.42, 0.56];
const WIDTH: f32 = 0.1;
/// How far under the water the left boards' tops are (m).
const DEPTHS: [f32; 3] = [0.3, 1.0, 2.0];

const FIRST_ID: u32 = 97_300;
const TEX_PATTERN: Uuid = Uuid::from_u128(0xDE40_5EE7_0000_0000_0000_0000_0000_0001);
const TEX_CUT_OUT: Uuid = Uuid::from_u128(0xDE40_5EE7_0000_0000_0000_0000_0000_0002);
const TEX_STRANDS: Uuid = Uuid::from_u128(0xDE40_5EE7_0000_0000_0000_0000_0000_0003);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boards {
    White,
    Black,
    Pattern,
}

impl Boards {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "white" => Some(Self::White),
            "black" => Some(Self::Black),
            "pattern" => Some(Self::Pattern),
            _ => None,
        }
    }
}

fn slab(id: u32, pos: Vec3, scale: Vec3, texture: Uuid, color: [f32; 4], fullbright: bool) -> ObjectUpdate {
    let mut entry = TextureEntry::default();
    for face in entry.faces.iter_mut() {
        face.texture = texture;
        face.color = color;
        face.bump_shiny_fullbright = if fullbright { 0x20 } else { 0 };
    }
    let profile = if id == FIRST_ID {
        LL_PCODE_PROFILE_CIRCLE
    } else {
        LL_PCODE_PROFILE_SQUARE
    };
    let volume = shape(LL_PCODE_PATH_LINE, profile, 100, 0, 0);
    prim(id, pos, Quat::IDENTITY, scale, volume, Arc::new(entry), ExtraParams::default(), "")
}

/// The scene the variable asks for, at the start.
pub fn events() -> Vec<NetEvent> {
    let asked = std::env::var("AURORA_DEMO_SEE_THROUGH").ok();
    asked.and_then(|v| Boards::parse(&v)).map(scene).into_iter().collect()
}

/// The whole scene with its boards `boards`: sent again, it repaints them.
pub fn scene(boards: Boards) -> NetEvent {
    let (texture, grey, fullbright) = match boards {
        Boards::White => (BLANK_TEXTURE, 1.0, true),
        Boards::Black => (BLANK_TEXTURE, 0.0, true),
        Boards::Pattern => (TEX_PATTERN, 1.0, false),
    };
    let paint = [grey, grey, grey, 1.0];
    // the post first: `slab` makes the first one round
    let post = EYE + Vec3::new(0.0, 40.0, 1.0);
    let mut objects = vec![slab(FIRST_ID, post, Vec3::new(3.0, 3.0, 12.0), TEX_PATTERN, [1.0; 4], false)];
    let mut add = |pos, scale, texture, color, fullbright| {
        objects.push(slab(FIRST_ID + objects.len() as u32, pos, scale, texture, color, fullbright));
    };
    for ahead in ROWS {
        let size = Vec3::new(ahead * WIDTH, 0.1, 2.0);
        for (side, depth) in UNDER.into_iter().zip(DEPTHS) {
            add(EYE + Vec3::new(side * ahead, ahead, -depth - 1.0), size, texture, paint, fullbright);
        }
        for (k, side) in ABOVE.into_iter().enumerate() {
            let at = EYE + Vec3::new(side * ahead, ahead, 2.5);
            add(at, size, texture, paint, fullbright);
            let card = match k {
                0 => continue,
                1 => (BLANK_TEXTURE, 0.5),
                2 => (TEX_CUT_OUT, 1.0),
                _ => (TEX_STRANDS, 1.0),
            };
            // (wider and taller than the board: none of it is seen past it)
            let over = Vec3::new(size.x * 1.15, 0.02, 2.4);
            add(at - Vec3::Y * 0.6, over, card.0, [0.45, 0.4, 0.35, card.1], false);
        }
    }
    add(
        NEAR + Vec3::new(-90.0, 0.0, 1.0),
        Vec3::new(0.2, 40.0, 10.0),
        texture,
        paint,
        fullbright,
    );
    // (looking west, south is on the left)
    add(
        NEAR + Vec3::new(-2.0, -0.65, 0.0),
        Vec3::new(0.02, 1.2, 2.0),
        TEX_STRANDS,
        [0.45, 0.4, 0.35, 1.0],
        false,
    );
    add(
        NEAR + Vec3::new(-60.0, 24.0, -2.0),
        Vec3::new(3.0, 3.0, 8.0),
        BLANK_TEXTURE,
        [0.2, 0.9, 0.4, 1.0],
        true,
    );
    for k in 0..11 {
        let grey = k as f32 / 10.0;
        let at = EYE + Vec3::new((k as f32 - 5.0) * 1.1, -14.0, 4.0);
        add(at, Vec3::new(1.0, 0.1, 2.0), BLANK_TEXTURE, [grey, grey, grey, 1.0], true);
    }
    let shine = objects.len() - 12;
    if let Some(entry) = &mut objects[shine].texture_entry {
        for face in &mut Arc::make_mut(entry).faces {
            face.glow = 0.4;
        }
    }
    log::info!("demo see-through: boards {boards:?}, {} objects", objects.len());
    NetEvent::ObjectUpdates { handle: HANDLE, objects }
}

/// Pixels of this scenario's textures (RGBA8, 64x64).
pub fn texture(id: &Uuid) -> Option<(Vec<u8>, u32, u32)> {
    const N: u32 = 64;
    let of = |pixel: fn(u32, u32) -> [u8; 4]| {
        let pixels = (0..N * N).flat_map(|i| pixel(i % N, i / N)).collect();
        Some((pixels, N, N))
    };
    match *id {
        TEX_PATTERN => of(|x, y| {
            if (x / 16 + y / 8) % 2 == 0 {
                [235, 232, 225, 255]
            } else {
                [35, 38, 45, 255]
            }
        }),
        TEX_CUT_OUT => of(|x, y| [255, 255, 255, if (x / 8 + y / 8) % 2 == 0 { 255 } else { 0 }]),
        // strands 8 texels apart, solid in the middle and soft at the edge
        TEX_STRANDS => of(|x, _| [255, 255, 255, [0, 40, 120, 220, 255, 220, 120, 40][(x % 8) as usize]]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn objects(boards: Boards) -> Vec<ObjectUpdate> {
        match scene(boards) {
            NetEvent::ObjectUpdates { objects, .. } => objects,
            _ => panic!("no objects"),
        }
    }

    /// White and black differ in the boards' colour alone, or the difference
    /// of the two pictures would not be what comes through.
    #[test]
    fn only_the_boards_colour_changes() {
        let (white, black) = (objects(Boards::White), objects(Boards::Black));
        assert_eq!(white.len(), black.len());
        let mut repainted = 0;
        for (w, b) in white.iter().zip(&black) {
            assert_eq!((w.local_id, w.position, w.scale), (b.local_id, b.position, b.scale));
            repainted += usize::from(w.texture_entry != b.texture_entry);
        }
        assert_eq!(repainted, ROWS.len() * (UNDER.len() + ABOVE.len()) + 1);
    }

    #[test]
    fn the_left_boards_are_wholly_under_the_water() {
        let under: Vec<_> = objects(Boards::White)
            .into_iter()
            .filter(|o| o.position.x > NEAR.x - 50.0 && o.position.z < EYE.z - 1.0)
            .collect();
        assert_eq!(under.len(), ROWS.len() * UNDER.len());
        for o in under {
            assert!(o.position.z + o.scale.z / 2.0 <= EYE.z - 0.3 + 1e-4, "{:?}", o.position);
        }
    }
}
