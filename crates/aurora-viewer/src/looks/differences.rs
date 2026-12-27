//! A look as what differs from a version of the Reference. A difference names
//! a setting, or a member of one (`weather.fog_density`, `camera.fov`).

use super::{LENS_FOV, accepts, read, write};
use crate::settings::Settings;
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// What moves with the clock: held at the Reference's, so that two pictures
/// of one view are equal.
const STILL: &[&str] = &[
    "weather.precipitation_on",
    "weather.debris_on",
    "weather.debris_stream",
    "weather.tumbleweeds",
    "weather.thunder",
    "weather.wind_on",
    "weather.aurora",
    "sea",
    "water_effects",
    "motion_blur",
    "night_sky_hour",
    "autotune.continuous",
    "draw_distance_stepping",
];

/// The person's own, which no look holds: their saved presets, their picture
/// files and their choices about particular avatars.
const PRIVATE: &[&str] = &[
    "weather.debris_pictures_leaves",
    "weather.debris_pictures_paper",
    "weather.debris_not_foliage",
    "sea.saved",
    "weather.saved",
    "render_exceptions",
];

/// A look sets these only when it states them.
const OPTIONAL: &[&str] = &["draw_distance", LENS_FOV];

/// The photo filters that are files of the person's own.
const OWN_FILTER: &str = "lut:";

/// Is `path` the setting `held`, or a member of it?
pub(super) fn under(path: &str, held: &str) -> bool {
    path.strip_prefix(held).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Is `path` one of the moving settings, or a member of one?
fn still(path: &str) -> bool {
    STILL.iter().any(|held| under(path, held))
}

/// Is `path` one of the private settings, or a member of one? Nothing names
/// such a path: it may hold the person's file paths.
fn private(path: &str) -> bool {
    PRIVATE.iter().any(|held| under(path, held))
}

/// Is `key` a private setting as a whole?
fn held_private(key: &str) -> bool {
    PRIVATE.contains(&key)
}

/// Set the value at `path`, or take it away: a list left empty is not
/// written out (`weather.saved`).
pub(super) fn set(look: &mut Map<String, Value>, path: &str, value: Option<&Value>) {
    let (parents, member) = match path.rsplit_once('.') {
        Some((parents, member)) if !look.contains_key(path) => (Some(parents), member),
        _ => (None, path),
    };
    let mut object = look;
    for part in parents.into_iter().flat_map(|p| p.split('.')) {
        let Some(next) = object.get_mut(part).and_then(Value::as_object_mut) else {
            return;
        };
        object = next;
    }
    match value {
        Some(value) => {
            object.insert(member.to_owned(), value.clone());
        }
        None => {
            object.remove(member);
        }
    }
}

/// Put what is held back where it belongs: the moving values at the base's,
/// the private ones at the person's. Returns the paths that were elsewhere.
fn enforce(look: &mut Map<String, Value>, base: &Map<String, Value>, mine: &Map<String, Value>) -> Vec<String> {
    // the base's, with the person's own where they belong: a moving value
    // that holds a private one (`sea`) is not elsewhere for that
    let mut wanted = base.clone();
    keep_private(&mut wanted, mine);
    let mut moved = Vec::new();
    for path in STILL.iter().chain(PRIVATE) {
        let value = at(&wanted, path);
        if at(look, path) != value {
            set(look, path, value);
            moved.push((*path).to_owned());
        }
    }
    moved
}

/// Put the person's private values in `look`.
pub(super) fn keep_private(look: &mut Map<String, Value>, mine: &Map<String, Value>) {
    for path in PRIVATE {
        set(look, path, at(mine, path));
    }
}

/// The value at `path`: a key of `look`, else a member below one.
pub(super) fn at<'a>(look: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    if let Some(v) = look.get(path) {
        return Some(v);
    }
    let mut parts = path.split('.');
    let mut v = look.get(parts.next()?)?;
    for part in parts {
        v = v.as_object()?.get(part)?;
    }
    Some(v)
}

/// Replace a member that is there. False: there is none.
fn replace(v: &mut Value, path: &[&str], new: &Value) -> bool {
    match path.split_first() {
        None => {
            *v = new.clone();
            true
        }
        Some((part, rest)) => v
            .as_object_mut()
            .and_then(|o| o.get_mut(*part))
            .is_some_and(|member| replace(member, rest, new)),
    }
}

/// The key of `look` that holds `path`, and that key's value with the member
/// at `path` replaced by `new`.
fn changed(look: &Map<String, Value>, path: &str, new: &Value) -> Option<(String, Value)> {
    let (key, rest) = if look.contains_key(path) {
        (path, Vec::new())
    } else {
        let mut parts = path.split('.');
        (parts.next()?, parts.collect())
    };
    let mut value = look.get(key)?.clone();
    replace(&mut value, &rest, new).then(|| (key.to_owned(), value))
}

/// What one side of a row holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Held {
    Value(Value),
    /// The side does not set it (the draw distance and the field of view).
    NotSet,
    /// Stated by the look and not loaded: this build cannot read it.
    Unreadable,
    /// Stated by the look and not loaded: a look holds it still.
    Still,
    /// The side keeps no sky or water.
    NotSaved,
    /// A sky's or water's picture: the usual one, one of its own, or one of
    /// its own that is not the other side's.
    DefaultPicture,
    OwnPicture,
    OtherPicture,
}

impl From<Option<&Value>> for Held {
    fn from(value: Option<&Value>) -> Held {
        value.map_or(Held::NotSet, |v| Held::Value(v.clone()))
    }
}

/// One setting two sides of a comparison do not hold alike.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub path: String,
    pub left: Held,
    pub right: Held,
}

/// One side of a comparison: what loading it over the base gives.
pub struct Side {
    look: Map<String, Value>,
    /// What it states and the load leaves out, and why.
    left_out: Vec<(String, Held)>,
}

impl Side {
    /// What loading this side gives for the setting `key`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.look.get(key)
    }
}

/// A look that is the base plus `stated`.
pub fn side(base: &Map<String, Value>, stated: &Map<String, Value>) -> Side {
    let (mut look, left_out) = over(base, base, base, stated);
    for path in OPTIONAL.iter().filter(|path| !stated.contains_key(**path)) {
        look.remove(*path);
    }
    let left_out = left_out
        .into_iter()
        .map(|path| {
            let why = if still(&path) { Held::Still } else { Held::Unreadable };
            (path, why)
        })
        .collect();
    Side { look, left_out }
}

/// The keys of an older look's `values` that this build cannot read.
pub fn unreadable(values: &Map<String, Value>) -> Vec<String> {
    values
        .iter()
        // a private one is the person's whatever the look holds
        .filter(|(key, value)| !held_private(key) && !accepts(key, value))
        .map(|(key, _)| key.clone())
        .collect()
}

/// An older look, which states every value it was saved with and loads all
/// of them but the private ones.
pub fn older_side(base: &Map<String, Value>, values: &Map<String, Value>) -> Side {
    // written and read back, as loading it does: a member an older build's
    // group lacks takes its default, and what cannot be read is left out
    let mut loaded = Settings::default();
    write(&mut loaded, base);
    write(&mut loaded, values);
    let mut look = read(&loaded);
    keep_private(&mut look, base);
    let left_out = unreadable(values).into_iter().map(|path| (path, Held::Unreadable)).collect();
    for path in OPTIONAL.iter().filter(|path| !values.contains_key(**path)) {
        look.remove(*path);
    }
    Side { look, left_out }
}

/// What `left` and `right` hold differently once loaded; `right` None: the
/// Reference.
pub fn rows(base: &Map<String, Value>, left: &Side, right: Option<&Side>) -> Vec<Row> {
    let theirs = match right {
        Some(side) => side.look.clone(),
        // the Reference: what the look leaves alone is no difference
        None => {
            let mut look = base.clone();
            for path in OPTIONAL.iter().filter(|path| !left.look.contains_key(**path)) {
                look.remove(*path);
            }
            look
        }
    };
    let mut found = Vec::new();
    let keys: BTreeSet<&String> = left.look.keys().chain(theirs.keys()).collect();
    for key in keys {
        walk(key, left.look.get(key), theirs.get(key), &mut found);
    }
    // under the Reference's own sky the time of day is not shown, and what
    // the settings hold for it is whatever the panels last had
    if [&left.look, &theirs]
        .iter()
        .all(|look| look.get("reference_sky") == Some(&Value::Bool(true)))
    {
        found.retain(|row| row.path != "time_of_day");
    }
    // what a side leaves out has no value there to show; the other's stays
    for row in &mut found {
        if let Some(why) = why(&left.left_out, &row.path) {
            row.left = why;
        }
        if let Some(why) = right.and_then(|side| why(&side.left_out, &row.path)) {
            row.right = why;
        }
    }
    // a setting left out that shows no difference is listed too, once, with
    // what the other side holds
    let left_out: BTreeSet<&String> = left
        .left_out
        .iter()
        .chain(right.iter().flat_map(|side| &side.left_out))
        .map(|(path, _)| path)
        .collect();
    for path in left_out {
        if found.iter().any(|row| under(&row.path, path)) {
            continue;
        }
        let mine = why(&left.left_out, path).unwrap_or_else(|| at(&left.look, path).into());
        let other = match right {
            Some(side) => why(&side.left_out, path).unwrap_or_else(|| at(&side.look, path).into()),
            None => at(base, path).into(),
        };
        found.push(Row {
            path: path.clone(),
            left: mine,
            right: other,
        });
    }
    found
}

/// Why `path`, or what holds it, is among what a side leaves out.
fn why(left_out: &[(String, Held)], path: &str) -> Option<Held> {
    left_out.iter().find(|(held, _)| under(path, held)).map(|(_, why)| why.clone())
}

fn walk(path: &str, left: Option<&Value>, right: Option<&Value>, found: &mut Vec<Row>) {
    match (left, right) {
        (Some(Value::Object(a)), Some(Value::Object(b))) => {
            let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
            for key in keys {
                walk(&format!("{path}.{key}"), a.get(key), b.get(key), found);
            }
        }
        (Some(a), Some(b)) if same(path, a, b) => {}
        (None, None) => {}
        _ => found.push(Row {
            path: path.to_owned(),
            left: left.into(),
            right: right.into(),
        }),
    }
}

/// Take the person's own filter files out of the filters on the view.
fn drop_own_filters(look: &mut Map<String, Value>) {
    let Some(world) = look.get_mut("world_look").and_then(Value::as_object_mut) else {
        return;
    };
    if let Some(looks) = world.get_mut("looks").and_then(Value::as_array_mut) {
        looks.retain(|layer| !layer["id"].as_str().is_some_and(|id| id.starts_with(OWN_FILTER)));
    }
    if let Some(settings) = world.get_mut("look_settings").and_then(Value::as_object_mut) {
        settings.retain(|id, _| !id.starts_with(OWN_FILTER));
    }
}

/// An older look's `values` as differences from `base`, and what of them
/// that leaves out: unreadable, or moving and away from the base's.
pub(super) fn of_older(base: &Map<String, Value>, values: &Map<String, Value>) -> (Map<String, Value>, Vec<String>) {
    let look = older_side(base, values).look;
    let mut left_out = unreadable(values);
    let moved = STILL
        .iter()
        .filter(|path| at(&look, path).is_some() && at(&look, path) != at(base, path));
    left_out.extend(moved.map(|path| (*path).to_owned()));
    (between(base, &look), left_out)
}

/// What `values` shows that `base` does not.
pub(super) fn between(base: &Map<String, Value>, values: &Map<String, Value>) -> Map<String, Value> {
    let (mut base, mut values) = (base.clone(), values.clone());
    drop_own_filters(&mut values);
    // gone before comparing: a value stored whole holds none of them, and no
    // look states what is live. Those go unreported: loading ignores them
    for path in STILL.iter().chain(PRIVATE).chain(super::fixed::LIVE) {
        set(&mut base, path, None);
        set(&mut values, path, None);
    }
    let mut found = Map::new();
    for (key, value) in &values {
        if let Some(from) = base.get(key) {
            compare(key, from, value, &mut found);
        }
    }
    // without the Reference's sky the preset is stated even where it is the
    // Reference's: a file leaving it out means another one (`legacy_preset`)
    if found.get("reference_sky") == Some(&Value::Bool(false))
        && let Some(preset) = values.get("time_of_day")
    {
        found.insert("time_of_day".to_owned(), preset.clone());
    }
    found
}

/// A look saved while the Reference still named time of day preset 1 left
/// that value out: without the Reference's sky, no preset stated means 1.
fn legacy_preset(stated: &Map<String, Value>) -> Map<String, Value> {
    let mut stated = stated.clone();
    if stated.get("reference_sky") == Some(&Value::Bool(false)) {
        stated.entry("time_of_day").or_insert_with(|| 1.into());
    }
    stated
}

/// Member by member where both hold the same ones, else the whole value.
fn compare(path: &str, from: &Value, to: &Value, found: &mut Map<String, Value>) {
    if same(path, from, to) {
        return;
    }
    match (from, to) {
        (Value::Object(a), Value::Object(b)) if a.len() == b.len() && a.keys().all(|k| b.contains_key(k)) => {
            for (member, value) in b {
                compare(&format!("{path}.{member}"), &a[member], value, found);
            }
        }
        _ => {
            found.insert(path.to_owned(), to.clone());
        }
    }
}

fn same(path: &str, a: &Value, b: &Value) -> bool {
    // room for the last bit of a zoom in and back out
    if path == LENS_FOV
        && let (Some(a), Some(b)) = (a.as_f64(), b.as_f64())
    {
        return (a - b).abs() < 1e-6;
    }
    a == b
}

/// The values a look shows: `base` with its `stated` differences. The private
/// ones stay as in `mine`, the person's own, and so do the optional ones,
/// unless `shown`, what was on screen, had left the base's. Also returns the
/// differences left out: unknown, unreadable or held still; a private one is
/// not named.
pub(super) fn over(
    base: &Map<String, Value>,
    mine: &Map<String, Value>,
    shown: &Map<String, Value>,
    stated: &Map<String, Value>,
) -> (Map<String, Value>, Vec<String>) {
    let mut look = base.clone();
    enforce(&mut look, base, mine);
    for &key in OPTIONAL {
        let zoomed = shown.get(key).filter(|v| base.get(key).is_some_and(|b| !same(key, b, v)));
        if let Some(value) = zoomed.or_else(|| mine.get(key)) {
            look.insert(key.to_owned(), value.clone());
        }
    }
    let mut left_out = Vec::new();
    for (path, value) in &legacy_preset(stated) {
        match changed(&look, path, value) {
            Some((key, whole)) if !still(path) && !private(path) && accepts(&key, &whole) => {
                look.insert(key, whole);
            }
            _ => left_out.push(path.clone()),
        }
    }
    // a whole value may carry members that are held back
    left_out.extend(enforce(&mut look, base, mine));
    left_out.retain(|path| !private(path));
    drop_own_filters(&mut look);
    (look, left_out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_value_inside_a_moving_one_is_not_reported() {
        let base = serde_json::json!({"sea": {"enabled": false, "saved": []}});
        let mine = serde_json::json!({"sea": {"enabled": true, "saved": [1]}});
        let (base, mine) = (base.as_object().unwrap(), mine.as_object().unwrap());
        let (look, left_out) = over(base, mine, mine, &Map::new());
        assert!(left_out.is_empty(), "{left_out:?}");
        assert_eq!(at(&look, "sea.saved"), at(mine, "sea.saved"));
        assert_eq!(at(&look, "sea.enabled"), at(base, "sea.enabled"));
    }

    #[test]
    fn every_path_held_back_is_in_the_reference() {
        let base = super::super::base(super::super::REFERENCE_VERSION).unwrap();
        for path in STILL.iter().chain(PRIVATE).chain(OPTIONAL) {
            // an empty list of presets is not written out
            assert!(*path == "weather.saved" || at(&base, path).is_some(), "no {path}");
        }
    }

    #[test]
    fn the_time_of_day_is_not_listed_under_the_references_own_sky() {
        let base = super::super::base(super::super::REFERENCE_VERSION).unwrap();
        let listed = |stated: Value| -> Vec<String> {
            let look = side(&base, stated.as_object().unwrap());
            rows(&base, &look, None).into_iter().map(|row| row.path).collect()
        };
        assert!(listed(serde_json::json!({"time_of_day": 0})).is_empty());
        assert!(listed(serde_json::json!({"time_of_day": 4})).is_empty());
        let other = listed(serde_json::json!({"time_of_day": 4, "reference_sky": false}));
        assert_eq!(other, ["reference_sky", "time_of_day"]);
    }

    #[test]
    fn a_value_one_side_leaves_out_does_not_hide_the_others() {
        let base = super::super::base(super::super::REFERENCE_VERSION).unwrap();
        let older = older_side(&base, serde_json::json!({"tonemapper": "newer"}).as_object().unwrap());
        let other = side(&base, serde_json::json!({"tonemapper": 0}).as_object().unwrap());
        let found = rows(&base, &older, Some(&other));
        let row = found.iter().find(|row| row.path == "tonemapper").unwrap();
        assert_eq!(
            (row.left.clone(), row.right.clone()),
            (Held::Unreadable, Held::Value(Value::from(0)))
        );
        assert_eq!(found.iter().filter(|row| row.path == "tonemapper").count(), 1);
        // against the Reference: one row, with the Reference's value
        let found = rows(&base, &older, None);
        let row = found.iter().find(|row| row.path == "tonemapper").unwrap();
        assert_eq!(row.right, Held::from(base.get("tonemapper")));
        assert_eq!(found.iter().filter(|row| row.path == "tonemapper").count(), 1);
    }

    #[test]
    fn a_moving_setting_a_file_states_is_listed_as_held_still() {
        let base = super::super::base(super::super::REFERENCE_VERSION).unwrap();
        let look = side(&base, serde_json::json!({"sea.enabled": true}).as_object().unwrap());
        let found = rows(&base, &look, None);
        let row = found.iter().find(|row| row.path == "sea.enabled").unwrap();
        assert_eq!(row.left, Held::Still);
    }

    #[test]
    fn no_private_setting_is_named() {
        let base = super::super::base(super::super::REFERENCE_VERSION).unwrap();
        let mut weather = base["weather"].clone();
        weather["debris_pictures_leaves"] = serde_json::json!(["secret"]);
        weather["saved"] = serde_json::json!(["secret"]);
        let stated = serde_json::json!({
            "weather": weather,
            "weather.debris_pictures_paper": ["secret"],
            "sea.saved": ["secret"],
            "render_exceptions": {"secret": 1},
        });
        let stated = stated.as_object().unwrap();
        let (_, left_out) = over(&base, &base, &base, stated);
        assert!(!left_out.iter().any(|path| private(path)), "{left_out:?}");
        for look in [side(&base, stated), older_side(&base, stated)] {
            for found in [rows(&base, &look, None), rows(&base, &side(&base, &Map::new()), Some(&look))] {
                assert!(!found.iter().any(|row| private(&row.path)), "{found:?}");
                assert!(!format!("{found:?}").contains("secret"), "{found:?}");
            }
        }
    }

    #[test]
    fn the_persons_filter_files_are_not_stated() {
        let base = super::super::base(super::super::REFERENCE_VERSION).unwrap();
        let mut values = base.clone();
        values["world_look"] = serde_json::json!({
            "on": true,
            "looks": [{"id": "lut:mine.cube"}, {"id": "aurora:warm"}],
            "look_settings": {"lut:mine.cube": {}},
        });
        let found = between(&base, &values);
        assert!(!serde_json::to_string(&found).unwrap().contains("mine"));
        assert_eq!(found["world_look.looks"], serde_json::json!([{"id": "aurora:warm"}]));
    }
}
