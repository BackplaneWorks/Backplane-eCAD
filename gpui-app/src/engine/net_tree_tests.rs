use super::*;
/// `KICAD_TEST_NETS`: a folder with KiCad's demo projects.
#[test]
#[ignore = "requires KICAD_TEST_NETS and the real Blood library"]
fn nets_are_listed_as_in_kicad() {
    let demos = PathBuf::from(std::env::var("KICAD_TEST_NETS").unwrap());
    for name in ["complex_hierarchy", "video", "jetson-agx-thor-baseboard"] {
        let root = demos.join(name).join(format!("{name}.kicad_sch"));
        let mut doc = Document::open(&root).unwrap();
        let tree = HierarchyTree::from_root(&root).unwrap();
        let start = std::time::Instant::now();
        let (marks, nets) = doc.nets_reader().read_tree(&tree, &vec![]).unwrap().unwrap();
        let nets = nets.unwrap();
        eprintln!("{name}: {} nets in {:?}", nets.len(), start.elapsed());
        let start = std::time::Instant::now();
        assert_eq!(doc.nets_reader().read_tree(&tree, &marks).unwrap().unwrap(), (marks, None));
        eprintln!("{name}: nothing new in {:?}", start.elapsed());
        let mut out = String::new();
        for (net, on) in &nets {
            out += &format!("{}\n", net_shown(net));
            for sheet in on {
                out += &format!("  {}\n", sheet.name);
                let mut rows: Vec<String> = sheet.things.iter().map(|t| t.row(|v| format!("{} mils", (v / 0.0254).round()))).collect();
                rows.sort();
                out.extend(rows.iter().map(|r| format!("    {r}\n")));
            }
        }
        fs::write(demos.join(format!("{name}.nets")), out).unwrap();
    }
}

/// Upward & cross-sibling global-name propagation on pinless multi-sheet schematics:
/// - `root` feeds `Q[0..1]` to `sibling` (visited first, no global tap) and `mid` (feeds `leaf`
///   which taps `E0` with `global_label "A"`).
/// - `root` also feeds scalar wire `SIG` to `mid` where `global_label "G_SCALAR"` names it.
/// - `root` has an unrelated local wire `UNREL` that must stay `/UNREL`.
#[test]
fn pinless_global_on_lower_sheet_propagates_up_to_root_and_earlier_sibling() {
    let root_path = PathBuf::from("/virtual/top.kicad_sch");
    let sib_path = PathBuf::from("/virtual/sib.kicad_sch");
    let mid_path = PathBuf::from("/virtual/mid.kicad_sch");
    let leaf_path = PathBuf::from("/virtual/leaf.kicad_sch");

    let root_sch = sexpr::parse(r#"(kicad_sch
        (uuid "root-u")
        (bus (pts (xy 0 0) (xy 40 0)) (uuid "rb0"))
        (label "Q[0..1]" (at 10 0 0) (uuid "rl_q"))
        (wire (pts (xy 0 20) (xy 20 20)) (uuid "rw_q0"))
        (label "Q0" (at 10 20 0) (uuid "rl_q0"))
        (wire (pts (xy 0 30) (xy 20 30)) (uuid "rw_q1"))
        (label "Q1" (at 10 30 0) (uuid "rl_q1"))
        (wire (pts (xy 0 40) (xy 40 40)) (uuid "rw_sig"))
        (label "SIG" (at 10 40 0) (uuid "rl_sig"))
        (wire (pts (xy 0 60) (xy 20 60)) (uuid "rw_unrel"))
        (label "UNREL" (at 10 60 0) (uuid "rl_unrel"))
        (sheet (at 40 0) (size 20 20) (uuid "sh-sib")
            (property "Sheetname" "Sib")
            (property "Sheetfile" "sib.kicad_sch")
            (pin "F[0..1]" input (at 40 0 180) (uuid "sp-sib-bus"))
        )
        (sheet (at 40 30) (size 20 20) (uuid "sh-mid")
            (property "Sheetname" "Mid")
            (property "Sheetfile" "mid.kicad_sch")
            (pin "D[0..1]" input (at 40 0 180) (uuid "sp-mid-bus"))
            (pin "P" input (at 40 40 180) (uuid "sp-mid-p"))
        )
    )"#).unwrap();

    // Sibling is visited BEFORE Mid and has no global label of its own.
    let sib_sch = sexpr::parse(r#"(kicad_sch
        (uuid "sib-u")
        (bus (pts (xy 0 0) (xy 40 0)) (uuid "sb0"))
        (hierarchical_label "F[0..1]" (at 0 0 0) (uuid "shl_f"))
        (wire (pts (xy 0 20) (xy 20 20)) (uuid "sw_f0"))
        (label "F0" (at 10 20 0) (uuid "sl_f0"))
        (wire (pts (xy 0 30) (xy 20 30)) (uuid "sw_f1"))
        (label "F1" (at 10 30 0) (uuid "sl_f1"))
    )"#).unwrap();

    // Mid passes D[0..1] down to Leaf without tapping it, and taps scalar P with G_SCALAR.
    let mid_sch = sexpr::parse(r#"(kicad_sch
        (uuid "mid-u")
        (bus (pts (xy 0 0) (xy 40 0)) (uuid "mb0"))
        (hierarchical_label "D[0..1]" (at 0 0 0) (uuid "mhl_d"))
        (wire (pts (xy 0 40) (xy 30 40)) (uuid "mw_p"))
        (hierarchical_label "P" (at 0 40 0) (uuid "mhl_p"))
        (global_label "G_SCALAR" (at 30 40 0) (uuid "mgl_s"))
        (sheet (at 40 0) (size 20 20) (uuid "sh-leaf")
            (property "Sheetname" "Leaf")
            (property "Sheetfile" "leaf.kicad_sch")
            (pin "E[0..1]" input (at 40 0 180) (uuid "sp-leaf-bus"))
        )
    )"#).unwrap();

    // Leaf taps E0 with global_label "A".
    let leaf_sch = sexpr::parse(r#"(kicad_sch
        (uuid "leaf-u")
        (bus (pts (xy 0 0) (xy 40 0)) (uuid "lb0"))
        (hierarchical_label "E[0..1]" (at 0 0 0) (uuid "lhl_e"))
        (wire (pts (xy 0 20) (xy 30 20)) (uuid "lw_e0"))
        (label "E0" (at 0 20 0) (uuid "ll_e0"))
        (global_label "A" (at 30 20 0) (uuid "lgl_a"))
    )"#).unwrap();

    let sheets = vec![
        (root_path.clone(), root_sch),
        (sib_path.clone(), sib_sch),
        (mid_path.clone(), mid_sch),
        (leaf_path.clone(), leaf_sch),
    ];
    let htree = HierarchyTree::read(&root_path, &mut |p| {
        sheets
            .iter()
            .find(|(f, _)| f == p)
            .map(|(_, s)| s.clone())
            .ok_or_else(|| format!("missing {}", p.display()))
    })
    .unwrap();
    let empty_netlist = sexpr::parse("(export (nets))").unwrap();
    let net_tree = read(&empty_netlist, &htree, &sheets, "top", &Value::Null).unwrap();

    // "/Q0" must be completely replaced by "A" across Root, Sib (visited first!), Mid, and Leaf.
    assert!(!net_tree.contains_key("/Q0"), "stale /Q0 should be renamed to A: {:?}", net_tree.keys().collect::<Vec<_>>());
    let a_sheets: Vec<&str> = net_tree["A"].iter().map(|s| s.name.as_str()).collect();
    assert_eq!(a_sheets, vec!["top", "top/Mid", "top/Mid/Leaf", "top/Sib"]);
    // Q1 has no global tap, so it stays /Q1 across Root, Sib, Mid, and Leaf.
    assert!(net_tree.contains_key("/Q1"));
    // Scalar SIG -> G_SCALAR propagates up to Root.
    assert!(!net_tree.contains_key("/SIG"));
    let g_sheets: Vec<&str> = net_tree["G_SCALAR"].iter().map(|s| s.name.as_str()).collect();
    assert_eq!(g_sheets, vec!["top", "top/Mid"]);
    // Unrelated local label is untouched.
    assert!(net_tree.contains_key("/UNREL"));
}

/// Negative isolation & mixed-depth controls:
/// 1. Siblings L and R both use hierarchical label `IN` (wired to global `Q` and `Z`, fed from
///    root `/LEFT` and `/RIGHT`): must NOT merge `Q` and `Z`.
/// 2. Unrelated children S1 (`X[0..1]` + `A[0..1]`), S2 (`X[0..1]` + `Z[0..1]`), and S3 (global
///    scalar `X0`): local `X0` must NOT cross-contaminate `A0`, `Z0`, and `X0`.
/// 3. Mixed-depth local short (`i/482` shape): root `/Z` (depth 1) and mid `/M/A` (depth 2)
///    joined in leaf C: `/Z` must win everywhere despite `/M/A` sorting earlier.
#[test]
fn pinless_net_joins_isolates_local_names_and_prefers_shallower_local_depth() {
    let root_path = PathBuf::from("/virtual/iso.kicad_sch");
    let l_path = PathBuf::from("/virtual/l.kicad_sch");
    let r_path = PathBuf::from("/virtual/r.kicad_sch");
    let s1_path = PathBuf::from("/virtual/s1.kicad_sch");
    let s2_path = PathBuf::from("/virtual/s2.kicad_sch");
    let s3_path = PathBuf::from("/virtual/s3.kicad_sch");
    let m_path = PathBuf::from("/virtual/m.kicad_sch");
    let c_path = PathBuf::from("/virtual/c.kicad_sch");

    let root_sch = sexpr::parse(r#"(kicad_sch
        (uuid "r-u")
        (wire (pts (xy 0 0) (xy 40 0)) (uuid "w-left"))
        (label "LEFT" (at 10 0 0) (uuid "l-left"))
        (wire (pts (xy 0 10) (xy 40 10)) (uuid "w-right"))
        (label "RIGHT" (at 10 10 0) (uuid "l-right"))
        (wire (pts (xy 0 20) (xy 40 20)) (uuid "w-z"))
        (label "Z" (at 10 20 0) (uuid "l-z"))
        (sheet (at 40 0) (size 10 10) (uuid "sh-l")
            (property "Sheetname" "L")
            (property "Sheetfile" "l.kicad_sch")
            (pin "IN" input (at 40 0 180) (uuid "sp-l"))
        )
        (sheet (at 40 10) (size 10 10) (uuid "sh-r")
            (property "Sheetname" "R")
            (property "Sheetfile" "r.kicad_sch")
            (pin "IN" input (at 40 10 180) (uuid "sp-r"))
        )
        (sheet (at 40 20) (size 10 10) (uuid "sh-m")
            (property "Sheetname" "M")
            (property "Sheetfile" "m.kicad_sch")
            (pin "IN" input (at 40 20 180) (uuid "sp-m"))
        )
        (sheet (at 40 40) (size 10 10) (uuid "sh-s1")
            (property "Sheetname" "S1")
            (property "Sheetfile" "s1.kicad_sch")
        )
        (sheet (at 40 60) (size 10 10) (uuid "sh-s2")
            (property "Sheetname" "S2")
            (property "Sheetfile" "s2.kicad_sch")
        )
        (sheet (at 40 80) (size 10 10) (uuid "sh-s3")
            (property "Sheetname" "S3")
            (property "Sheetfile" "s3.kicad_sch")
        )
    )"#).unwrap();

    let l_sch = sexpr::parse(r#"(kicad_sch
        (uuid "l-u")
        (wire (pts (xy 0 0) (xy 20 0)) (uuid "lw"))
        (hierarchical_label "IN" (at 0 0 0) (uuid "lhl"))
        (global_label "Q" (at 20 0 0) (uuid "lgl"))
    )"#).unwrap();

    let r_sch = sexpr::parse(r#"(kicad_sch
        (uuid "r-u2")
        (wire (pts (xy 0 0) (xy 20 0)) (uuid "rw"))
        (hierarchical_label "IN" (at 0 0 0) (uuid "rhl"))
        (global_label "Z_GLOB" (at 20 0 0) (uuid "rgl"))
    )"#).unwrap();

    let s1_sch = sexpr::parse(r#"(kicad_sch
        (uuid "s1-u")
        (bus (pts (xy 0 0) (xy 30 0)) (uuid "s1b"))
        (label "X[0..1]" (at 0 0 0) (uuid "s1lx"))
        (global_label "A[0..1]" (at 20 0 0) (uuid "s1ga"))
        (wire (pts (xy 0 10) (xy 20 10)) (uuid "s1w0"))
        (label "X0" (at 10 10 0) (uuid "s1lx0"))
    )"#).unwrap();

    let s2_sch = sexpr::parse(r#"(kicad_sch
        (uuid "s2-u")
        (bus (pts (xy 0 0) (xy 30 0)) (uuid "s2b"))
        (label "X[0..1]" (at 0 0 0) (uuid "s2lx"))
        (global_label "W[0..1]" (at 20 0 0) (uuid "s2gw"))
        (wire (pts (xy 0 10) (xy 20 10)) (uuid "s2w0"))
        (label "X0" (at 10 10 0) (uuid "s2lx0"))
    )"#).unwrap();

    let s3_sch = sexpr::parse(r#"(kicad_sch
        (uuid "s3-u")
        (wire (pts (xy 0 0) (xy 20 0)) (uuid "s3w"))
        (global_label "X0" (at 10 0 0) (uuid "s3gx0"))
    )"#).unwrap();

    let m_sch = sexpr::parse(r#"(kicad_sch
        (uuid "m-u")
        (wire (pts (xy 0 0) (xy 40 0)) (uuid "mw1"))
        (hierarchical_label "IN" (at 0 0 0) (uuid "mhl"))
        (wire (pts (xy 0 10) (xy 40 10)) (uuid "mw2"))
        (label "A" (at 10 10 0) (uuid "mla"))
        (sheet (at 40 0) (size 10 20) (uuid "sh-c")
            (property "Sheetname" "C")
            (property "Sheetfile" "c.kicad_sch")
            (pin "P" input (at 40 0 180) (uuid "sp-cp"))
            (pin "R" input (at 40 10 180) (uuid "sp-cr"))
        )
    )"#).unwrap();

    let c_sch = sexpr::parse(r#"(kicad_sch
        (uuid "c-u")
        (wire (pts (xy 0 0) (xy 20 0)) (uuid "cw1"))
        (hierarchical_label "P" (at 0 0 0) (uuid "chl-p"))
        (label "JOIN" (at 20 0 0) (uuid "cl-j1"))
        (wire (pts (xy 0 10) (xy 20 10)) (uuid "cw2"))
        (hierarchical_label "R" (at 0 10 0) (uuid "chl-r"))
        (label "JOIN" (at 20 10 0) (uuid "cl-j2"))
    )"#).unwrap();

    let sheets = vec![
        (root_path.clone(), root_sch),
        (l_path, l_sch),
        (r_path, r_sch),
        (s1_path, s1_sch),
        (s2_path, s2_sch),
        (s3_path, s3_sch),
        (m_path, m_sch),
        (c_path, c_sch),
    ];
    let htree = HierarchyTree::read(&root_path, &mut |p| {
        sheets
            .iter()
            .find(|(f, _)| f == p)
            .map(|(_, s)| s.clone())
            .ok_or_else(|| format!("missing {}", p.display()))
    })
    .unwrap();
    let empty_netlist = sexpr::parse("(export (nets))").unwrap();
    let net_tree = read(&empty_netlist, &htree, &sheets, "iso", &Value::Null).unwrap();

    // 1. L and R stay isolated: LEFT -> Q, RIGHT -> Z_GLOB.
    assert!(!net_tree.contains_key("/LEFT"));
    assert!(!net_tree.contains_key("/RIGHT"));
    assert_eq!(net_tree["Q"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["iso", "iso/L"]);
    assert_eq!(net_tree["Z_GLOB"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["iso", "iso/R"]);

    // 2. S1, S2, S3 stay isolated: A0 on S1, W0 on S2, X0 on S3 only.
    assert_eq!(net_tree["A0"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["iso/S1"]);
    assert_eq!(net_tree["W0"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["iso/S2"]);
    assert_eq!(net_tree["X0"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["iso/S3"]);

    // 3. Mixed-depth local short: /Z (depth 1) beats /M/A (depth 2) everywhere.
    assert!(!net_tree.contains_key("/M/A"), "stale /M/A should be renamed to /Z");
    assert_eq!(net_tree["/Z"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["iso", "iso/M", "iso/M/C"]);
}

/// Set `j` and `k` KiCad 17.4 parity controls:
/// 1. Distinct global bundles (`AA[0..1]` vs `A[0..1]`) joined only via scalar pins compare by
///    leaf name (`A0 < AA0`), not bus text.
/// 2. A local bus member (`/M/B1`, rank 2) beats a shallower local label (`/r1`, rank 3).
/// 3. Same global bus text (`G[0..1]`) on two sibling sheets shares renames (`Q`), while distinct
///    global bus texts with identical leaf spelling (`B1[0..1]` vs `B[10..11]`) stay separate.
/// 4. Cross-sheet global bus bundles bridged by a shared global bus label (`AA[0..1]+a[0..1]` on
///    root, `A[0..1]+a[0..1]` on child) resolve to the canonical bundle (`AA0`, `AA1`).
#[test]
fn pinless_global_bus_bundles_and_local_bus_priority_match_kicad() {
    let root_path = PathBuf::from("/virtual/jk.kicad_sch");
    let m_path = PathBuf::from("/virtual/jk_m.kicad_sch");
    let l_path = PathBuf::from("/virtual/jk_l.kicad_sch");
    let r_path = PathBuf::from("/virtual/jk_r.kicad_sch");

    let root_sch = sexpr::parse(r#"(kicad_sch
        (uuid "jk-r")
        (bus (pts (xy 0 0) (xy 30 0)) (uuid "b-aa"))
        (global_label "AA[0..1]" (at 0 0 0) (uuid "gl-aa"))
        (bus (pts (xy 0 10) (xy 30 10)) (uuid "b-a"))
        (global_label "A[0..1]" (at 0 10 0) (uuid "gl-a"))
        (wire (pts (xy 0 20) (xy 40 20)) (uuid "w-aa0"))
        (label "AA0" (at 10 20 0) (uuid "l-aa0"))
        (wire (pts (xy 0 30) (xy 40 30)) (uuid "w-a0"))
        (label "A0" (at 10 30 0) (uuid "l-a0"))
        (wire (pts (xy 0 40) (xy 40 40)) (uuid "w-r1"))
        (label "r1" (at 10 40 0) (uuid "l-r1"))
        (bus (pts (xy 0 60) (xy 30 60)) (uuid "b-br"))
        (global_label "CC[0..1]" (at 0 60 0) (uuid "gl-cc"))
        (global_label "br[0..1]" (at 20 60 0) (uuid "gl-br"))
        (wire (pts (xy 0 70) (xy 20 70)) (uuid "w-cc0"))
        (label "CC0" (at 10 70 0) (uuid "l-cc0"))
        (sheet (at 40 20) (size 10 30) (uuid "sh-m")
            (property "Sheetname" "M")
            (property "Sheetfile" "jk_m.kicad_sch")
            (pin "P0" input (at 40 20 180) (uuid "sp-m0"))
            (pin "P1" input (at 40 30 180) (uuid "sp-m1"))
            (pin "P2" input (at 40 40 180) (uuid "sp-m2"))
        )
        (sheet (at 40 60) (size 10 10) (uuid "sh-l")
            (property "Sheetname" "L")
            (property "Sheetfile" "jk_l.kicad_sch")
        )
        (sheet (at 40 80) (size 10 10) (uuid "sh-r")
            (property "Sheetname" "R")
            (property "Sheetfile" "jk_r.kicad_sch")
        )
    )"#).unwrap();

    // M joins P0 (AA0) and P1 (A0) via local label J, joins P2 (/r1) with local bus B[0..1]'s B1,
    // and bridges global bus C[0..1] + br[0..1] with root's CC[0..1] + br[0..1].
    let m_sch = sexpr::parse(r#"(kicad_sch
        (uuid "jk-m")
        (wire (pts (xy 0 0) (xy 20 0)) (uuid "mw0"))
        (hierarchical_label "P0" (at 0 0 0) (uuid "mhl0"))
        (label "J" (at 20 0 0) (uuid "mlj0"))
        (wire (pts (xy 0 10) (xy 20 10)) (uuid "mw1"))
        (hierarchical_label "P1" (at 0 10 0) (uuid "mhl1"))
        (label "J" (at 20 10 0) (uuid "mlj1"))
        (bus (pts (xy 0 30) (xy 30 30)) (uuid "mb-b"))
        (label "B[0..1]" (at 0 30 0) (uuid "mlb"))
        (wire (pts (xy 0 40) (xy 20 40)) (uuid "mw2"))
        (hierarchical_label "P2" (at 0 40 0) (uuid "mhl2"))
        (label "B1" (at 20 40 0) (uuid "mlb1"))
        (bus (pts (xy 0 60) (xy 30 60)) (uuid "mb-c"))
        (global_label "C[0..1]" (at 0 60 0) (uuid "mgl-c"))
        (global_label "br[0..1]" (at 20 60 0) (uuid "mgl-br"))
        (wire (pts (xy 0 70) (xy 20 70)) (uuid "mwc0"))
        (label "C0" (at 10 70 0) (uuid "mlc0"))
    )"#).unwrap();

    // L has global G[0..1] (G0 -> Q) and global B1[0..1] (B10 -> Q2).
    let l_sch = sexpr::parse(r#"(kicad_sch
        (uuid "jk-l")
        (bus (pts (xy 0 0) (xy 30 0)) (uuid "lb-g"))
        (global_label "G[0..1]" (at 0 0 0) (uuid "lgl-g"))
        (wire (pts (xy 0 10) (xy 20 10)) (uuid "lw-g0"))
        (label "G0" (at 0 10 0) (uuid "ll-g0"))
        (global_label "Q" (at 20 10 0) (uuid "lgl-q"))
        (bus (pts (xy 0 30) (xy 30 30)) (uuid "lb-b1"))
        (global_label "B1[0..1]" (at 0 30 0) (uuid "lgl-b1"))
        (wire (pts (xy 0 40) (xy 20 40)) (uuid "lw-b10"))
        (label "B10" (at 0 40 0) (uuid "ll-b10"))
        (global_label "Q2" (at 20 40 0) (uuid "lgl-q2"))
    )"#).unwrap();

    // R has identical global G[0..1] (must inherit Q) and distinct global B[10..11] (must stay B10).
    let r_sch = sexpr::parse(r#"(kicad_sch
        (uuid "jk-r2")
        (bus (pts (xy 0 0) (xy 30 0)) (uuid "rb-g"))
        (global_label "G[0..1]" (at 0 0 0) (uuid "rgl-g"))
        (wire (pts (xy 0 10) (xy 20 10)) (uuid "rw-g0"))
        (label "G0" (at 10 10 0) (uuid "rl-g0"))
        (bus (pts (xy 0 30) (xy 30 30)) (uuid "rb-b10"))
        (global_label "B[10..11]" (at 0 30 0) (uuid "rgl-b10"))
        (wire (pts (xy 0 40) (xy 20 40)) (uuid "rw-b10"))
        (label "B10" (at 10 40 0) (uuid "rl-b10"))
    )"#).unwrap();

    let sheets = vec![
        (root_path.clone(), root_sch),
        (m_path, m_sch),
        (l_path, l_sch),
        (r_path, r_sch),
    ];
    let htree = HierarchyTree::read(&root_path, &mut |p| {
        sheets
            .iter()
            .find(|(f, _)| f == p)
            .map(|(_, s)| s.clone())
            .ok_or_else(|| format!("missing {}", p.display()))
    })
    .unwrap();
    let empty_netlist = sexpr::parse("(export (nets))").unwrap();
    let net_tree = read(&empty_netlist, &htree, &sheets, "jk", &Value::Null).unwrap();

    // 1. Distinct global bundles AA[0..1] vs A[0..1]: leaf name A0 beats AA0.
    assert!(!net_tree.contains_key("AA0"), "AA0 should merge into A0");
    assert_eq!(net_tree["A0"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["jk", "jk/M"]);

    // 2. Local bus member /M/B1 beats shallower local label /r1.
    assert!(!net_tree.contains_key("/r1"), "/r1 should merge into /M/B1");
    assert_eq!(net_tree["/M/B1"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["jk", "jk/M"]);

    // 3. Same global bus text G[0..1] shares Q; distinct B1[0..1] vs B[10..11] stay apart.
    assert!(!net_tree.contains_key("G0"), "G0 should rename to Q on both L and R");
    assert_eq!(net_tree["Q"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["jk/L", "jk/R"]);
    assert_eq!(net_tree["Q2"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["jk/L"]);
    assert_eq!(net_tree["B10"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["jk/R"]);

    // 4. Cross-sheet global bundle bridge: CC[0..1]+br[0..1] and C[0..1]+br[0..1] -> CC0 on both.
    assert!(!net_tree.contains_key("C0"), "C0 should resolve to canonical bundle CC0");
    assert_eq!(net_tree["CC0"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["jk", "jk/M"]);
}

/// Set `k`/`m` edge cases:
/// 1. `k/71` / `m/501`: global bus overflow member past a narrower canonical bundle width
///    (`B1[0..2]` + `AB[0..1]`): renaming root's `B12` to `b2` via a sheet pin must NOT rename
///    M's independent `B12`.
/// 2. `m/665`: root global `Q[0..1]` -> sheet pin `P[0..1]` -> M (`P[0..1]` + global `a[0..1]`)
///    -> sibling S (`a[0..1]`) resolves S to `Q0`/`Q1`.
/// 3. Negative control: two children both with hierarchical label `B[0..1]`, one fed
///    by `X[0..1]` and the other by `Y[0..1]`, stay isolated (instance-scoped port keys).
#[test]
fn pinless_global_overflow_stays_per_instance_and_sheet_pin_bridges_global_bundles() {
    let root_path = PathBuf::from("/virtual/km.kicad_sch");
    let m_path = PathBuf::from("/virtual/km_m.kicad_sch");
    let s_path = PathBuf::from("/virtual/km_s.kicad_sch");
    let c1_path = PathBuf::from("/virtual/km_c1.kicad_sch");
    let c2_path = PathBuf::from("/virtual/km_c2.kicad_sch");

    let root_sch = sexpr::parse(r#"(kicad_sch
        (uuid "km-r")
        (bus (pts (xy 0 0) (xy 30 0)) (uuid "rb-b1"))
        (global_label "B1[0..2]" (at 0 0 0) (uuid "rgl-b1"))
        (wire (pts (xy 0 10) (xy 40 10)) (uuid "rw-b12"))
        (label "B12" (at 10 10 0) (uuid "rl-b12"))
        (bus (pts (xy 0 20) (xy 40 20)) (uuid "rb-q"))
        (global_label "Q[0..1]" (at 0 20 0) (uuid "rgl-q"))
        (bus (pts (xy 0 40) (xy 40 40)) (uuid "rb-x"))
        (global_label "X[0..1]" (at 0 40 0) (uuid "rgl-x"))
        (bus (pts (xy 0 60) (xy 40 60)) (uuid "rb-y"))
        (global_label "Y[0..1]" (at 0 60 0) (uuid "rgl-y"))
        (sheet (at 40 10) (size 10 20) (uuid "sh-m")
            (property "Sheetname" "M")
            (property "Sheetfile" "km_m.kicad_sch")
            (pin "P[0..1]" input (at 40 20 180) (uuid "sp-mp"))
        )
        (sheet (at 40 0) (size 10 15) (uuid "sh-s")
            (property "Sheetname" "S")
            (property "Sheetfile" "km_s.kicad_sch")
            (pin "S1" input (at 40 10 180) (uuid "sp-s1"))
        )
        (sheet (at 40 40) (size 10 10) (uuid "sh-c1")
            (property "Sheetname" "C1")
            (property "Sheetfile" "km_c1.kicad_sch")
            (pin "B[0..1]" input (at 40 40 180) (uuid "sp-c1"))
        )
        (sheet (at 40 60) (size 10 10) (uuid "sh-c2")
            (property "Sheetname" "C2")
            (property "Sheetfile" "km_c2.kicad_sch")
            (pin "B[0..1]" input (at 40 60 180) (uuid "sp-c2"))
        )
    )"#).unwrap();

    // M narrows B1[0..2] with AB[0..1], has its own B12 tap, and bridges P[0..1] to global a[0..1].
    let m_sch = sexpr::parse(r#"(kicad_sch
        (uuid "km-m")
        (bus (pts (xy 0 0) (xy 30 0)) (uuid "mb-b1"))
        (global_label "B1[0..2]" (at 0 0 0) (uuid "mgl-b1"))
        (global_label "AB[0..1]" (at 20 0 0) (uuid "mgl-ab"))
        (wire (pts (xy 0 10) (xy 20 10)) (uuid "mw-b12"))
        (label "B12" (at 10 10 0) (uuid "ml-b12"))
        (bus (pts (xy 0 20) (xy 30 20)) (uuid "mb-p"))
        (hierarchical_label "P[0..1]" (at 0 20 0) (uuid "mhl-p"))
        (global_label "a[0..1]" (at 20 20 0) (uuid "mgl-a"))
    )"#).unwrap();

    // S renames root's B12 to b2 via S1, and carries global a[0..1] (must resolve to Q0/Q1).
    let s_sch = sexpr::parse(r#"(kicad_sch
        (uuid "km-s")
        (wire (pts (xy 0 0) (xy 20 0)) (uuid "sw-s1"))
        (hierarchical_label "S1" (at 0 0 0) (uuid "shl-s1"))
        (global_label "b2" (at 20 0 0) (uuid "sgl-b2"))
        (bus (pts (xy 0 20) (xy 30 20)) (uuid "sb-a"))
        (global_label "a[0..1]" (at 0 20 0) (uuid "sgl-a"))
        (wire (pts (xy 0 30) (xy 20 30)) (uuid "sw-a0"))
        (label "a0" (at 10 30 0) (uuid "sl-a0"))
    )"#).unwrap();

    let c1_sch = sexpr::parse(r#"(kicad_sch
        (uuid "km-c1")
        (bus (pts (xy 0 0) (xy 30 0)) (uuid "c1b"))
        (hierarchical_label "B[0..1]" (at 0 0 0) (uuid "c1hl"))
        (wire (pts (xy 0 10) (xy 20 10)) (uuid "c1w0"))
        (label "B0" (at 10 10 0) (uuid "c1l0"))
    )"#).unwrap();

    let c2_sch = sexpr::parse(r#"(kicad_sch
        (uuid "km-c2")
        (bus (pts (xy 0 0) (xy 30 0)) (uuid "c2b"))
        (hierarchical_label "B[0..1]" (at 0 0 0) (uuid "c2hl"))
        (wire (pts (xy 0 10) (xy 20 10)) (uuid "c2w0"))
        (label "B0" (at 10 10 0) (uuid "c2l0"))
    )"#).unwrap();

    let sheets = vec![
        (root_path.clone(), root_sch),
        (m_path, m_sch),
        (s_path, s_sch),
        (c1_path, c1_sch),
        (c2_path, c2_sch),
    ];
    let htree = HierarchyTree::read(&root_path, &mut |p| {
        sheets
            .iter()
            .find(|(f, _)| f == p)
            .map(|(_, s)| s.clone())
            .ok_or_else(|| format!("missing {}", p.display()))
    })
    .unwrap();
    let empty_netlist = sexpr::parse("(export (nets))").unwrap();
    let net_tree = read(&empty_netlist, &htree, &sheets, "km", &Value::Null).unwrap();

    // 1. Root's B12 -> b2 (on km and km/S), while M's independent overflow B12 stays B12.
    assert_eq!(net_tree["b2"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["km", "km/S"]);
    assert_eq!(net_tree["B12"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["km/M"]);

    // 2. m/665: S's a0 resolves to Q0 via root Q[0..1] -> M.P[0..1] -> M.a[0..1] -> S.a[0..1].
    assert!(!net_tree.contains_key("a0"), "a0 should resolve to canonical bundle Q0");
    assert_eq!(net_tree["Q0"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["km", "km/M", "km/S"]);

    // 3. Negative control: C1 (X0) and C2 (Y0) stay isolated despite sharing port name B[0..1].
    assert_eq!(net_tree["X0"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["km", "km/C1"]);
    assert_eq!(net_tree["Y0"].iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["km", "km/C2"]);
}

/// A bus or wire that only pins of sheets are on goes by the strongest label in the sheets below, also when no part
/// is on it: a local label before a hierarchical one, then what comes first in the alphabet. A bus with more in it
/// goes before one of its kind. A label beside the pins is stronger still when it is a local one. The names are
/// those of KiCad 17.4's netlist when each tap has a part.
#[test]
fn a_net_between_sheets_has_the_name_that_kicad_gives_it_without_parts() {
    if !crate::engine::test_by_itself() { return }
    let u = |n: u32| format!("7d000000-0000-4000-8000-{n:012}");
    let small = "(effects (font (size 1.27 1.27)))";
    let line = "(stroke (width 0) (type default))";
    let head = |n: u32| format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) (bus_alias "ALI" (members "SIGA" "SIGB"))"#, u(n));
    let label = |kind: &str, text: &str, x: f64, id: u32| format!(r#"({kind} "{text}" (at {x} 50.8 0) {small} (uuid "{}"))"#, u(id));
    // The names of the sheets, what the line in each is called, the labels beside, those on the line between them,
    // and what the taps are called then.
    type Case<'a> = ([&'a str; 2], [&'a str; 2], [&'a str; 2], &'a [(&'a str, &'a str)], [&'a str; 2]);
    let (local, hier) = ("label", "hierarchical_label");
    let cases: &[Case] = &[
        (["SX", "SY"], ["X{ALI}", "Y{ALI}"], ["", ""], &[], ["/SX/X.SIGA", "/SX/X.SIGB"]),
        (["SZ", "SY"], ["X{ALI}", "Y{ALI}"], ["", ""], &[], ["/SY/Y.SIGA", "/SY/Y.SIGB"]),
        (["SX", "SY"], ["X{ALI}", "Y{ALI}"], ["", ""], &[(local, "Q{ALI}")], ["/Q.SIGA", "/Q.SIGB"]),
        (["SX", "SY"], ["X{ALI}", "Y{ALI}"], ["", "Z{ALI}"], &[], ["/SY/Z.SIGA", "/SY/Z.SIGB"]),
        (["SX", "SY"], ["X{ALI}", "Y{ALI}"], ["", "Z{ALI}"], &[(hier, "Q{ALI}")], ["/SY/Z.SIGA", "/SY/Z.SIGB"]),
        (["SX", "SY"], ["X{ALI}", "Y{ALI}"], ["", "Z{ALI}"], &[(local, "Q{ALI}")], ["/Q.SIGA", "/Q.SIGB"]),
        (["SX", "SY"], ["X", "Y"], ["", ""], &[], ["/SX/X", ""]),
        (["SX", "SY"], ["X", "Y"], ["", "Z"], &[], ["/SY/Z", ""]),
        (["SX", "SY"], ["X", "Y"], ["", "Z"], &[(hier, "Q")], ["/SY/Z", ""]),
        (["SX", "SY"], ["X", "Y"], ["", "Z"], &[(local, "Q")], ["/Q", ""]),
    ];
    for (at, (sheets, pins, beside, between, want)) in cases.iter().enumerate() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let bus = pins[0].contains('{');
        let kind = if bus { "bus" } else { "wire" };
        let across = |from: f64, to: f64, id: u32| format!(r#"({kind} (pts (xy {from} 50.8) (xy {to} 50.8)) {line} (uuid "{}"))"#, u(id));
        let mut root = head(1);
        for (k, (x, px)) in [(25.4, 50.8), (101.6, 101.6)].into_iter().enumerate() {
            let n = k as u32;
            root += &format!(
                r#"(sheet (at {x} 40.64) (size 25.4 20.32) {line} (fill (color 0 0 0 0)) (uuid "{}") (property "Sheetname" "{}" (at {x} 40 0) {small})
                (property "Sheetfile" "{n}.kicad_sch" (at {x} 62 0) {small}) (pin "{}" bidirectional (at {px} 50.8 {}) {small} (uuid "{}"))
                (instances (project "top" (path "/{}" (page "{}")))))"#,
                u(10 + n), sheets[k], pins[k], if k == 0 { 0 } else { 180 }, u(20 + n), u(1), n + 2
            );
            let mut child = head(100 + n * 100) + &across(25.4, 76.2, 102 + n * 100) + &label(hier, pins[k], 25.4, 101 + n * 100);
            if !beside[k].is_empty() {
                child += &label(local, beside[k], 30.48, 103 + n * 100);
            }
            for (j, sig) in ["SIGA", "SIGB"].iter().enumerate().filter(|_| bus) {
                let (x, id) = (40.64 + 12.7 * j as f64, 110 + n * 100 + 10 * j as u32);
                let to = x + 2.54;
                child += &format!(
                    r#"(bus_entry (at {x} 50.8) (size 2.54 2.54) {line} (uuid "{}")) (wire (pts (xy {to:.2} 53.34) (xy {to:.2} 63.5)) {line} (uuid "{}"))
                    (label "{}.{sig}" (at {to:.2} 58.42 90) {small} (uuid "{}"))"#,
                    u(id), u(id + 1), &pins[k][..1], u(id + 2)
                );
            }
            fs::write(dir.join(format!("{k}.kicad_sch")), child + "(embedded_fonts no))").unwrap();
        }
        root += &across(50.8, 101.6, 30);
        for (i, (kind, text)) in between.iter().enumerate() {
            root += &label(kind, text, 60.96 + 7.62 * i as f64, 40 + i as u32);
        }
        let file = dir.join("top.kicad_sch");
        fs::write(&file, root + r#"(sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#).unwrap();
        fs::write(dir.join("top.kicad_pro"), "{}").unwrap();

        let tree = HierarchyTree::from_root(&file).unwrap();
        let listed = Document::open(&file).unwrap().nets_reader().read_tree(&tree, &vec![]).unwrap().unwrap().1.unwrap();
        for (k, n) in [(0, 100), (1, 200)] {
            let mut doc = Document::open(&dir.join(format!("{k}.kicad_sch"))).unwrap();
            doc.show_copy("top", &format!("/{}/{}", u(1), u(10 + k))).unwrap();
            // Taps by their wires and labels. Without a bus, the line itself.
            let taps = if bus { vec![(n + 11, n + 12), (n + 21, n + 22)] } else { vec![(n + 2, n + 1)] };
            for ((wire, name), want) in taps.into_iter().zip(want) {
                let id = doc.find(&u(wire)).unwrap();
                assert_eq!(doc.class_net(id).unwrap().as_deref(), Some(*want), "case {at}, sheet {k}");
                let on: Vec<_> = listed.iter().filter(|(_, on)| on.iter().any(|s| s.things.iter().any(|t| t.uuid == u(name)))).map(|n| n.0.as_str()).collect();
                assert_eq!(on, [*want], "case {at}, sheet {k} in the list");
            }
        }
        if !bus {
            let mut doc = Document::open(&file).unwrap();
            let id = doc.find(&u(30)).unwrap();
            assert_eq!(doc.class_net(id).unwrap().as_deref(), Some(want[0]), "case {at}, between them");
        }
    }
}

/// Buses that are drawn alike on two sheets of one name are two: KiCad numbers the second. Each stands out by itself,
/// and goes by the name that it has in the list.
#[test]
fn buses_drawn_alike_stand_out_one_at_a_time() {
    if !crate::engine::test_by_itself() { return }
    let u = |n: u32| format!("7e000000-0000-4000-8000-{n:012}");
    let small = "(effects (font (size 1.27 1.27)))";
    let line = "(stroke (width 0) (type default))";
    let head = |n: u32| format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols)"#, u(n));
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().canonicalize().unwrap();
    let mut child = head(2);
    for (key, label, y, id) in [("bus", "D[0..1]", 10, 100), ("wire", "L", 20, 110), ("bus", "USB{DP DM}", 30, 120), ("bus", "USB_1{DP DM}", 40, 130)] {
        child += &format!(r#"({key} (pts (xy 0 {y}) (xy 20.32 {y})) {line} (uuid "{}"))"#, u(id));
        child += &format!(r#"(label "{label}" (at 10.16 {y} 0) {small} (uuid "{}"))"#, u(id + 1));
    }
    fs::write(dir.join("c.kicad_sch"), child + "(embedded_fonts no))").unwrap();
    let mut root = head(1);
    for n in [10, 11] {
        let x = 25.4 + 50.8 * (n - 10) as f64;
        root += &format!(
            r#"(sheet (at {x} 40.64) (size 25.4 20.32) {line} (fill (color 0 0 0 0)) (uuid "{}") (property "Sheetname" "S" (at {x} 40 0) {small})
            (property "Sheetfile" "c.kicad_sch" (at {x} 62 0) {small}) (instances (project "top" (path "/{}" (page "{n}")))))"#,
            u(n), u(1)
        );
    }
    let file = dir.join("top.kicad_sch");
    fs::write(&file, root + r#"(sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#).unwrap();
    fs::write(dir.join("top.kicad_pro"), "{}").unwrap();

    let tree = HierarchyTree::from_root(&file).unwrap();
    let listed = Document::open(&file).unwrap().nets_reader().read_tree(&tree, &vec![]).unwrap().unwrap().1.unwrap();
    let mut doc = Document::open(&dir.join("c.kicad_sch")).unwrap();
    let mut names = vec![];
    let mut keys: Vec<String> = vec![];
    for n in [10, 11] {
        doc.show_copy("top", &format!("/{}/{}", u(1), u(n))).unwrap();
        for id in [100, 120, 130] {
            let own = [id, id + 1].map(|n| doc.find(&u(n)).unwrap());
            let Some(SchHighlightTarget::Bus { key, display, members }) = doc.sch_highlight_target(own[0]).unwrap() else { panic!("no bus") };
            assert_eq!(doc.sch_highlight_target(own[1]).unwrap().map(|t| matches!(t, SchHighlightTarget::Bus { key: k, .. } if k == key)), Some(true));
            for name in [&key, &display] {
                assert_eq!(doc.net_items(name).unwrap().into_iter().collect::<HashSet<_>>(), HashSet::from(own), "{name}");
            }
            let on = &listed[&display];
            assert_eq!(on.len(), 1, "{display} is on one sheet");
            assert!(on[0].copy.ends_with(&u(n)) && on[0].things.iter().any(|t| t.uuid == u(id + 1)), "{display}");
            // A group has its number before the brace, and one that is taken is passed over.
            let of = |name: String| if let Some(group) = name.strip_suffix("{DP DM}") { ["DP", "DM"].map(|m| format!("{group}.{m}")) } else { ["0", "1"].map(|m| format!("/S/D{m}{}", if n == 11 { "_1" } else { "" })) };
            assert_eq!(members, of(display.clone()));
            names.push(display);
            keys.push(key);
        }
        let wire = doc.find(&u(110)).unwrap();
        names.push(doc.class_net(wire).unwrap().unwrap());
        // What stands out on the other sheet does not here.
        if n == 11 {
            for key in &keys[..3] {
                assert_eq!(doc.net_items(key).unwrap(), [0u64; 0], "{key}");
            }
        }
    }
    assert_eq!(names, ["/S/D[0..1]", "/S/USB{DP DM}", "/S/USB_1{DP DM}", "/S/L", "/S/D[0..1]_1", "/S/USB_2{DP DM}", "/S/USB_1_1{DP DM}", "/S/L_1"]);
}
