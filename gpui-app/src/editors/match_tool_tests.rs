use super::*;

/// Items 1 to 5 on a row: a track that is copied from, a track, a line, a via and what fits nothing.
#[derive(Default)]
struct Row {
    gone: bool,
    asked: Vec<Vec<u64>>,
    said: String,
}
impl Picker for Row {
    fn hit(&mut self, at: XY) -> Option<u64> {
        self.under(at).first().copied()
    }
    fn under(&mut self, at: XY) -> Vec<u64> {
        let id = (at[0] / 10.).round() as u64;
        // The via lies on the second track.
        if id == 2 { vec![4, 2] } else if (1..=5).contains(&id) { vec![id] } else { vec![] }
    }
    fn within(&mut self, area: Rect, _: bool) -> Vec<u64> {
        (1..=5).rev().filter(|id| (area[0]..=area[2]).contains(&(*id as f64 * 10.))).collect()
    }
    fn connects(&mut self, _: XY) -> bool {
        false
    }
    fn match_family(&mut self, id: u64) -> Option<&'static str> {
        match id {
            1 if self.gone => None,
            1 | 2 => Some("route"),
            3 => Some("shape"),
            4 => Some("via"),
            _ => None,
        }
    }
    fn match_edit(&mut self, source: u64, to: &[u64], _: &Keys) -> Option<Edit> {
        assert_eq!(source, 1);
        self.asked.push(to.to_vec());
        Some(Edit::SetProperties { changes: to.iter().map(|id| (*id, "Width".into(), "1".into())).collect() })
    }
    fn refuse(&mut self, why: &str) {
        self.said = why.into();
    }
}
fn click(t: &mut Tools, row: &mut Row, at: XY) -> usize {
    t.down(at, at, 1, Mods::default(), row).len() + t.up(at, row).len()
}

#[test]
fn a_click_takes_what_fits_and_a_box_all_of_it_at_once() {
    let (mut t, mut row) = (Tools::default(), Row::default());
    t.start_matching(1);
    assert!(t.guided());
    t.guide([20., 0.], &mut row);
    assert_eq!(t.matching.lit, [2]);
    assert_eq!(click(&mut t, &mut row, [20., 0.]), 1);
    for nothing in [[10., 0.], [50., 0.], [90., 0.]] {
        assert_eq!(click(&mut t, &mut row, nothing), 0);
    }
    t.down([0., 5.], [0., 5.], 1, Mods::default(), &mut row);
    t.moved_to([60., -5.], [60., -5.], 0.1);
    t.guide([60., -5.], &mut row);
    assert_eq!(t.matching.lit, [2, 3]);
    assert_eq!(t.up([60., -5.], &mut row).len(), 1);
    assert_eq!(row.asked, [vec![2], vec![2, 3]]);
    assert_eq!((t.mode(), &*t.selection), (&Mode::Match(1), &BTreeSet::from([1])));
    t.cancel();
    assert_eq!((t.mode(), &*t.selection), (&Mode::Select, &BTreeSet::from([1])));
}

#[test]
fn it_ends_when_its_source_is_gone() {
    let (mut t, mut row) = (Tools::default(), Row::default());
    t.start_matching(1);
    row.gone = true;
    assert_eq!(click(&mut t, &mut row, [30., 0.]), 0);
    assert!(row.said.contains("gone") && row.asked.is_empty());
    assert_eq!(t.mode(), &Mode::Select);
}

/// The last move and the release can be in different places.
#[test]
fn a_box_goes_to_where_the_button_is_released() {
    for lasso in [false, true] {
        for (last, end, want) in [(35., 25., vec![2]), (25., 35., vec![2, 3])] {
            let (mut t, mut row) = (Tools { lasso, ..Tools::default() }, Row::default());
            t.start_matching(1);
            t.down([0., 5.], [0., 5.], 1, Mods::default(), &mut row);
            t.moved_to([1., -4.], [1., -4.], 0.1);
            t.moved_to([last, -5.], [last, -5.], 0.1);
            t.set_box_end([end, -5.]);
            t.up([end, -5.], &mut row);
            // What a lasso went round before stays in it.
            assert_eq!(row.asked, [if lasso { vec![2, 3] } else { want }], "{lasso} {last} {end}");
        }
    }
}
