//! AURORA_DEMO_LIGHT_GRID=1: 64 coloured lamps in a grid on open ground at
//! night, to see which lights "Maximum nearby lights" keeps and how "Put
//! lights on the camera focus first" chooses them.
//!
//! Four columns running east (white, red, green, blue) by sixteen rows
//! running north, 2 m apart both ways: cubes of 0.5 m, 80 % transparent,
//! 0.2 m or more above the ground, each a light of 2 m radius (3 m once
//! extended as Firestorm's deferred lights are), white at intensity 1, the
//! colours at 0.8, falloff 0.75. The sun and the moon are below the horizon
//! and there is no ambient light. The avatar starts beside the near end.
//!
//! In an automated run the camera looks along the grid from above its south
//! end, and AURORA_DEMO_LIGHT_AIM="<frame>:<column>,<row>[,<lights>];…"
//! focuses it on a lamp at each frame, as an Alt-click on it does (column 0
//! to 3 from the west, row 0 to 15 from the south), with at most `lights`
//! lamps from then on. AURORA_DEMO_LIGHT_BY_AIM=0|1 sets the option for the
//! run. Neither is written to the settings, which every viewer shares.

use super::{HANDLE, demo_day, height, prim, shape, te};
use aurora_llsd::{Llsd, llsd_map};
use aurora_net::NetEvent;
use aurora_prim::params::{LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_SQUARE};
use aurora_prim::{ExtraParams, LightParams};
use glam::{Quat, Vec3};
use uuid::Uuid;

const FIRST_ID: u32 = 89_000;
const COLUMNS: u32 = 4;
const ROWS: u32 = 16;
const STEP: f32 = 2.0;
const SIZE: f32 = 0.5;
/// The south-west lamp's place in the region: open ground south west of the
/// plaza.
const SOUTH_WEST: (f32, f32) = (97.0, 56.0);

/// Whether the scenario is asked for.
pub fn enabled() -> bool {
    std::env::var("AURORA_DEMO_LIGHT_GRID").is_ok_and(|v| v.trim() == "1")
}

/// Where the avatar starts, on the ground beside the near end.
pub fn start() -> (f32, f32) {
    (SOUTH_WEST.0 - 3.0, SOUTH_WEST.1 - 4.0)
}

fn local_id(column: u32, row: u32) -> u32 {
    FIRST_ID + row * COLUMNS + column
}

/// The object id of a lamp, as `prim` makes it.
pub fn lamp_id(column: u32, row: u32) -> Uuid {
    Uuid::from_u128(0xA0E0_0000_0000_0000_0000_0000_0000_0000 | u128::from(local_id(column, row)))
}

fn place(column: u32, row: u32) -> Vec3 {
    let x = SOUTH_WEST.0 + column as f32 * STEP;
    let y = SOUTH_WEST.1 + row as f32 * STEP;
    // (0.25 m of clearance under the cube: the ground falls across its foot)
    Vec3::new(x, y, height(x, y) + SIZE * 0.5 + 0.25)
}

/// The automated run's view, eye and target: above the south end, down the
/// whole grid.
pub fn view() -> Option<(Vec3, Vec3)> {
    if !enabled() {
        return None;
    }
    let (a, b) = (place(0, 0), place(COLUMNS - 1, ROWS - 1));
    let middle = (a + b) * 0.5;
    let eye = Vec3::new(middle.x, a.y - 20.0, a.z + 22.0);
    Some((eye, middle))
}

/// One step of AURORA_DEMO_LIGHT_AIM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aim {
    pub frame: u64,
    pub column: u32,
    pub row: u32,
    pub lights: Option<usize>,
}

fn parse(spec: &str) -> Vec<Aim> {
    spec.split(';')
        .filter_map(|step| {
            let (frame, rest) = step.trim().split_once(':')?;
            let mut fields = rest.split(',').map(str::trim);
            let column = fields.next()?.parse().ok().filter(|c| *c < COLUMNS)?;
            let row = fields.next()?.parse().ok().filter(|r| *r < ROWS)?;
            Some(Aim {
                frame: frame.trim().parse().ok()?,
                column,
                row,
                lights: fields.next().and_then(|n| n.parse().ok()),
            })
        })
        .collect()
}

fn script() -> &'static [Aim] {
    static SCRIPT: std::sync::OnceLock<Vec<Aim>> = std::sync::OnceLock::new();
    SCRIPT.get_or_init(|| {
        let spec = std::env::var("AURORA_DEMO_LIGHT_AIM").unwrap_or_default();
        if enabled() { parse(&spec) } else { Vec::new() }
    })
}

/// The step that takes effect at `frame`, if one does.
pub fn aim_at(frame: u64) -> Option<Aim> {
    script().iter().find(|a| a.frame == frame).copied()
}

/// The most lamps the script allows at `frame`; None, the setting's.
pub fn lights_at(frame: u64) -> Option<usize> {
    script().iter().filter(|a| a.frame <= frame).filter_map(|a| a.lights).next_back()
}

/// AURORA_DEMO_LIGHT_BY_AIM: the option for this run, with the grid or
/// another demo scene; None, the setting.
pub fn by_aim() -> Option<bool> {
    static BY_AIM: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    *BY_AIM.get_or_init(|| {
        let v = std::env::var("AURORA_DEMO_LIGHT_BY_AIM").ok();
        v.map(|v| v.trim() == "1")
    })
}

/// The region's night: sun and moon straight down, no ambient, no haze glow
/// nor stars; a probe ambiance, so that the sky is not a classic one.
fn night() -> Llsd {
    let q = Quat::from_rotation_arc(Vec3::X, -Vec3::Z);
    let arr = |v: &[f64]| Llsd::Array(v.iter().map(|x| Llsd::Real(*x)).collect());
    let down = [f64::from(q.x), f64::from(q.y), f64::from(q.z), f64::from(q.w)];
    demo_day(llsd_map! {
        "type" => "sky",
        "sun_rotation" => arr(&down),
        "moon_rotation" => arr(&down),
        "sunlight_color" => arr(&[0.0, 0.0, 0.0]),
        "gamma" => 1.0,
        "reflection_probe_ambiance" => 0.1,
        "star_brightness" => 0.0,
        "legacy_haze" => llsd_map! { "ambient" => arr(&[0.0, 0.0, 0.0]) },
    })
}

pub fn events() -> Vec<NetEvent> {
    if !enabled() {
        return Vec::new();
    }
    let colours = [
        [1.0, 1.0, 1.0, 1.0],
        [1.0, 0.0, 0.0, 0.8],
        [0.0, 1.0, 0.0, 0.8],
        [0.0, 0.0, 1.0, 0.8],
    ];
    let mut objects = Vec::new();
    for row in 0..ROWS {
        for column in 0..COLUMNS {
            let [r, g, b, intensity] = colours[column as usize];
            objects.push(prim(
                local_id(column, row),
                place(column, row),
                Quat::IDENTITY,
                Vec3::splat(SIZE),
                shape(LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_SQUARE, 100, 0, 0),
                te([r, g, b, 0.2], 0, false, 0.0),
                ExtraParams {
                    light: Some(LightParams {
                        color: [r, g, b, intensity],
                        radius: 2.0,
                        cutoff: 0.0,
                        falloff: 0.75,
                    }),
                    ..Default::default()
                },
                "",
            ));
        }
    }
    log::info!("demo light grid: {} lamps", objects.len());
    // an EEP region: without the ExtEnvironment capability its day is not
    // shown
    let caps = [
        ("GetDisplayNames".to_owned(), "demo://names".to_owned()),
        ("ExtEnvironment".to_owned(), "demo://environment".to_owned()),
    ];
    vec![
        NetEvent::Capabilities {
            handle: HANDLE,
            caps: std::sync::Arc::new(caps.into_iter().collect()),
        },
        NetEvent::Environment {
            handle: HANDLE,
            parcel_id: -1,
            environment: night(),
        },
        NetEvent::ObjectUpdates { handle: HANDLE, objects },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_aim_script_reads_frames_lamps_and_limits() {
        let steps = parse("620:1,8; 700:0,15,16;bad;800:4,0;900:2,16");
        assert_eq!(
            steps,
            [
                Aim {
                    frame: 620,
                    column: 1,
                    row: 8,
                    lights: None
                },
                Aim {
                    frame: 700,
                    column: 0,
                    row: 15,
                    lights: Some(16)
                },
            ]
        );
    }
}
