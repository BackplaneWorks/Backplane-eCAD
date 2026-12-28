use super::*;

fn item(list: &[(&str, &str)]) -> Properties {
    list.iter().map(|(k, v)| (k.to_string(), v.to_string(), *k != "Kind")).collect()
}
fn on(keys: &[&str]) -> Keys {
    keys.iter().map(|k| k.to_string()).collect()
}
/// One that takes everything except what `no` says.
fn plan(source: &Properties, target: &Properties, keys: &Keys, no: impl Fn(&[(String, String)]) -> Option<&'static str>) -> Result<Vec<(String, String)>, String> {
    changes(source, target, keys, &mut |list| {
        if let Some(why) = no(list) {
            return Err(why.into());
        }
        let mut now = target.clone();
        for (k, v) in list {
            now.iter_mut().find(|p| p.0 == *k).unwrap().1 = v.clone();
        }
        Ok(now)
    })
}
fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn every_key_is_known_and_named_once() {
    let mut all = Keys::new();
    for f in OWN {
        let of = offers(f.0);
        assert_eq!(of.iter().map(|o| o.1).collect::<BTreeSet<_>>().len(), of.len(), "{}", f.0);
        all.extend(of.into_iter().map(|o| o.0));
        assert!(fit(f.0, f.0));
    }
    assert!(usual().is_subset(&all));
}

#[test]
fn a_track_gives_its_width_but_not_its_layer_to_another_kind() {
    let track = item(&[("Kind", "track"), ("Width", "0.4"), ("Layer", "F.Cu")]);
    let line = item(&[("Kind", "graphic"), ("Line style", "solid"), ("Width", "0.1"), ("Layer", "B.Cu")]);
    let table = item(&[("Kind", "table"), ("Border width", "0.1"), ("Layer", "B.Cu")]);
    let mut keys = usual();
    keys.insert("route/Layer".into());
    assert_eq!(plan(&track, &line, &keys, |_| None).unwrap(), pairs(&[("Width", "0.4")]));
    assert_eq!(plan(&track, &table, &keys, |_| None).unwrap(), pairs(&[("Border width", "0.4")]));
    let other = item(&[("Kind", "track"), ("Width", "0.4"), ("Layer", "B.Cu")]);
    assert_eq!(plan(&track, &other, &keys, |_| None).unwrap(), pairs(&[("Layer", "F.Cu")]));
    assert!(plan(&track, &track, &keys, |_| None).unwrap().is_empty());
    assert!(plan(&track, &line, &Keys::new(), |_| None).unwrap().is_empty());
}

#[test]
fn a_refusal_is_an_error_only_within_one_kind() {
    let track = item(&[("Kind", "track"), ("Width", "0.4")]);
    let line = item(&[("Kind", "graphic"), ("Line style", "solid"), ("Width", "0.1")]);
    let thin = item(&[("Kind", "track"), ("Width", "0.1")]);
    assert!(plan(&track, &line, &usual(), |_| Some("no")).unwrap().is_empty());
    assert!(plan(&track, &thin, &usual(), |_| Some("no")).unwrap_err().contains("no"));
}

#[test]
fn one_change_opens_the_way_for_another() {
    // A drill of 0.8 does not go into a via of 0.6, so the size has to come first, whichever is listed first.
    let big = item(&[("Kind", "via"), ("Size", "1.2"), ("Drill", "0.8")]);
    let small = item(&[("Kind", "via"), ("Size", "0.6"), ("Drill", "0.3")]);
    let fits = |start: (f64, f64)| {
        move |list: &[(String, String)]| {
            let (mut size, mut drill) = start;
            for (k, v) in list {
                *(if k == "Size" { &mut size } else { &mut drill }) = v.parse().unwrap();
            }
            (drill >= size).then_some("the hole is too big")
        }
    };
    for (a, b, start) in [(&big, &small, (0.6, 0.3)), (&small, &big, (1.2, 0.8))] {
        assert_eq!(plan(a, b, &usual(), fits(start)).unwrap().len(), 2);
    }
}

#[test]
fn what_was_chosen_is_read_back() {
    let dir = std::env::temp_dir().join(format!("match-properties-{}", std::process::id()));
    let file = dir.join("a/match.json");
    let keys = on(&["via/Hole", "common/Layer"]);
    write(&keys, &file).unwrap();
    assert_eq!(read(&file), Some(keys));
    std::fs::write(&file, "{").unwrap();
    assert_eq!(read(&file), None);
    std::fs::remove_dir_all(dir).unwrap();
}
