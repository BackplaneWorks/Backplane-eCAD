// Test-only reader of OpenCASCADE's own text: `triangles FILE DEFLECTION` measures each solid by its triangles.
// `verify.cpp` integrates over the surfaces, which says nothing for a face whose outline does not close
// (some stock models leave a short edge out) and follows every error of an edge's picture on its face.
// A line of each solid: volume, area, how far an edge's picture on a face lies from where it should be, box, faces
// without triangles. An edge can lie off its face in the model itself, so only what is farther than that counts.
// `triangles --faces FILE DEFLECTION...` counts the faces that cannot be filled: at every one of these deflections the
// triangles cover a tenth more or less than the integral over the face says.
// Faces less than a micrometre wide are left out: no triangle of those can be right, and which fail is chance.
#include <BRepAdaptor_Curve.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepTools.hxx>
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <BRepGProp.hxx>
#include <Bnd_Box.hxx>
#include <GProp_GProps.hxx>
#include <GeomAPI_ProjectPointOnSurf.hxx>
#include <Poly_Triangulation.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <algorithm>
#include <iomanip>
#include <iostream>
#include <string>
#include <vector>

static double covered(const TopoDS_Face &face) {
    TopLoc_Location place;
    const auto net = BRep_Tool::Triangulation(face, place);
    double area = 0;
    for (int i = 1; !net.IsNull() && i <= net->NbTriangles(); ++i) {
        int a, b, c;
        net->Triangle(i).Get(a, b, c);
        area += gp_Vec(net->Node(a), net->Node(b)).Crossed(gp_Vec(net->Node(a), net->Node(c))).Magnitude() / 2;
    }
    return area;
}

static int unfilled(int argc, char **argv) {
    TopoDS_Shape shape;
    if (argc < 4 || !BRepTools::Read(shape, argv[2], BRep_Builder())) return 1;
    std::vector<TopoDS_Face> faces;
    std::vector<double> areas;
    for (TopExp_Explorer f(shape, TopAbs_FACE); f.More(); f.Next()) {
        const auto face = TopoDS::Face(f.Current());
        GProp_GProps mass, rim;
        BRepGProp::SurfaceProperties(face, mass, 1e-4);
        BRepGProp::LinearProperties(face, rim);
        const double area = std::abs(mass.Mass());
        if (area < rim.Mass() / 2 * 1e-3) continue;
        faces.push_back(face);
        areas.push_back(area);
    }
    std::vector<int> failed(faces.size());
    for (int n = 3; n < argc; ++n) {
        BRepTools::Clean(shape);
        BRepMesh_IncrementalMesh(shape, std::stod(argv[n]), false, 0.35, false);
        for (size_t i = 0; i < faces.size(); ++i) {
            const double is = covered(faces[i]);
            failed[i] += std::abs(is - areas[i]) > 0.1 * std::max(is, areas[i]) + 2e-3;
        }
    }
    std::cout << "UNFILLED " << std::count(failed.begin(), failed.end(), argc - 3) << " of " << faces.size();
    for (size_t i = 0; i < faces.size(); ++i)
        if (failed[i] == argc - 3) std::cout << ' ' << i;
    std::cout << '\n';
    return 0;
}

int main(int argc, char **argv) {
    if (argc > 1 && std::string(argv[1]) == "--faces") return unfilled(argc, argv);
    if (argc != 3) return 2;
    TopoDS_Shape shape;
    if (!BRepTools::Read(shape, argv[1], BRep_Builder())) return 1;
    std::cout << std::setprecision(15);
    for (TopExp_Explorer it(shape, TopAbs_SOLID); it.More(); it.Next()) {
        const auto solid = it.Current();
        BRepMesh_IncrementalMesh(solid, std::stod(argv[2]), false, 0.1, true);
        double volume = 0, area = 0, gap = 0;
        unsigned bare = 0;
        Bnd_Box box;
        gp_Pnt from;
        bool begun = false;
        for (TopExp_Explorer f(solid, TopAbs_FACE); f.More(); f.Next()) {
            const auto face = TopoDS::Face(f.Current());
            TopLoc_Location place;
            const auto net = BRep_Tool::Triangulation(face, place);
            if (net.IsNull() || net->NbTriangles() == 0) {
                ++bare;
                continue;
            }
            const double way = face.Orientation() == TopAbs_REVERSED ? -1 : 1;
            for (int i = 1; i <= net->NbTriangles(); ++i) {
                int a, b, c;
                net->Triangle(i).Get(a, b, c);
                const auto p = net->Node(a).Transformed(place), q = net->Node(b).Transformed(place), r = net->Node(c).Transformed(place);
                if (!begun) from = p, begun = true;
                volume += way * gp_Vec(from, p).Dot(gp_Vec(from, q).Crossed(gp_Vec(from, r))) / 6;
                area += gp_Vec(p, q).Crossed(gp_Vec(p, r)).Magnitude() / 2;
                box.Add(p), box.Add(q), box.Add(r);
            }
            const BRepAdaptor_Surface surface(face);
            for (TopExp_Explorer e(face, TopAbs_EDGE); e.More(); e.Next()) {
                const auto edge = TopoDS::Edge(e.Current());
                if (BRep_Tool::Degenerated(edge)) continue;
                double first, last;
                const auto picture = BRep_Tool::CurveOnSurface(edge, face, first, last);
                if (picture.IsNull()) continue;
                const BRepAdaptor_Curve curve(edge);
                for (int i = 0; i <= 40; ++i) {
                    const double t = first + (last - first) * i / 40;
                    const auto at = picture->Value(t);
                    const auto p = curve.Value(t);
                    double off = surface.Value(at.X(), at.Y()).Distance(p);
                    if (off <= gap) continue;
                    // Only a wide gap is worth the search for the nearest point of the surface.
                    if (off > 1e-3) {
                        const GeomAPI_ProjectPointOnSurf nearest(p, BRep_Tool::Surface(face));
                        if (nearest.NbPoints()) off -= nearest.LowerDistance();
                    }
                    gap = std::max(gap, off);
                }
            }
        }
        std::cout << "TRIANGLES " << volume << ' ' << area << ' ' << gap;
        double v[6] = {};
        if (begun) box.Get(v[0], v[1], v[2], v[3], v[4], v[5]);
        for (auto x : v) std::cout << ' ' << x;
        std::cout << ' ' << bare << '\n';
    }
    return 0;
}
