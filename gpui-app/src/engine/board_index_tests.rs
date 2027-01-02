use super::*;

/// A footprint with two pads, a track, a via and another track, on two nets and without one.
fn doc() -> Doc {
    let mut doc = Doc { kind: KB_DOC_BOARD, rev: 1, strings: b"GNDVCCGND".to_vec().into(), ..Doc::default() };
    let item = |kind: u32, net: (u32, u32), x: i64, parent: u32| Raw {
        kind, net_off: net.0, net_len: net.1, x0: x, x1: x + 500_000, y0: -3, y1: 400_000, parent, uuid_hi: x as u64 + 1, uuid_lo: 7, ..Raw::default()
    };
    doc.items = vec![
        item(KB_ITEM_FOOTPRINT, (0, 0), 0, KB_NONE),
        item(KB_ITEM_PAD, (0, 3), 1_000_000, 0),
        item(KB_ITEM_TRACK, (3, 3), 2_000_000, KB_NONE),
        item(KB_ITEM_PAD, (3, 3), 9_800_000, 0),
        item(KB_ITEM_VIA, (0, 0), 4_000_000, KB_NONE),
        // The name of a net may stand in the list of texts more than once.
        item(KB_ITEM_TRACK, (6, 3), 5_000_000, KB_NONE),
    ].into();
    doc.ids = vec![4, 4, 9, 4, 2, 3].into();
    doc
}

#[test]
fn a_board_is_looked_up_as_it_is_gone_through() {
    let doc = doc();
    let board = doc.looked_up().unwrap();
    assert_eq!(board.of_net("GND"), [1, 5]);
    assert_eq!(board.of_net("VCC"), [2, 3]);
    assert_eq!(board.of_net(""), [4], "of what has no net only copper");
    assert!(board.of_net("+5V").is_empty());
    assert_eq!(doc.of_ids(&[9, 4]).unwrap(), [0, 1, 2, 3]);
    assert!(doc.of_ids(&[1]).unwrap().is_empty());
    assert_eq!(doc.place_of((9_800_001, 7)).unwrap(), Some(3));
    assert_eq!(doc.place_of((1, 1)).unwrap(), None);
    let on = doc.on_net("VCC", &[KB_ITEM_TRACK]).unwrap();
    assert_eq!(on.iter().map(|t| (t.0, t.1.x0)).collect::<Vec<_>>(), [(9, 2_000_000)]);
}

#[test]
fn pads_are_found_about_a_place() {
    let doc = doc();
    assert_eq!(doc.pads_about([1_200_000, 100_000], 0).unwrap(), [1]);
    // Its box reaches into the next square.
    assert_eq!(doc.pads_about([10_100_000, 100_000], 0).unwrap(), [3]);
    assert_eq!(doc.pads_about([5_000_000, -900_000], 5_000_000).unwrap(), [1, 3]);
    assert!(doc.pads_about([5_000_000, 0], 1_000_000).unwrap().is_empty());
}

#[test]
fn another_revision_is_looked_up_anew() {
    let mut doc = doc();
    let first = doc.looked_up().unwrap();
    assert!(Arc::ptr_eq(&first, &doc.looked_up().unwrap()));
    doc.rev = 2;
    doc.items[2].net_off = 0;
    let second = doc.looked_up().unwrap();
    assert_eq!(second.of_net("GND"), [1, 2, 5]);
    // A list of its own, though it is at the same revision.
    doc.items.pop();
    assert_eq!(doc.looked_up().unwrap().of_net("GND"), [1, 2]);
}
