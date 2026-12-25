//! A look as a file to hand on: saved to one, and loaded from one. Neither
//! way keeps a texture id of the sky or water, the viewer's built-in ones
//! included: a loaded look shows the default textures. Nor anything a look
//! does not set, the person's own among it, whatever the file says.

use super::store::{FORMAT, LookFile, Store};
use super::{NotLoaded, REFERENCE_VERSION, base, differences, names, parse_sky, parse_water, read, reference_environment, write};
use crate::settings::Settings;
use crate::world::night_sky::SkyPlace;
use aurora_llsd::Llsd;
use std::io::Read;
use std::path::Path;

/// A file larger than this is no look.
const MAX_BYTES: u64 = 1 << 20;

/// The longest name a file may give a look, in characters.
const NAME_MAX: usize = 64;

/// Where the person typed they are, for the night sky: in no file.
const WHERE: &[&str] = &["night_sky_place", "night_sky_latitude", "night_sky_longitude"];

const SKY_TEXTURES: &[&str] = &["sun_id", "moon_id", "cloud_id", "rainbow_id", "halo_id", "bloom_id"];
const WATER_TEXTURES: &[&str] = &["normal_map"];

/// Why a file was not loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotImported {
    /// No look file this build reads.
    NotALook,
    /// It differs from a version of the Reference this build does not have.
    Base(u32),
}

/// The stored `text` with only the members a sky or water map is written
/// with, the textures not among them. The values keep their text, so what is
/// loaded equals what was saved.
fn shared_map(text: &str, mut written: Llsd, textures: &[&str]) -> Option<String> {
    written.insert("reflection_probe_ambiance", 0.0f32);
    let mut map = aurora_llsd::from_notation(text.as_bytes()).ok()?;
    let known = written.as_map()?;
    if let Llsd::Map(map) = &mut map {
        map.retain(|key, _| known.contains_key(key) && !textures.contains(&key.as_str()));
        if let Some(Llsd::Map(haze)) = map.get_mut("legacy_haze") {
            haze.retain(|key, _| written["legacy_haze"].has(key));
        }
    }
    Some(aurora_llsd::to_notation(&map))
}

/// `name` on one line, without control characters and of bounded length.
fn plain_name(name: &str) -> String {
    // control characters, line separators and what reorders text
    let hidden = |c: char| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let name: String = name.trim().chars().filter(|c| !hidden(*c)).take(NAME_MAX).collect();
    name.trim().to_owned()
}

/// The look as a file may carry it, and the settings it states that this
/// leaves out.
fn for_sharing(look: LookFile) -> Result<(LookFile, Vec<String>), NotLoaded> {
    let base = base(look.base).ok_or(NotLoaded::Base(look.base))?;
    let (values, mut left_out) = differences::over(&base, &base, &base, &look.differences);
    // within the ranges settings.json is held to when it is read
    let mut held = Settings::default();
    write(&mut held, &values);
    let stated = read(&held);
    let held = read(&held.sanitized());
    // a stated value brought back into range is not passed on as stated
    for path in look.differences.keys() {
        let key = path.split('.').next().unwrap_or(path);
        if stated.get(key) != held.get(key) {
            left_out.push(path.clone());
        }
    }
    let mut differences = differences::between(&base, &held);
    // a named place's coordinates are no one's secret
    let typed = serde_json::to_value(SkyPlace::Custom).ok();
    if typed.is_some() && differences.get("night_sky_place") == typed.as_ref() {
        for path in WHERE {
            if differences.remove(*path).is_some() {
                left_out.push((*path).to_owned());
            }
        }
    }
    left_out.sort();
    left_out.dedup();
    // one this build cannot read is not passed on
    let (sky, water) = reference_environment();
    let sky = look
        .sky
        .as_deref()
        .filter(|text| parse_sky(text).is_some())
        .and_then(|text| shared_map(text, sky.settings_llsd(), SKY_TEXTURES));
    let water = look
        .water
        .as_deref()
        .filter(|text| parse_water(text).is_some())
        .and_then(|text| shared_map(text, water.settings_llsd(), WATER_TEXTURES));
    let shared = LookFile {
        format: FORMAT,
        name: plain_name(&look.name),
        base: look.base,
        differences,
        sky,
        water,
        my_lights_on: look.my_lights_on,
    };
    Ok((shared, left_out))
}

/// The saved look `name` as a file's bytes, and the settings it states that
/// the file does not.
pub fn export(s: &Settings, store: &Store, name: &str) -> Result<(Vec<u8>, Vec<String>), NotLoaded> {
    let (look, mut older_left_out) = match store.get(name) {
        Some(look) => (look.clone(), Vec::new()),
        // one still in settings.json states every value: what it loads
        None => {
            let old = s.looks.get(name).ok_or(NotLoaded::Unknown)?;
            let base = base(REFERENCE_VERSION).ok_or(NotLoaded::Base(REFERENCE_VERSION))?;
            let (differences, left_out) = differences::of_older(&base, &old.values);
            let look = LookFile {
                format: FORMAT,
                name: name.to_owned(),
                base: REFERENCE_VERSION,
                differences,
                sky: old.sky.clone(),
                water: None,
                my_lights_on: None,
            };
            (look, left_out)
        }
    };
    let (look, left_out) = for_sharing(look)?;
    older_left_out.extend(left_out);
    let bytes = serde_json::to_vec_pretty(&look).map_err(|_| NotLoaded::Unknown)?;
    Ok((bytes, older_left_out))
}

/// Keep the look a file holds, under its name or, where that is taken, the
/// name with a number: nothing saved is replaced. Returns the name and the
/// settings left out.
pub fn import(bytes: &[u8], s: &Settings, store: &mut Store) -> Result<(String, Vec<String>), NotImported> {
    let look = (bytes.len() as u64 <= MAX_BYTES)
        .then(|| serde_json::from_slice::<LookFile>(bytes).ok())
        .flatten()
        .filter(|look| look.format == FORMAT && !plain_name(&look.name).is_empty())
        .ok_or(NotImported::NotALook)?;
    let version = look.base;
    let (mut look, left_out) = for_sharing(look).map_err(|_| NotImported::Base(version))?;
    let taken = names(s, store);
    let wanted = look.name.clone();
    let mut n = 1;
    while taken.contains(&look.name) {
        n += 1;
        look.name = format!("{wanted} ({n})");
    }
    let name = look.name.clone();
    store.put(look);
    Ok((name, left_out))
}

/// A file's bytes, no more than one byte over what a look may be.
pub fn read_file(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::super::{SavedLook, compare, kept, save, sky_to_keep, water_to_keep};
    use super::*;

    fn memory() -> Store {
        Store::default()
    }

    /// A saved look with a sky and water, and values to keep and to leave.
    fn saved() -> (Settings, Store) {
        let (mut s, mut store) = (Settings::default(), memory());
        s.exposure = 1.5;
        let (sky, water) = reference_environment();
        save(&s, &mut store, "Mine", sky_to_keep(&sky, Some(0)), water_to_keep(&water, Some(0)));
        (s, store)
    }

    #[test]
    fn a_saved_file_names_no_texture_and_loads_as_the_same_look() {
        let (s, mut store) = saved();
        let (bytes, left_out) = export(&s, &store, "Mine").unwrap();
        assert!(left_out.is_empty(), "{left_out:?}");
        let text = String::from_utf8(bytes.clone()).unwrap();
        for key in SKY_TEXTURES.iter().chain(WATER_TEXTURES) {
            assert!(!text.contains(key), "{key} in {text}");
        }
        // the name is taken: the loaded one is kept beside it
        let (name, left_out) = import(&bytes, &s, &mut store).unwrap();
        assert_eq!((name.as_str(), left_out.len()), ("Mine (2)", 0));
        let found = compare(&s, &store, "Mine", Some(&name)).unwrap();
        assert!(found.rows.is_empty() && !found.skies_differ && !found.waters_differ, "{found:?}");
        assert_eq!(kept(&s, &store, &name), kept(&s, &store, "Mine"));
    }

    #[test]
    fn a_file_from_elsewhere_keeps_no_texture_private_value_or_filter_file() {
        let (s, mut store) = saved();
        let texture = uuid::Uuid::from_u128(0x1234_5678);
        let mine = store.get("Mine").unwrap().clone();
        let mut sky = parse_sky(mine.sky.as_deref().unwrap()).unwrap();
        (sky.sun_id, sky.moon_id, sky.cloud_id) = (texture, texture, texture);
        let mut water = parse_water(mine.water.as_deref().unwrap()).unwrap();
        water.normal_map = texture;
        let mut look = LookFile {
            sky: Some(aurora_llsd::to_notation(&sky.settings_llsd())),
            water: Some(aurora_llsd::to_notation(&water.settings_llsd())),
            ..mine
        };
        look.differences
            .insert("render_exceptions".into(), serde_json::json!({"secret": 1}));
        look.differences.insert("weather.saved".into(), serde_json::json!(["secret"]));
        look.differences
            .insert("world_look.looks".into(), serde_json::json!([{"id": "lut:secret.cube"}]));
        let bytes = serde_json::to_vec(&look).unwrap();
        let (name, left_out) = import(&bytes, &s, &mut store).unwrap();
        let held = serde_json::to_string(store.get(&name).unwrap()).unwrap();
        assert!(!held.contains("secret") && !held.contains(&texture.to_string()), "{held}");
        assert!(
            !left_out
                .iter()
                .any(|path| path.starts_with("render_exceptions") || path == "weather.saved")
        );
    }

    #[test]
    fn an_older_look_is_saved_to_a_file_without_the_private_values() {
        let (mut s, store) = (Settings::default(), memory());
        s.weather.debris_pictures_paper = vec!["C:/secret.png".into()];
        s.exposure = 1.5;
        let look = SavedLook {
            values: super::super::read(&s),
            sky: None,
        };
        s.looks.insert("Old".into(), look);
        let (bytes, _) = export(&s, &store, "Old").unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("exposure") && !text.contains("secret"), "{text}");
        // nothing of the same name is replaced, an older look's included
        let mut store = memory();
        let (name, _) = import(text.as_bytes(), &s, &mut store).unwrap();
        assert_eq!(name, "Old (2)");
    }

    #[test]
    fn a_file_keeps_values_in_range_a_plain_name_and_no_typed_place() {
        let (mut s, mut store) = (Settings::default(), memory());
        s.night_sky_place = SkyPlace::Custom;
        s.night_sky_latitude = 12.5;
        s.night_sky_longitude = -45.25;
        save(&s, &mut store, "Home", None, None);
        let (bytes, left_out) = export(&s, &store, "Home").unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("12.5") && !text.contains("45.25"), "{text}");
        assert!(left_out.iter().any(|path| path == "night_sky_latitude"), "{left_out:?}");
        let wild = br#"{"format":1,"name":"Wild\nname","base":1,"differences":{"exposure":1000.0}}"#;
        let (name, _) = import(wild, &s, &mut store).unwrap();
        assert_eq!(name, "Wildname");
        assert!(store.get(&name).unwrap().differences["exposure"].as_f64().unwrap() <= 4.0);
    }

    #[test]
    fn what_is_no_look_is_not_loaded() {
        let (s, mut store) = (Settings::default(), memory());
        for bytes in [&b"{}"[..], b"not json", br#"{"format":1,"name":" ","base":1,"differences":{}}"#] {
            assert_eq!(import(bytes, &s, &mut store), Err(NotImported::NotALook));
        }
        let newer = br#"{"format":1,"name":"New","base":9,"differences":{}}"#;
        assert_eq!(import(newer, &s, &mut store), Err(NotImported::Base(9)));
        assert_eq!(store.names().count(), 0);
    }
}
