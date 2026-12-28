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
        let sheets = tree.unique_files().into_iter().map(|f| (f.clone(), sexpr::parse(&fs::read_to_string(f).unwrap()).unwrap())).collect();
        let read = start.elapsed();
        let nets = doc.net_tree(&tree, sheets).unwrap();
        eprintln!("{name}: {} nets, {read:?} to read, {:?} in all", nets.len(), start.elapsed());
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
