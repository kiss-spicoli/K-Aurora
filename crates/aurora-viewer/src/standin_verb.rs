//! The stand-in verbs of the file control channel, as lines of text:
//! `avatar standin <verb> ...` and `get avatar.standin.<key> ...`. Aurora's own.
//!
//! The conventions are those of the external control specialist
//! (`catalog/agents/external-control/verb-spec-v1.md`): a stand-in is named by
//! `n=<int>` and never defaulted, every number is a named argument with its
//! unit in the name (`height_m=0.5`), one verb to a line, and an answer is
//! `ok <the verb words> <the values>` or `error <the reason>`. A verb
//! addresses stand-ins only: none of them changes the avatar we logged in as,
//! spends anything or writes inventory.
//!
//! This file only reads a line; `app/standins.rs` carries a verb out.

/// One verb for one stand-in.
#[derive(Debug, Clone, PartialEq)]
pub enum Verb {
    /// `avatar standin new [name=<word>] [follow=on|off]`
    New { name: Option<String>, follow: bool },
    /// `avatar standin duplicate n=<int>`
    Duplicate(u32),
    /// `avatar standin adopt n=<int>`
    Adopt(u32),
    /// `avatar standin release`
    Release,
    /// `avatar standin delete n=<int>`
    Delete(u32),
    /// `avatar standin rename n=<int> name=<word>`
    Rename(u32, String),
    /// `avatar standin hide n=<int>` / `show n=<int>`
    Hide(u32, bool),
    /// `avatar standin follow n=<int> on|off`
    Follow(u32, bool),
    /// `avatar standin hover n=<int> height_m=<n>`
    Hover(u32, f32),
    /// `avatar standin move n=<int> x_m=<n> y_m=<n> z_m=<n>`: the adopted one.
    Move(u32, [f32; 3]),
    /// `avatar standin dress n=<int>`: as the avatar we logged in as is now.
    Dress(u32),
    /// `get avatar.standin.list`
    List,
    /// `get avatar.standin.position n=<int>`
    Position(u32),
}

/// What a line is: a verb of ours, or not ours (None: another verb's line).
pub fn parse(line: &str) -> Option<Result<Verb, String>> {
    let line = line.split(';').next().unwrap_or("").trim();
    let line = line
        .strip_prefix('#')
        .map_or(line, |r| r.split_once(' ').map_or("", |(_, rest)| rest.trim()));
    let mut words = line.split_whitespace();
    match words.next()? {
        "avatar" if words.next() == Some("standin") => Some(verb(words.collect())),
        "get" => {
            let key = words.next()?;
            let rest: Vec<&str> = words.collect();
            match key {
                "avatar.standin.list" => Some(if rest.is_empty() {
                    Ok(Verb::List)
                } else {
                    Err(unknown_word(rest[0]))
                }),
                "avatar.standin.position" => Some(selector(&rest).map(Verb::Position)),
                _ => None,
            }
        }
        _ => None,
    }
}

fn unknown_word(word: &str) -> String {
    format!("unknown argument {word}")
}

fn verb(words: Vec<&str>) -> Result<Verb, String> {
    let Some((name, rest)) = words.split_first() else {
        return Err("avatar standin <new|duplicate|adopt|release|delete|rename|hide|show|follow|hover|move|dress>".to_owned());
    };
    match *name {
        "new" => {
            let mut name = None;
            let mut follow = false;
            for word in rest {
                match word.split_once('=') {
                    Some(("name", value)) if !value.is_empty() => name = Some(value.to_owned()),
                    Some(("follow", value)) => follow = on_off(value)?,
                    _ => return Err(unknown_word(word)),
                }
            }
            Ok(Verb::New { name, follow })
        }
        "duplicate" => selector(rest).map(Verb::Duplicate),
        "adopt" => selector(rest).map(Verb::Adopt),
        "release" => match rest.first() {
            None => Ok(Verb::Release),
            Some(word) => Err(unknown_word(word)),
        },
        "delete" => selector(rest).map(Verb::Delete),
        "dress" => selector(rest).map(Verb::Dress),
        "hide" => selector(rest).map(|n| Verb::Hide(n, true)),
        "show" => selector(rest).map(|n| Verb::Hide(n, false)),
        "rename" => {
            let n = number(rest)?;
            let name = argument(rest, "name").ok_or("missing argument name")?;
            if name.is_empty() {
                return Err("missing argument name".to_owned());
            }
            exactly(rest, &["n", "name"])?;
            Ok(Verb::Rename(n, name.to_owned()))
        }
        "follow" => {
            let n = number(rest)?;
            let state: Vec<&&str> = rest.iter().filter(|w| !w.contains('=')).collect();
            match state.as_slice() {
                [one] => {
                    let named: Vec<&str> = rest.iter().copied().filter(|w| w.contains('=')).collect();
                    exactly(&named, &["n"])?;
                    Ok(Verb::Follow(n, on_off(one)?))
                }
                _ => Err("missing argument on|off".to_owned()),
            }
        }
        "hover" => {
            let n = number(rest)?;
            exactly(rest, &["n", "height_m"])?;
            Ok(Verb::Hover(n, metres(rest, "height_m")?))
        }
        "move" => {
            let n = number(rest)?;
            exactly(rest, &["n", "x_m", "y_m", "z_m"])?;
            Ok(Verb::Move(n, [metres(rest, "x_m")?, metres(rest, "y_m")?, metres(rest, "z_m")?]))
        }
        other => Err(format!("unknown verb {other}")),
    }
}

fn on_off(word: &str) -> Result<bool, String> {
    match word {
        "on" => Ok(true),
        "off" => Ok(false),
        other => Err(format!("bad word {other}: write on or off")),
    }
}

/// The value of `name=value`, if there is such a word.
fn argument<'a>(words: &[&'a str], name: &str) -> Option<&'a str> {
    words
        .iter()
        .find_map(|w| w.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v))
}

/// Refuse a word that is not one of `known` (a bare number is never guessed).
fn exactly(words: &[&str], known: &[&str]) -> Result<(), String> {
    for word in words {
        match word.split_once('=') {
            Some((key, _)) if known.contains(&key) => {}
            Some((key, _)) => return Err(format!("unknown argument {key}")),
            None if word.parse::<f32>().is_ok() => {
                return Err(match known.iter().find(|k| **k != "n" && argument(words, k).is_none()) {
                    Some(missing) => format!("unit missing: write {missing}=<n>"),
                    None => unknown_word(word),
                });
            }
            None => return Err(unknown_word(word)),
        }
    }
    Ok(())
}

/// `n=<int>`, and nothing else.
fn selector(words: &[&str]) -> Result<u32, String> {
    let n = number(words)?;
    exactly(words, &["n"])?;
    Ok(n)
}

fn number(words: &[&str]) -> Result<u32, String> {
    let n = argument(words, "n").ok_or("missing argument n")?;
    n.parse::<u32>().map_err(|_| format!("bad number {n}"))
}

fn metres(words: &[&str], name: &str) -> Result<f32, String> {
    let value = argument(words, name).ok_or_else(|| format!("missing argument {name}"))?;
    match value.parse::<f32>() {
        Ok(x) if x.is_finite() => Ok(x),
        _ => Err(format!("bad number {value}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(line: &str) -> Verb {
        parse(line).expect("ours").expect("a verb")
    }

    fn refused(line: &str) -> String {
        parse(line).expect("ours").expect_err("a refusal")
    }

    #[test]
    fn the_verbs_are_read_with_their_stand_in_numbers() {
        assert_eq!(ok("avatar standin new"), Verb::New { name: None, follow: false });
        assert_eq!(
            ok("avatar standin new name=Erica follow=on"),
            Verb::New {
                name: Some("Erica".into()),
                follow: true
            }
        );
        assert_eq!(ok("avatar standin adopt n=3"), Verb::Adopt(3));
        assert_eq!(ok("avatar standin release"), Verb::Release);
        assert_eq!(ok("avatar standin duplicate n=2"), Verb::Duplicate(2));
        assert_eq!(ok("avatar standin delete n=2"), Verb::Delete(2));
        assert_eq!(ok("avatar standin rename n=4 name=Erica"), Verb::Rename(4, "Erica".into()));
        assert_eq!(ok("avatar standin hide n=1"), Verb::Hide(1, true));
        assert_eq!(ok("avatar standin show n=1"), Verb::Hide(1, false));
        assert_eq!(ok("avatar standin follow n=1 on"), Verb::Follow(1, true));
        assert_eq!(ok("avatar standin follow n=1 off"), Verb::Follow(1, false));
        assert_eq!(ok("avatar standin dress n=1"), Verb::Dress(1));
        assert_eq!(ok("get avatar.standin.list"), Verb::List);
        assert_eq!(ok("get avatar.standin.position n=3"), Verb::Position(3));
    }

    #[test]
    fn a_number_carries_its_unit_in_its_name_in_any_order() {
        assert_eq!(ok("avatar standin hover n=3 height_m=0.5"), Verb::Hover(3, 0.5));
        assert_eq!(ok("avatar standin hover height_m=-0.25 n=3"), Verb::Hover(3, -0.25));
        assert_eq!(
            ok("avatar standin move n=2 x_m=128 y_m=64.5 z_m=22"),
            Verb::Move(2, [128.0, 64.5, 22.0])
        );
    }

    #[test]
    fn nothing_is_defaulted_or_guessed() {
        assert_eq!(refused("avatar standin adopt"), "missing argument n");
        assert_eq!(refused("avatar standin adopt n=x"), "bad number x");
        assert_eq!(refused("avatar standin adopt 3"), "missing argument n");
        assert_eq!(refused("avatar standin adopt n=3 4"), "unknown argument 4");
        assert_eq!(refused("avatar standin hover n=3 0.5"), "unit missing: write height_m=<n>");
        assert_eq!(refused("avatar standin hover n=3"), "missing argument height_m");
        assert_eq!(refused("avatar standin hover n=3 height_m=abc"), "bad number abc");
        assert_eq!(refused("avatar standin hover n=3 height_cm=5"), "unknown argument height_cm");
        assert_eq!(refused("avatar standin move n=1 x_m=1 y_m=2"), "missing argument z_m");
        assert_eq!(refused("avatar standin follow n=1"), "missing argument on|off");
        assert_eq!(refused("avatar standin follow n=1 maybe"), "bad word maybe: write on or off");
        assert_eq!(refused("avatar standin rename n=1"), "missing argument name");
        assert_eq!(refused("avatar standin dance n=1"), "unknown verb dance");
        assert_eq!(refused("avatar standin release n=1"), "unknown argument n=1");
        assert_eq!(refused("get avatar.standin.position"), "missing argument n");
    }

    #[test]
    fn an_id_and_a_reason_tag_are_not_part_of_the_verb() {
        assert_eq!(ok("#42 avatar standin adopt n=3"), Verb::Adopt(3));
        assert_eq!(ok("avatar standin adopt n=3; why \"to look\""), Verb::Adopt(3));
        // chains are a chat feature: after a `;` comes only the reason tag
        assert_eq!(ok("avatar standin new; rename Erica"), Verb::New { name: None, follow: false });
    }

    #[test]
    fn other_lines_are_left_to_their_own_verbs() {
        assert!(parse("camera aim yaw_deg=90 pitch_deg=0").is_none());
        assert!(parse("get camera.fov").is_none());
        assert!(parse("set camera.fov 1.0").is_none());
        assert!(parse("avatar wave").is_none());
        assert!(parse("").is_none());
    }
}
