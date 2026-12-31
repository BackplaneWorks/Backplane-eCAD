use super::*;

/// Track 9 runs along y = 5. There is a way up to x = 8, and nothing to do before x = 2.
struct Board(Vec<String>);
impl Picker for Board {
    fn hit(&mut self, at: XY) -> Option<u64> {
        ((at[1] - 5.).abs() < 0.2).then_some(9)
    }
    fn within(&mut self, _: Rect, _: bool) -> Vec<u64> {
        vec![]
    }
    fn connects(&mut self, _: XY) -> bool {
        false
    }
    fn spread_start(&mut self, raw: XY, at: XY) -> Option<(u64, XY)> {
        self.hit(raw).map(|id| (id, at))
    }
    fn spread_lead(&mut self, root: u64, ids: &[u64], from: XY, to: XY, distance: f64) -> Option<Dragged> {
        assert_eq!((root, ids, from), (9, &[3, 4][..], [1., 5.]));
        let runs = if to[0] < 2. { vec![] } else { vec![("F.Cu".to_owned(), 0.2, vec![[1., 5. + distance], to])] };
        Some(Dragged { aim: to, clear: to[0] <= 8., runs, ..Dragged::default() })
    }
    fn refuse(&mut self, why: &str) {
        self.0.push(why.into());
    }
}
fn spreading() -> (Tools, Board) {
    let mut t = Tools::default();
    t.selection = [3, 4].into();
    t.spreading.distance = 0.5;
    t.set_mode(Mode::Spread(vec![3, 4]));
    (t, Board(vec![]))
}
fn click(t: &mut Tools, at: XY, doc: &mut Board) -> Vec<Edit> {
    let mut out = t.down(at, at, 1, Mods::default(), doc);
    out.extend(t.up(at, doc));
    out
}
fn go(t: &mut Tools, at: XY, doc: &mut Board) {
    t.moved(at, 0.1);
    if t.guided() {
        t.guide(at, doc);
    }
}

#[test]
fn two_clicks_spread_and_what_blocks_leaves_the_last_way() {
    let (mut t, mut doc) = spreading();
    // Beside every track nothing starts.
    assert!(click(&mut t, [1., 9.], &mut doc).is_empty() && t.spreading.around.is_none());
    assert!(click(&mut t, [1., 5.], &mut doc).is_empty() && t.spreading.around == Some((9, [1., 5.])));
    go(&mut t, [6., 5.], &mut doc);
    assert!(!t.spreading.stuck && t.spreading.lead.as_ref().unwrap().aim == [6., 5.]);
    go(&mut t, [9., 5.], &mut doc);
    assert!(t.spreading.stuck && t.spreading.lead.as_ref().unwrap().aim == [6., 5.]);
    assert_eq!(click(&mut t, [9., 5.], &mut doc), [Edit::SpreadTracks { ids: vec![3, 4], around: 9, from: [1., 5.], to: [6., 5.], distance: 0.5 }]);
    assert!(*t.mode() == Mode::Select && t.selection.is_empty() && t.spreading.around.is_none() && doc.0.is_empty());
}

#[test]
fn nothing_to_do_and_escape_leave_the_selection() {
    let (mut t, mut doc) = spreading();
    click(&mut t, [1., 5.], &mut doc);
    assert!(click(&mut t, [1.5, 5.], &mut doc).is_empty());
    assert!(*t.mode() == Mode::Select && t.selection == [3, 4].into() && doc.0.len() == 1);
    let (mut t, mut doc) = spreading();
    click(&mut t, [1., 5.], &mut doc);
    t.cancel();
    assert!(*t.mode() == Mode::Select && t.selection == [3, 4].into() && t.spreading.around.is_none() && t.spreading.distance == 0.5);
}

#[test]
fn no_way_at_all_stays_in_hand() {
    let (mut t, mut doc) = spreading();
    t.spreading.around = Some((9, [1., 5.]));
    assert!(click(&mut t, [9., 5.], &mut doc).is_empty());
    assert!(matches!(t.mode(), Mode::Spread(_)) && doc.0.len() == 1);
}

#[test]
fn the_distance_steps_as_in_kicad() {
    let mut s = Spreading::default();
    let mut steps = vec![];
    for (up, grid) in [(true, 0.1), (true, 0.25), (false, 0.25), (false, 0.25), (true, 0.)] {
        s.step(up, grid);
        steps.push(s.distance);
    }
    assert_eq!(steps, [0.2, 0.5, 0.25, 0., 0.]);
}
