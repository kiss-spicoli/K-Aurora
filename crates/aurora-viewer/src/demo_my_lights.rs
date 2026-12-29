//! `AURORA_DEMO_MY_LIGHTS`: My Lights around our avatar at dusk
//! (`world::my_lights`).
//!
//! - `1`: a key spot front left aimed at the head, a rim point light behind
//!   the chest, and a fixed spot on the ground through a patterned texture;
//! - `only`: the same with Only My Lights (no prim or worn light; with
//!   `AURORA_DEMO_PROJECTOR` its lights go dark);
//! - `off`: the master switch off, the image without them, to compare;
//! - `key`, `rim`, `floor`: that light alone, seen from the side;
//! - `negative`: the same three lights and a fourth, "Shade", a point light
//!   of intensity -1 in front of the avatar's chest, which takes light away
//!   from the rug and the avatar's front: compare with `1`;
//! - `negfloor`: the floor spot alone at intensity -1, seen from the side
//!   like `floor`, to compare what a negative spot does in fog and on gloss;
//! - `fogspot`, `negfogspot`, `fogoff`: a level spot (+1, -1, or the switch
//!   off) whose long cone crosses the side view, for the Aurora Weather fog
//!   (`AURORA_FOG=1 AURORA_FOG_TIER=lights`);
//! - `plaza`, `plaza-off`: the floor spot alone on the plaza's bare floor
//!   (no rug), on and with the master switch off, the same view, so the
//!   pool on a dark floor can be measured.
//! - `floor-old`, `floor-nocopy`: `floor`, the image saved by its texture's
//!   id as before items were kept: the light takes the item that may be
//!   copied, or (`floor-nocopy`: there is none) projects the default circle;
//! - `goes-out`: the three lights, and the master switch off at frame 900.
//!
//! The lights are set for the session only: nothing is saved to the
//! account's `my_lights.json`, nor to the shared settings.

use super::*;
use crate::world::my_lights::{MyLight, MyLights, Placement, Spot};

/// The frame the lights are set on, once the avatar stands on the plaza.
pub const FRAME: u64 = 300;

/// The frame `goes-out` turns the master switch off on.
pub const OUT_FRAME: u64 = 900;

/// The demo image's inventory item.
const IMAGE_ITEM: Uuid = Uuid::from_u128(0xDE40_7E10_0000_0000_0000_0000_0000_0107);

/// The demo image in the agent's inventory, which is read: to copy, but for
/// `floor-nocopy`.
pub fn seed(mode: &str, inv: &mut crate::world::inventory::Inventory, agent: Uuid) {
    use crate::world::inventory::actions;
    if inv.owner.is_nil() {
        inv.owner = agent;
    }
    let owner_mask = if mode == "floor-nocopy" { actions::TRANSFER } else { actions::COPY };
    inv.add_items(vec![aurora_net::inventory::InvItem {
        id: IMAGE_ITEM,
        parent: inv.root,
        asset_id: TEX_PROJECTED,
        name: "Projected quarters (light)".into(),
        owner: agent,
        creator: agent,
        base_mask: actions::FULL,
        owner_mask,
        ..Default::default()
    }]);
    inv.set_background_idle(true);
}

/// The scenario's mode, when it is on.
pub fn mode() -> Option<String> {
    std::env::var("AURORA_DEMO_MY_LIGHTS").ok().filter(|m| !m.is_empty() && m != "0")
}

/// AURORA_DEMO_MY_LIGHTS_WINDOW=1: the My Lights window opens with the
/// scenario's first light selected; `beacons`: with Show beacons on;
/// `edit`: and its handles shown, as
/// Edit in world does; `edit-minimized`: then the window is minimized
/// (`MINIMIZE_FRAME`), which hides the handles.
pub fn window() -> Option<bool> {
    match std::env::var("AURORA_DEMO_MY_LIGHTS_WINDOW").ok()?.as_str() {
        "1" | "beacons" => Some(false),
        "edit" | "edit-minimized" => Some(true),
        _ => None,
    }
}

/// The frame `edit-minimized` minimizes the window on.
pub const MINIMIZE_FRAME: u64 = FRAME + 60;

/// AURORA_DEMO_MY_LIGHTS_WINDOW=edit-minimized.
pub fn minimized() -> bool {
    std::env::var("AURORA_DEMO_MY_LIGHTS_WINDOW").is_ok_and(|m| m == "edit-minimized")
}

/// A low sun behind the camera's left, so the scene is dim enough for the
/// lights to read (the sky keeps its own sun; `AURORA_DEMO_SUN` wins).
pub fn sun() -> Option<Vec3> {
    mode().map(|_| {
        let (azimuth, elevation) = (200f32.to_radians(), 3f32.to_radians());
        Vec3::new(elevation.cos() * azimuth.cos(), elevation.cos() * azimuth.sin(), elevation.sin())
    })
}

/// The scenario's lights around an avatar standing at `at`, turned `yaw`
/// (radians, 0 facing east), in the region `region` named `name`, whose
/// corner is at `origin` (global metres), on `grid`.
pub fn lights(mode: &str, at: Vec3, yaw: f32, region: u64, name: &str, origin: (u32, u32), grid: &str) -> MyLights {
    let key = MyLight {
        name: "Key".to_owned(),
        color: [1.0, 0.92, 0.8],
        intensity: 0.6,
        radius: 4.0,
        falloff: 1.0,
        placement: Placement::Follow {
            joint: "mChest".to_owned(),
            distance: 1.6,
            height: 0.6,
            azimuth: 35.0,
        },
        spot: Some(Spot {
            aim_joint: "mHead".to_owned(),
            fov: 0.9,
            ..Spot::default()
        }),
        ..MyLight::default()
    };
    let rim = MyLight {
        name: "Rim".to_owned(),
        color: [0.55, 0.7, 1.0],
        intensity: 0.5,
        radius: 1.5,
        falloff: 1.0,
        placement: Placement::Follow {
            joint: "mChest".to_owned(),
            distance: 0.8,
            height: 0.3,
            azimuth: 180.0,
        },
        ..MyLight::default()
    };
    // 2 m in front of the avatar, 3 m above the ground, pointing straight
    // down: KStorm's reference case (white, radius 5, field of view 90°,
    // focus and ambiance 0), so the two images compare
    let front = Vec3::new(yaw.cos(), yaw.sin(), 0.0);
    let ground = at + front * 2.0;
    let spot_at = Vec3::new(ground.x, ground.y, floor_at(ground.x, ground.y) + 3.0);
    let saved_id = matches!(mode, "floor-old" | "floor-nocopy");
    let floor = MyLight {
        name: "Floor".to_owned(),
        radius: 5.0,
        placement: Placement::Fixed {
            region,
            region_name: name.to_owned(),
            grid: grid.to_owned(),
            base: [
                f64::from(origin.0) + f64::from(spot_at.x),
                f64::from(origin.1) + f64::from(spot_at.y),
                f64::from(spot_at.z),
            ],
            offset: [0.0; 3],
        },
        spot: Some(Spot {
            texture: saved_id.then_some(TEX_PROJECTED),
            texture_item: (!saved_id).then_some(IMAGE_ITEM),
            aim_fixed: true,
            aim_heading: 0.0,
            aim_elevation: -90.0,
            ..Spot::default()
        }),
        ..MyLight::default()
    };
    // a negative light (intensity -1) 1.4 m in front of the chest: it takes
    // away what the key and the floor spot give there
    let shade = MyLight {
        name: "Shade".to_owned(),
        color: [1.0; 3],
        intensity: -1.0,
        radius: 3.0,
        falloff: 1.0,
        placement: Placement::Follow {
            joint: "mChest".to_owned(),
            distance: 1.4,
            height: 0.2,
            azimuth: 0.0,
        },
        ..MyLight::default()
    };
    // a long horizontal beam for the fog: a spot 7 m in front of the avatar,
    // 1.5 m up, aimed level back past it, so that its cone crosses the side
    // view (`fogspot`, `negfogspot`, and `fogoff` with the switch off)
    let beam = |intensity: f32| {
        let at_beam = at + front * 7.0;
        let from = Vec3::new(at_beam.x, at_beam.y, floor_at(at_beam.x, at_beam.y) + 1.5);
        let back = -front;
        MyLight {
            name: "Beam".to_owned(),
            radius: 14.0,
            intensity,
            placement: Placement::Fixed {
                region,
                region_name: name.to_owned(),
                grid: grid.to_owned(),
                base: [
                    f64::from(origin.0) + f64::from(from.x),
                    f64::from(origin.1) + f64::from(from.y),
                    f64::from(from.z),
                ],
                offset: [0.0; 3],
            },
            spot: Some(Spot {
                aim_fixed: true,
                aim_heading: back.x.atan2(back.y).to_degrees().rem_euclid(360.0),
                aim_elevation: 0.0,
                ..Spot::default()
            }),
            ..MyLight::default()
        }
    };
    // `key`, `rim`, `floor`: that light alone, to check where each one is
    let lights = match mode {
        "key" => vec![key],
        "rim" => vec![rim],
        "floor" | "floor-old" | "floor-nocopy" | "plaza" | "plaza-off" => vec![floor],
        "negative" => vec![key, rim, floor, shade],
        "fogspot" | "fogoff" => vec![beam(1.0)],
        "negfogspot" => vec![beam(crate::world::my_lights::MIN_INTENSITY)],
        // the floor spot alone at intensity -1, to compare with `floor`
        "negfloor" => {
            let mut dark = floor;
            dark.intensity = crate::world::my_lights::MIN_INTENSITY;
            vec![dark]
        }
        _ => vec![key, rim, floor],
    };
    MyLights {
        master: mode != "off" && mode != "plaza-off" && mode != "fogoff",
        only_mine: mode == "only",
        beacons: std::env::var("AURORA_DEMO_MY_LIGHTS_WINDOW").is_ok_and(|m| m == "beacons"),
        lights,
        reference_master: None,
    }
}

/// A pale rug on the plaza under the floor spot, as KStorm's reference
/// image has: the plaza's dark floor shows a spot's pool too faintly to
/// judge it.
/// None on the bare plaza (`plaza`, `plaza-off`).
pub fn rug(mode: &str, at: Vec3, yaw: f32) -> Option<NetEvent> {
    if mode.starts_with("plaza") {
        return None;
    }
    let front = Vec3::new(yaw.cos(), yaw.sin(), 0.0);
    let ground = at + front * 2.0;
    let pos = Vec3::new(ground.x, ground.y, floor_at(ground.x, ground.y) + 0.01);
    Some(NetEvent::ObjectUpdates {
        handle: HANDLE,
        objects: vec![prim(
            68400,
            pos,
            Quat::from_rotation_z(yaw),
            Vec3::new(4.0, 3.0, 0.02),
            Default::default(),
            te([0.8, 0.76, 0.68, 1.0], 0, false, 0.0),
            Default::default(),
            "",
        )],
    })
}

/// A mode that shows one light alone.
pub fn single(mode: &str) -> bool {
    matches!(
        mode,
        "key" | "rim" | "floor" | "floor-old" | "floor-nocopy" | "negfloor" | "fogspot" | "negfogspot" | "fogoff" | "plaza" | "plaza-off"
    )
}

/// The camera: 4 m in front of the avatar, a little above its head, so the
/// key's side, the rim and the floor spot are all in view; for a light
/// alone, from the avatar's right side, so in front and behind read as
/// right and left of the image.
pub fn view(mode: &str, at: Vec3, yaw: f32) -> (Vec3, Vec3) {
    let front = Vec3::new(yaw.cos(), yaw.sin(), 0.0);
    let left = Vec3::new(-yaw.sin(), yaw.cos(), 0.0);
    if single(mode) {
        (at - left * 5.0 + front * 0.5 + Vec3::Z * 1.5, at + front * 0.5 + Vec3::Z * 0.3)
    } else {
        (at + front * 4.5 + left * 1.0 + Vec3::Z * 1.2, at + front * 1.0 + Vec3::Z * 0.2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scenario_has_its_three_lights_and_its_modes() {
        let make = |mode| lights(mode, Vec3::new(128.0, 128.0, 22.0), 0.0, 7, "Plaza", (256_000, 256_000), "");
        let on = make("1");
        assert!(on.master && !on.only_mine);
        assert_eq!(on.lights.len(), 3);
        assert!(on.lights.iter().all(MyLight::lit));
        // the floor spot is fixed with a fixed aim, the key spot follows
        assert_eq!(on.lights[2].fixed_aim(), Some((0.0, -90.0)));
        assert_eq!(on.lights[0].fixed_aim(), None);
        let Placement::Fixed { base, .. } = &on.lights[2].placement else {
            panic!("the floor spot is fixed");
        };
        // 3 m above the ground under it, whatever the avatar's height
        assert_eq!(base[..2], [256_130.0, 256_128.0]);
        assert_eq!(base[2], f64::from(floor_at(130.0, 128.0) + 3.0));
        assert!(make("only").only_mine);
        assert!(!make("off").master);
        assert_eq!(make("rim").lights[0].name, "Rim");
        assert!(single("floor") && !single("1"));
        // the negative scenario adds a light that takes light away
        let negative = make("negative");
        assert_eq!(negative.lights.len(), 4);
        assert_eq!(negative.lights[3].intensity, crate::world::my_lights::MIN_INTENSITY);
        assert!(negative.lights.iter().all(MyLight::lit));
    }
}
