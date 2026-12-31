"""Exercise the same JSON wizard interface as third-party plugins."""
import json
import sys


def item(kind, **fields):
    return {"@type": "type.googleapis.com/kiapi.board.types." + kind, **fields}


def point(x, y):
    return {"x_nm": str(round(x * 1e6)), "y_nm": str(round(y * 1e6))}


def polygon(x, y):
    return {"polygons": [{"outline": {"closed": True, "nodes": [
        {"point": point(x + dx, y + dy)}
        for dx, dy in [(0, 0), (1, 0), (1, 1), (0, 1)]
    ]}}]}


def graphic(**shape):
    return item("BoardGraphicShape", layer="BL_F_SilkS", shape={
        "attributes": {"stroke": {"width": {"value_nm": "100000"}}}, **shape
    })


def generate():
    front = {"layer": "BL_F_Cu", "shape": "PSS_CIRCLE", "size": point(2, 2)}
    back = {"layer": "BL_B_Cu", "shape": "PSS_CUSTOM", "size": point(1, 1),
            "custom_anchor_shape": "PSS_RECTANGLE",
            "custom_shapes": [graphic(polygon=polygon(-0.2, -0.5))]}
    stack = {"type": "PST_CUSTOM", "layers": ["BL_F_Cu", "BL_B_Cu"],
             "copper_layers": [front, back], "drill": {"diameter": point(0.5, 0.5)}}
    items = [
        item("Pad", type="PT_PTH", number="1", position=point(0, 0), pad_stack=stack),
        graphic(arc={"start": point(2, 0), "mid": point(3, 1), "end": point(4, 0)}),
        graphic(circle={"center": point(-3, 0), "radius_point": point(-2, 0)}),
        graphic(polygon=polygon(-3, 2)),
        item("BoardText", layer="BL_F_Fab", text={"text": "Fixture", "position": point(0, 3),
             "attributes": {"size": point(1, 1), "angle": {"value_degrees": 45}}}),
        item("Zone", type="ZT_RULE_AREA", name="No tracks", layers=["BL_F_Cu"],
             outline=polygon(4, 4), rule_area_settings={"keepout_tracks": True, "keepout_vias": True}),
        item("Footprint3DModel", filename="fixture.step", visible=True, opacity=0.75,
             scale={"x_nm": 1, "y_nm": 2, "z_nm": 1},
             offset={"x_nm": 0.25, "y_nm": 0.5}, rotation={"z_nm": 90}),
    ]
    return item("FootprintInstance", layer="BL_F_Cu",
                definition={"id": {"entry_name": "Geometry"}, "items": items})


if "--get-info" in sys.argv:
    print(json.dumps({"meta": {"identifier": "org.example.geometry.generate",
                               "name": "Geometry", "types_generated": ["WCT_FOOTPRINT"]}}))
elif "--generate" in sys.argv:
    print(json.dumps({"status": "WGS_OK", "content": generate()}))
else:
    sys.exit("Expected --get-info or --generate")
