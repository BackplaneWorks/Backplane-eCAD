# Routing preview

Call `pcbnew.router.dispatch(input: str) -> str` with JSON. The caller owns
board snapshotting, rule resolution, collision capsules and application of
edits. Coordinates and widths are integer nm. Masks have one bit per copper
layer. Net 0 never joins. Use positive net IDs for routed connections.

```json
{"op":"SketchRoute","world":[],"connections":[{"start":{"x":0,"y":0},"finish":{"x":2000000,"y":500000},"trace":{"net":1,"width":150000,"layers":1,"clearance":150000},"offset":{"x":0,"y":0}}]}
```

Segments have a, b (points) and trace. Zero length represents a disk.
World and path are segment arrays. Clearance uses the larger trace rule.

| op | Additional inputs | Result |
| --- | --- | --- |
| highlight | path | colliding world indices |
| SketchRoute | connections, optional guide of intermediate points | placed segments and failed connection indices |
| shove | path | replacement world including path or null |
| optimize-tracks | path | simplified path or null |
| diff-pair | path, dx, dy, net, gap | positive and translated negative traces or null |
| meander | path, count and one of extra, target_nm or reference | tuned path or null |

### SketchRoute guides

Supply a start, finish, trace and offset for each connection. Results follow
input order even when the physical order of the lanes differs. The guide is
an array of points in nm. With no guide each connection runs between its
terminals. A single point acts as a shared intermediate anchor.

For a multi-point guide, set every offset to `{"x":0,"y":0}` for automatic
lane assignment. The pitch is the largest sum of width and clearance among
the connections. Blood samples the stroke along its length, trims tight
hairpins, and simplifies it within the larger of 0.3 mm and one pitch. It
snaps turns to 45° increments and ranks lanes by the angles at both ends.
A connection traverses the guide backwards when that gives a shorter pair
of terminal approaches. Each bend uses the adjoining segment normals to
keep the lanes separated. A nonzero offset on any connection selects
explicit translations for the whole bundle.

With automatic lanes on a shared copper layer, the router first tries a
detour wide enough for the bundle. It ignores member nets during this
search, then checks each lane against the full world and already placed
lanes. If the shared search fails, each lane follows the snapped guide.
The walk uses A* over capsule corners with 45° elbows. The defaults are
a 2 mm margin and 256 expansions per leg. KiCad's weighted grid search
can select a different detour. For two-via fallback supply `alternate`,
`via_width` and `via_layers` covering the whole span.

### Shove and tuning

Shove reroutes movable blockers between fixed endpoints. Split paths at
fixed junctions and rule changes before optimization.

For length tuning, use a connected path with a uniform trace. The tuner
tries each straight span, including diagonal and oblique spans. It keeps
the endpoints and inserts `count` rectangular lobes on one side. An explicit
`extra` must match the measured length increase in rounded nm. With
`target_nm` or a reference path plus signed `skew_nm`, the tolerance is
1 nm. A request that cannot fit returns null.

For a rounded pair, supply `radius_nm`, `side` (1 or -1), `net` and `gap`.
Set `match_skew` to tune positive length minus negative length to
`skew_nm`. The tuner adjusts a straight section while preserving the arcs.
The pair probe accepts `rotated` to exercise two diagonal legs with a bend.

### Tuning patterns

`tuning_pattern.blood` works out the length-tuning patterns that KiCad saves
(`generated`, type `tuning_pattern`). The library call `tuning.update` takes
the pattern as text and returns the tracks to write and to delete, the pattern
with its new members, the length without and with meanders, the target, the
rule it came from and the status. Nothing is written.

- With `track`, a new pattern starts on that track at `origin` and ends where
  its line passes nearest to `end`. With both in the same place only `was`
  comes back: the length of the way as it is tuned.
- With `away`, the meanders go and the line they were made from comes back.
- `why` says in words why there is nothing to do.

For board selections, `optimize_selection` follows UUIDs through same-width
chains until a branch or terminal. As in KiCad, a chain also ends at a locked
track and where the mask layer or margin of straight tracks changes. The
passes are those of `PNS::OPTIMIZER` in its order: merge full, merge obtuse,
merge collinear, pad exits, short fanouts. New tracks keep the mask layer and
margin (`exposed` and `mask_margin` in `Trace`), keep the clearance to the new
tracks of lines optimized before them, and are left out where a track of the
net already lies. Use `selection_delta` with fresh IDs
and the same board revision. Review the staged result with
`commit_checked_route`, including its list of unchecked rules. Stateless
previews alone do not verify the complete board or commit changes.

## Verification

From the workspace root, run `blood test pkg/pcbnew/src/router*tests.blood`
and `blood check pkg/pcbnew pkg/router_probe`. With Blood on PATH and
`KICAD_CLI` set to the fork, run
`python3 pkg/pcbnew/router_oracle.py BOARD.kicad_pcb ...`. The driver
requires tab-indented straight tracks with UUIDs and uniform clearance.
Standalone boards without a project use KiCad's default 0.2 mm clearance.
The comparison uses `--all-track-errors` to include multiple violations
on one track. It compares unordered UUID pairs for clearance and shorts,
applying the default 500 nm DRC epsilon and explicit P/N and +/- narrow
pair gaps. Custom clearance rules and exclusions are unsupported. A board
with no eligible pairs fails the check. A report at the CLI limit emits
a warning and still requires exact equality to pass.

At `d5bad8c`, all 78 router tests passed on VM and native (five native
results cached). With the updated driver, KiCad 10.99.0-bp.17.4 and Blood
agreed on 218 violating pairs across 11,510 candidates on 15 uncapped
boards. The set included FCC, FM1, QPP, issue23868, issue8909, issue24835,
issue24951, stacked_pad_clearance/bb-ch340t, teardrop_qfn_thermal_pad_zone
and six odbpp fixtures (layer_name_collisions, net_name_collision,
pad_backdrill, pad_roles, reverse_backdrill and slot_machining).

Four further boards reached the board-wide clearance limit of 499.
Issue22475 and issue22826 matched the emitted track pairs. Blood found
all 52 reported pairs on stickhub-extra-via and all 324 on issue832, plus
105 and 606 additional pairs respectively. These two comparisons fail.
The capped reports cannot establish the status of the additional pairs.
These checks cover straight-track collisions only.

### Independent geometry check

For a second comparison on Linux, compile the test helper against the
fork's KiMath sources. From the workspace root with wxWidgets installed,
set `KICAD_CLI` as above and pass one or more board paths as arguments.

```sh
ref=.ref/Backplane_KiCad
out=$(mktemp -d)
touch "$out/config.h"
g++ -std=c++20 -O2 -ffunction-sections -fdata-sections -Wl,--gc-sections \
    $(wx-config --cxxflags) -I"$out" -I"$ref/libs/kimath/include" -I"$ref/include" \
    pkg/router_probe/segment_oracle.cpp "$ref/libs/kimath/src/geometry/seg.cpp" \
    "$ref/libs/kimath/src/math/util.cpp" $(wx-config --libs base) -o "$out/seg-oracle"
KIMATH_ORACLE="$out/seg-oracle" python3 pkg/pcbnew/router_oracle.py "$@"
```

The `libs/kimath` Git tree at reference commit `b4f63751` matches the
17.4 runtime's recorded source commit `aa7c2c72` (tree `d23c2190`).
Using the same clearance inputs, KiMath and Blood agreed on all 17,193
candidates across the 19 boards above, including all 1,320 hits. This
confirms the geometry of the 711 additional hits independently of report
limits. The helper does not evaluate design rules. The two strict CLI
comparisons still return failure even when every geometry check agrees.

## Atomic IPC previews

`route.batch` accepts SketchRoute arguments and returns all new segments
or null. Blood callers may retain `index(world)` for an unchanged snapshot,
query `collisions(tree, world, segment)`, and call
`batch(tree, world, connections, guide, margin, budget, progress)`.
Progress receives completed and total counts. Return false to cancel.
Failure and cancellation leave the original snapshot intact. Never reuse
an index after changing the world or its ordering.

`route.additions` accepts path, ids (one fresh lowercase UUID per item),
names (net and name), layers (mask and name in stack order) and drill in
nm. It returns id and sexpr for each addition or null on invalid input.
The caller must check that IDs are fresh against the snapshot and pass
all edits through kicad_doc.raw and a single revision-checked atomic
transaction. Only straight segments and through vias are supported.
No file is written. Actual KiCad reopen and commit parity remains untested.

After adding the index, atomic batch and record preparation, the shared
workspace passed targeted blood check and 9/9 router tests on each of
the VM and native engines. Lint advises that Segment copies 72 bytes.

## IPC v2 job adapter

For docs/IPC_10X.md §2.4, call
`pcbnew.router.run_job(job_id, rpc, input, emit)` with a caller-assigned
u64 job ID and a short or fully qualified kiapi.backplane.v2 RPC name.
The payload matches the preview JSON above. The RPC overrides any op
field. RunInteractiveRoute takes mode walk (connections), shove (path),
or highlight (path). RunSketchRoute routes a batch atomically.
RunDiffPairRoute, RunOptimizeTracks and RunLengthTune consume a path.
Supply the resolved paths, obstacles and applicable rule values upstream.
The optional JSON result is tentative. None means rejected or cancelled.

The callback receives job_id, percent, stage, routed_count and
remaining_count. Return false to discard the job. Counts refer to lanes
in a batch and to one operation for single previews. The callback runs
synchronously. The IPC layer owns scheduling, framing, and terminal status.

Use connection(line, layer_mask, rules) with a ratsnest line and resolved
netclass to initialize a lane. Use obstacles(pads, tracks, vias, gaps,
fallback) to convert ratsnest inputs with per-net clearances. Circular
pad approximations and the absence of zone polygons require final DRC.

Shared workspace verification reached 13/13 VM and 13/13 native router
tests with targeted blood check. No transport registration is implied.

## Co-editing and operation deltas

Use `pcbnew.router.plan_delta(actor_id, base_seq, input, registry)`
on a trusted board snapshot. It returns a shared
`pcbnew.coedit.OperationDelta` for route.batch, shove, diff-pair,
optimize-tracks or meander. Provide fresh ids for the added segments in
preview order, world_ids parallel to world for shove and item holds, and
replace_ids parallel to path for optimization and tuning. The adapter
must derive source geometry and UUIDs from the same snapshot and preserve
all locked or metadata-bearing items outside the replacement scope.

A foreign region becomes a conservative enclosing capsule on its layers.
An item hold makes its obstacle fixed even for same-net extensions. Soft
regions block by default. Set allow_soft only for explicitly advisory
boundaries. Preview calls can pass guards with actor_id, area (min_x,
min_y, max_x, max_y), layers, soft and optional item_id. Only a trusted
human adapter can supply human_input for an empty actor. Never apply a
preview world as a board replacement.

Call `commit_route(mut doc, prior, delta, now_ms)` under the document
writer lock. Mirror active hard holds in the document lease book.
The document checks UUIDs and per-item regions again via atomic_at.
The prior list is the trusted ordered delta journal since base_seq.
Leave it empty to reject all stale previews. Overlapping dirty boxes,
missing history and undo events require replanning. On success forward
dirty_bbox, touched_nets and touched_uuids to incremental consumers.

Run `blood run router_probe.board.main -- PATH_TO_FCC_BOARD` for the
in-memory three-actor probe on usb-test-board. Three original
straight segments receive fresh UUIDs with unchanged copper geometry.
The probe parses the merged result with kicad_doc, undoes independent
actors out of order, and requires byte-exact restoration. It writes no
board. It does not test CLI reopening, zone refill or merged DRC.

Targeted check, 17/17 VM tests, 17/17 native tests and the FCC probe
passed. The tests simulate interleaved edits from one common snapshot.

## C ABI previews

Call `kb_engine_dispatch` with any of the five job names above, optionally
prefixed by `kiapi.backplane.v2.`. Pass a JSON payload without an op field.
An outer RPC always takes precedence. Use `route.dispatch` for legacy
requests that specify op in the payload. The explicit aliases are
`route.batch`, `route.additions`, `route.highlight`, `route.shove`,
`route.optimize-tracks`, `route.diff-pair`, `route.meander` and
`route.SketchRoute`.

An undersized output buffer yields KB_E_SMALL and the required byte
count. Repeat with that capacity and read exactly the returned number
of bytes. A rejected preview returns JSON null. Unknown operations
return KB_E_NOT_FOUND and malformed routing JSON returns KB_E_PARSE.
This synchronous preview does not stream progress or change a document.

An external caller verified sizing and geometry for all five qualified
job names against the compiled shared library. The combined FFI and
routing suites passed 20/20 VM and 20/20 native tests.

## Document-backed optimization

Use a dedicated empty transaction from kb_tx_begin. Pass its tx ID, the
base_seq it was opened on, and the two UUIDs keep and remove to
`kb_doc_engine_dispatch` with `route.optimize.preview`. Inspect the
replacement, actor_id, touched_uuids, dirty_bbox, layer and net. Call
`route.optimize.commit` with the same request to apply the change.
Both operations derive the geometry from the current document. Only a
successful commit consumes the transaction. Buffer sizing is read-only.

This path only joins two plain straight tracks of equal width, layer
and net meeting end to end on the same line. It retains the first UUID.
Locked, decorated, overlapping and zero-length tracks are rejected.
The caller chooses the two UUIDs and must exclude branches, group
references and other dependencies on the removed UUID. The live lease
check covers both items and conservatively checks all layers at the
dirty bounds. A changed revision requires a fresh transaction.

Run `python3 pkg/kicad_ffi/router_abi_test.py LIBRARY BOARD...` against
a compiled shared library. QPP, FCC and FM1 passed preview, holds on
each UUID, geometry and style comparison, transaction consumption,
stale rejection, byte-exact undo and closed-handle rejection. This
test operates in memory. The CLI has not reopened the merged result.
The combined router and engine suite passed 23/23 VM and native tests.

## Shoving two lanes on a board

Use `pcbnew.router.snapshot_preview(mut snapshot, false, input)` or
`route.board_hits` with the following board query. The caller supplies
the planned geometry of each lane in nanometres.

```json
{
  "shove": true,
  "net": "D+",
  "mate_net": "D-",
  "mate_gap": 200000,
  "copper": 150000,
  "edge": 250000,
  "hole": 200000,
  "path": [
    {"a":{"x":3000000,"y":5000000},"b":{"x":7000000,"y":5000000},"trace":{"net":0,"width":250000,"layers":1}}
  ],
  "mate_path": [
    {"a":{"x":3000000,"y":5450000},"b":{"x":7000000,"y":5450000},"trace":{"net":0,"width":250000,"layers":1}}
  ]
}
```

Each lane must be continuous. Both net names must resolve to distinct
board nets. The planner replaces numeric trace net IDs, protects both
nets from displacement and tests all overlapping-layer leg pairs.
`mate_gap` sets a minimum edge gap in addition to trace clearances.
Supply `project` and `rules` strings to evaluate configured constraints.
The planner checks spacing in both directions and propagates obstacle
moves against both fixed paths together. The lanes can have different
segment counts. This operation accepts straight legs and through vias.
The caller chooses the lane shapes and handles skew and arc generation.

The returned `BoardShove.path` concatenates the first lane and its mate
in input order. Split at the original first lane length. To commit, supply
`ids_required` fresh UUIDs in `ids` on the original query and call
`plan_board_shove` on the same revision. Use `commit_checked_refill` when
copper pours may change. Use `commit_checked_route` to keep the saved
fills. A single undo restores both lanes, displaced obstacles and any
changed fills.
For more paths, list them in `mates`, next to `path` or to a pair:

```json
"mates": [
  {"net":"CLK","path":[…]},
  {"net":"GND","gap":100000,"path":[…]}
]
```

Up to 256 are accepted. Each path has its own shape and end. All of them
are checked against each other and stay fixed while the obstacles move
once around the whole group. If any path is blocked, nothing moves. `gap`
is the least distance from that path to every other one. Paths of one net
may touch unless a physical clearance rule separates them. Drills keep
the hole-to-hole distance within and across paths. `BoardShove.path` lists `path`, `mate_path`, then the `mates`
in order.

Tracks that are being dragged are still on the board in their old place.
List their UUIDs in `moving` and that copper is no obstacle, for tracks
and vias in a preview (`route.board_hits` with `shove`). The caller has
to take them away in the same transaction. `plan_board_shove` does that
itself: they are deletes in its delta, under the same leases. It refuses
a locked item, one of a locked group and a UUID that is not on the board
once. The pieces of a pushed track take its place in its group, in the same
step, and a group with nothing left goes.

### Curved shove previews

With `"shove":true,"curves":true`, `route.board_hits` may change the
radius of a rounded corner between two straight tracks of the same
width and net. The outer endpoints stay fixed. The search samples
midpoint changes up to 2 mm within the requested margin and checks
the arc with inner and outer line segments. If no radius has room, the
arc is replaced by straight tracks: its UUID is then in `replaced` and
the new tracks are in `displaced`. This also stops at the margin. Locked corners,
branches at the arc and unsupported shapes can prevent the shove.

Apply each `reshaped` entry in place by UUID, in the same transaction
as the other changes. Coordinates `a` and `b` are in nm. A non-null
`mid` denotes an arc. These items do not consume new IDs or appear in
`replaced` or `displaced`. Callers that cannot apply those edits must
omit `curves`. With `curves` enabled, `plan_board_shove` includes
the arc and both adjoining tracks in the same undo step as the new path.
It checks leases across both old and new copper. `curves` is not
combined with `moving`.

Where this search finds no room for a pair (`mate_path`), the preview tries
once more with KiCad's own shove, the one that drags use: each half on one
layer, with a via of the asked `via_kind` at its end or none, and no `mates`, `moving` or
`keepouts`. The halves stay as they were sent. In the reply an arc that was
cut is in `reshaped`, shorter and with its UUID; one that is gone is in
`replaced`. It refuses where two old arcs could be the one that was cut, or
where the old via nearest to a new place is not the one that went there, and
as soon as a half touches something fixed or has to give way.
`plan_board_shove` does not do this and refuses. KiCad's StickHub
is the case it was made for: `/U5D` on F.Cu pushes a +5V track with rounded
corners, and all 6 new pieces are the same as in the editor to the nanometre.

The `router_probe.shove.main pair` fixture exercises a two-sided via move
and checks byte-exact undo before emitting the routed board.

### Comparison with the running editor

`pkg/router_probe/live_drag.py` starts a separate pcbnew on a virtual
screen, drags tracks with mouse and keys, saves, and compares the saved
board with ours. Against KiCad 10.99.0-bp.17.4:

| Drags | Same to the nanometer | The others |
|---|---|---|
| On the grid | 349 of 350 | A track dragged along itself: KiCad joins two pieces of one line, the copper is the same |
| Off the grid, odd angles | 296 of 304 | In 6 KiCad snaps the cursor to the axes through the start of the drag, before the router sees it. In 2 one corner is 1 nm away |
| Other copper in the way | 140 of 140 | |
| Right onto vias, tracks and pads | 699 of 700 | Joins two pieces of one line |
| Onto two to four of them close together, of several nets | 420 of 420 | |
| Right onto arcs | 292 of 350 | In 56 the cursor had no clear place. KiCad then halves the way back to the last place that worked, so where it ends depends on how the mouse moved. With the same movement ours gives the same line, within 10 nm. 2 are the same line for a place that KiCad's halving reaches and the tried movements do not |
| Right onto rule areas | 348 of 350 | KiCad cuts a rule area into triangles. When the track meets two of them at the same distance, the one with the lower memory address goes first. The same two drags copied across one board came out as ours in 63 of 70 and 39 of 46 copies, the other way in the rest |
| Right onto drawn lines, arcs, circles, boxes and polygons on Edge.Cuts, Margin and F.Cu, hollow and filled, 0 to 0.3 mm wide | 418 of 420 (301 before), 22 of them within 10 nm and only with the same movement of the mouse | 2 are the same line cut in other pieces |
| Three of these again with the drawn line or shape in 70 places close by | 210 of 210, 70 of them only with the same movement of the mouse | |
| Tracks with rounded corners of their own | 435 of 435, 225 of them right onto other copper | Counted the same: an arc that KiCad cuts in pieces |
| Drawn across their own rounded corner by the way around, about 1 drag in 3000 | 35 of 35, each done twice in KiCad | In 2 KiCad did it differently the second time, ours is one of the two |
| Vias, branches, arcs, other widths | 11 of 13 | A branch in the middle of the segment, deliberate |
| Loose ends of single shapes | 7 of 7 | |

In a walk KiCad measures from the nearest point on whole nanometres and allows
a drawn line 1 nm. A slanted way right along its hull is therefore touched again
at some places of the mouse, about four in ten for one of the lines above, the walk
gives up after 40 steps, and the drag stops short of the cursor. `walk_strikes`
does the same. Every place that 17.4 tried in seven such drags was read from it
with a debugger: 157, and the rule tells for each whether it worked.

KiCad takes each side of a drawn outline as an obstacle of its own, a round
corner as an arc, and the area of a filled one besides (`in_sides`, `sides`
in `router_walk.blood`). Lines on Edge.Cuts have no width there, nor in DRC;
on Margin they have theirs. The recordings are made with `record ... 1800` to
`1805`.

In KiCad 17.5's mode "Shove" 19 sets of 70 drags (1330 drags across seeds
`400`–`404`, `600`, `700`, `800`–`804`, `900`–`904`, `1300`–`1301`) were
recorded (`live_drag.py record ... 1`, then `shoves`) after fixing two
remaining differences in `router_push.blood`: removing 180° collinear
fold-backs after `merge_full` (`drop_foldback`), and reversing single-segment
tracks attached to a pushed via as `SHOVE::pushVia` does. Compared were all
tracks, arcs and vias of all nets: position, width, layer, net, midpoints of
arcs, size, drill and layers of vias.

| Drags | Result |
|---|---|
| 1314 | The same in all of this, with the mouse as recorded |
| 6 | The same when the mouse passes other places on its way or stops at an earlier place |
| 4 | The same in copper, differing only in one net name where copper of two other nets touched before the drag |
| 5 | Different path where two other nets already touched before the drag and KiCad merged their nets on load |
| 1 | Rule-area drag where KiCad breaks a triangulation tie by memory address (`600` case 54) |
| 0 | Unexplained |

Tracks taken by a corner or a loose end were dragged in both modes
(`record ... 1400` to `1407`), whichever way round they were drawn:

| Drags | Shove | Walk around |
|---|---|---|
| All but the next two rows | 406 of 409 | 405 of 409 |
| Right onto arcs | 10 of 69 | 69 of 69 |
| Rounded corners of their own | 42 of 49 | 42 of 49 |

One of the others in each mode is a recording: the mouse missed the end of a
thin track. In "Walk around" three stop one halving step away, in "Shove" two
pushed tracks have a corner more or lie elsewhere. Onto arcs in "Shove" ours
refuses the 59, as KiCad takes no notice of an arc there. The 7 with rounded
corners were all taken where a track meets its arc, where KiCad can take the
arc instead.

Drags off the grid are not in these numbers, as KiCad then snaps the
cursor to lines nearby before the router sees it (68 of 70 the same in one
set). Also known and not counted: when a locked track of another net ends
exactly on the dragged line, KiCad refuses the drag and ours goes around
the track.

Two to four tracks side by side, selected and dragged together (`record ...
1500` and up, from 1550 on right onto other copper), gave the same copper in
811 of 840 drags, both modes together. In that recording the drags lie close
together, and a drag also pushes what the one before left behind. Recorded
again with nothing beside them, 11 of the 29 differed. Five of these have the same copper with one more point on a
straight line, two still reached the next drag's copper, in two KiCad itself
gives different results from run to run, and two were errors in ours, now
corrected.

Where tracks fork, change their width or are locked, KiCad's shove puts a
via on the copper that is not there, pushes it, and takes it out again. Ours
does the same (`put_forks`, `put_back` in `router_push.blood`). In "Walk
around" the tracks of one net that lie together count as one obstacle, as in
KiCad 11 (`cluster` in `router_walk.blood`); KiCad 10.99 passes them one by
one. Sets recorded with the KiCad 11 nightly 3186da1fc1, in "Shove":

| Drags | Same copper |
|---|---|
| Next to forks, changes of width and locked tracks (`record ... 1900`, `1901`) | 206 of 210 |
| Onto other copper and next to it (400, 600 to 900, 1300, 1400) | 483 of 488 |
| Vias (1000, 1100, 1200, 1210) | 249 of 280 |

KiCad 11 itself gives another result for 1 to 7 drags of a set when it is
recorded twice, most of all for vias. In two of the four with forks KiCad
gives up on the last push and stays where it was, while ours finds a way; the
other two are the same copper in other pieces. Counted as the same are drags
where KiCad stayed at a place that ours reached one step earlier.

Backplane's KiCad 10.99 has some behaviour of its own that KiCad 11 lacks, and
ours keeps it: halving the way back to a place that works in "Walk around",
loose ends that move along when several tracks are dragged, and dragging
several vias at once.

One track of a differential pair was dragged in 560 drags (`record ... 1700`
and up, from 1750 on right onto other copper), both modes together. The
halves had either polarity, were drawn the same or the opposite way round,
in one piece or several, 0.2 to 0.4 mm apart, and some spread out at an end.
The recorder's screen has about 0.1 mm to a pixel, too coarse for the 98 with
a piece under 0.75 mm. These were recorded again with six cells to a board,
and 22 long ones with them, which all gave the same copper. Of the 98, 69 did.
Of the other 29, 5 are KiCad's error below. In 4 KiCad's copper is what ours
makes of the piece next to the one meant. 13 KiCad left as they were, seven
pieces no longer than the track is wide (0.25 mm): the mouse is then on three
tracks at once and KiCad opens its menu to choose one, seen on a picture of
the screen for each. 2, of one
piece, come out the same with the start moved to its other end, which a pixel
of the mouse decides. 5, of three pieces, are not explained.
Of the 462 of 0.75 mm and longer, 435 gave the same copper. Of the other 27,
6 had copper of the next drag in them and 5 have one more point on a
straight line. The remaining 16 are an error in KiCad, which ours does not
copy: with halves drawn in opposite ways and a row of pieces in the second
one, it takes hold of the leg after the right one and bends the pair out of
shape, or refuses. A build of ours with that error in it gave KiCad's result
in all 16. KiCad also moves the place where the mouse took hold to its
grid, which can make it the end of a short piece, or a corner; the
comparison and the app do so too (`grip_point` in the app).

Vias with their tracks were dragged onto other copper, 70 drags a set
(`record ... 1000` and up). Every set was recorded twice. KiCad's router
keeps its index from one drag to the next, so the recorder undoes and
redoes between drags to have it built anew. Even so KiCad does not always
repeat itself: which of two obstacles pushes the via first depends on
memory addresses.

| Drags of a via | The same as KiCad |
|---|---|
| KiCad did the same both times | 176 of 189 |
| KiCad did it two ways, ours is one of them | 17 of 21 |
| Another seed (1100), KiCad did the same both times | 51 of 52 |
| Another seed, KiCad did it two ways | 7 of 10 |
| Rounded corners in the via's own tracks, KiCad did the same both times | 67 of 73 |
| Rounded corners, KiCad did it two ways | 3 of 5 |
| Rounded corners in the tracks of the other nets (1210), KiCad did the same every time | 236 of 242 |
| The same, KiCad varies | 24 of 38 |
| The same 140 drags of a via without a net, recorded once in each mode | 243 of 280 |
| Three vias of StickHub and issue11814 with their own tracks, other copper left out | 60 of 60 |

For the two rows with 1210, two sets of 70 drags were recorded in both
modes, four or five times each, also with `GLIBC_TUNABLES` set to
`glibc.malloc.tcache_count=0`, with and without `glibc.malloc.mxfast=0`.
That matters: KiCad pushes a via off one neighbour at a time and takes the
one at the lowest memory address first. Of the 6 that differ, ours refuses 3. In two of these KiCad lays the dragged track
across another net, and both have one net name afterwards; in the third it leaves
0.022 mm to a rounded corner. The other 3 are within 0.3 µm. One thing that looks
like a mistake in KiCad is copied: where a track would have to give way to
the dragged via and that via has no track on the same layer, KiCad asks for
no clearance between them, so the shove fails and the via goes around. The 37 drags
of a via without a net that differ all differ with a net too, in at least one
recording.

The drag may cut a rounded corner in the via's own track and leave a
shorter arc, or straighten it. That is done only for a caller that asks for
it (`bend`, or `"arcs":true` through the C ABI), as the result then has
arcs. For others the corner stays whole and the track is laid up to it.

A track dragged in mode "Shove" pushes tracks of other nets that have
rounded corners, for a caller that asks for it in the same way. Dragged
onto such tracks (`record ... 1300` and `1301`), 140 of 140 drags leave all
copper the same as in KiCad, the middle of each arc included; in 2 of them
only for another way of the mouse than the recorded one.

Of the 13 in the first row that differ, 2 are 1 nm away and 2 leave the board as it was. In
the other 9 the via or a track ends elsewhere, once by 2.5 µm. These are
not explained yet.

KiCad's DRC found nothing new on 24 of 25 boards saved after such drags on
StickHub and issue11814. The other one is the via
`e3c6e10a-9462-42f3-a584-f7e79fa8d246` of StickHub moved by -0.6/-0.5 mm
with `shove` and `arcs`: a pushed +1V8 track comes to lie at the mask opening of
a logo and makes 3 solder mask bridges. The router does not look at mask
openings. Our full DRC finds the same 3 at the same places.

Differential pairs were drawn in KiCad on StickHub without its pairs, from
the pads straight to where the old vias were, with new vias at the end
(`live_pairs.py`, twice, each pair on a fresh board without its zones). In
the mode "Walk around" KiCad draws 1 of 11, ours 3; in "Shove" KiCad draws
2, ours 3. Ours draws one after the other on the same board. Only what gets
drawn was compared, not the shape. `/U5D+` on F.Cu in "Shove", where KiCad
pushes a +5V track with rounded corners aside, is drawn by ours too: where
the older search finds no room, the port of KiCad's push lays the pair.

A single drawn track gets the same: with `curves`, on one layer and with a via
only at its end, the port of KiCad's push is asked where the older search
finds no room. `neighbours_give_way` in the app draws tracks of a board again
0.1 to 0.2 mm aside. Each on the untouched board (`KICAD_TEST_ALONE`), 11 of 18
can be laid on StickHub and 44 of 60 on CM5_MINIMA_3. One after the other, where
what was laid changes what comes next, it is 8 of 14 and 42 of 58. KiCad's DRC
then finds the same as before on StickHub. On CM5 one ground pad loses its pour:
two tracks that were asked for close the gap to it, and the router does not
look at pours. The track is laid as asked or not at all.

With `yields` the answer may have another `path`, which the caller lays instead
of its own: the track goes around fixed copper first, as in KiCad's
`rhWalkBase`, then pushes and may give way itself, and where the push finds no
end it goes around everything. Where the place of the cursor cannot be reached
it ends as near to it as it gets. With `still` too nothing is pushed: that is the
mode "Walk around". Without `yields` such a path is refused, also
one of the same length. The app shows that line and then lays it exactly.

Twelve tracks of StickHub that need room were drawn in 17.4 in its mode
"Shove", each on its own copy of the board, with the cursor 0.1 or 0.2 mm beside
the old track, reached in one step of the mouse. KiCad lays 11, ours the same 11.
For the other (`/U3D+`) both find no way to the cursor. With more steps KiCad keeps
the line of the mouse place before: with that at 93.2, 94.2 and 94.7 mm the
track ends right there. The app does the same.

What the app lays and pushes is the same to the nanometre, vias and arcs
included, in 9 of the 11:

| Track | Against KiCad |
|---|---|
| 1, 3, 4, 5, 6, 9, 10, 11, 12 | the same |
| 2 | the same copper; KiCad leaves one straight track in two pieces |
| 8 | the same up to the last 0.2 mm, which KiCad laid at the second click of the recording |

More steps of the mouse give other shapes in KiCad, as each push starts from the one before.
The slowest of the 12 takes 0.9 s, the middle one 13 ms. KiCad's DRC finds nothing on our 11 boards.

Which copper a click takes when a track starts, and where its end snaps to, is
`TOOL_BASE::pickSingleItem` and `snapToItem` (`picked` in the app's `routing.rs`).
What is right under the pointer comes first, and only without any, what is
within a step of the grid. Of that pads and vias go before tracks, however near
those are, and copper on the layer in hand before other. Then the nearest
middle or end of a track counts. A track is joined at its end if the pointer is on that, or
else where a line of the grid or a diagonal crosses it, or at its nearer end if that is nearer.
Two things in KiCad are not to be seen on the board:

- Where straight tracks of another width or solder mask meet without a pad or
  via, and at the ends of a locked track, its router has a via (`FixupVirtualVias`). It is taken
  before the tracks, but only right under the pointer.
- The round cap past the end of an arc is not part of the arc for the first
  look (`sliceContainsPoint`), so a click there may take a via a step away.

108 clicks on StickHub were recorded in 17.4 with a grid of 0.5 mm, each with where the
cursor snaps to next. All starts and 106 of the 108 ends are the same to the
nanometre. In the other two, two tracks have the same nearest end. KiCad then takes
the one at the lower address in memory: one such click started in two places when it was recorded twice.
The end of a track keeps to the layer in hand, but copper of another layer right under the
pointer still keeps the wider look from being taken: it then ends on the grid. Where a via comes there (`to_via`) copper of any layer
will do: what is right under the pointer on another layer goes before what is only near on this one.
Of 29 such clicks 28 are the same (13 without `to_via`); the other is again two tracks with the same nearest end.

Copper only on hidden layers is not there for either look. In high contrast, dimmed or hidden, copper of
other layers than the one in hand is not joined, but right under the pointer it still keeps the wider look
from being taken. 29 clicks were recorded for each of: B.Cu or F.Cu hidden, and high contrast, both with and
without a via. One recording broke off; the other 115 are all the same. Not looked at: the
magnet settings, tracks, vias or pads hidden as objects, and a grid of its own for vias.

A pair starts on the same copper as a single track. Where its two halves begin is KiCad's
`FindDpPrimitivePair` (`pair_ends.rs` in the app):

- On a pad or via, or within half the width of the loose end of a track, it is that and the nearest pad, via or
  loose end of the other net, however far and on whichever layer. Pads and vias must be on the same
  layers. With two loose ends the first one of the track counts, whichever was clicked.
- Else, on a straight track, it is that place and the nearest one on the line of the other net that runs beside
  it: as wide, and parallel to the nanometre. Arcs are followed along the same chords as in KiCad.
- Else there is no pair, as in KiCad. The app used to take the nearest copper of the other net within 3 mm.

At the end (`QueryHoverItems`) the pointer has to be on the copper, or nearer than the pair's gap to copper of
both halves of a pair. A search a grid step wide, as for single tracks, is not made.

72 clicks were recorded on StickHub in 17.4 with both places. All 72 starts are the same to the
nanometre, 30 of which KiCad refuses, and 38 of the 40 ends. The other two go back to where the pair started,
which the app does not take for an end. Of a straight track and an arc that end in the same place KiCad takes
the one at the lower address; the app takes the straight one, which a pair can join.

With vias in hand the app also looks on other layers. When the two target directions agree, it aims
at the midpoint of the pair. It prefers an approach that lets the traces spread before the vias.
On a short last segment the vias can still land beyond that point.

On StickHub, 35 recorded moves produced two via positions in KiCad. In free mode the app matched
12 of those midpoints within 2.5 nm, including 9 of 16 where KiCad found a target pair. In 21 of
the 23 differences KiCad moved the cursor away from the picked point or target midpoint. The free
mode comparison does not reproduce KiCad's obstacle displacement and projection onto the starting
direction. In the other two the app could not fit a route.

The app gets this with `as_kicad`: the port of KiCad's push is asked first and
the older search only where that finds no room. Without it the older search
comes first, as `plan_board_shove` knows no other; it refuses a query with
`as_kicad`, so nothing is laid that was not shown.

KiCad's router knows only the plain drill of a via. It drags a backdrilled
or post-machined via as any other and pushes one aside as any other, and so
does ours. Eight sets of 70 drags on four-layer boards, with only the
dragged via backdrilled or with all of them, came out as in the editor in
251 of 280 with "Shove" and in 235 of 280 with "Walk around". The others are
drags that also differ for a plain via, but for two that change with a single
place of the mouse. Unlike KiCad ours then looks at the wide bore: where the
via ends, or one that was pushed, it has to keep the clearance of its holes,
and must not cut another track of its own net. Otherwise the drag is refused
at that place. KiCad saves it, and only its DRC tells of the first, nothing
of the second. After 473 such drags, 335 of them with a bore of 0.9 mm on
vias of 0.6 mm, KiCad's DRC found nothing new.

The older search refuses a push that brings the holes of two vias too close
to each other, on one net as well.

`route.drag.preview` and `route.drag.commit` drag a via this way when it
is not stacked with another it shares a layer with and, without `arcs`, no arc
ends at it. `shove` picks the mode, `way` holds the places of the mouse
before the last one; without it the via goes straight from its own place.
The app always sends `arcs` and asks for the whole stack, so there the older
search only drags stacks. A caller that takes no arcs also gets it for a via
with an arc at it.

D over two vias at one place drags one of them in KiCad: the other stays,
and the tracks of both go along if the two share a layer. That leaves the
net open. `preview_via_follow` does the same only with `split`, for
comparisons; without it, and in `route.drag.*` without `stack`, such a via
is refused. For a via from F.Cu to In1.Cu on one from In1.Cu to B.Cu, 58
of 70 drags came out as in the editor with "Shove" and 62 of 70 with "Walk
around", where a plain via has 62 and 61; with tracks on In2.Cu, which only
the via that stays reaches, 54 of 70 with "Shove". Stacks of other nets in
the way: 58 and 57 of 70 in two recordings with "Shove". In one of these
drags KiCad pushes one via out of such a stack and leaves that net open.
Ours goes around instead, and a dragged track that would do it is refused.

With `stack` the whole stack moves, which is what the app asks for. The
editor has nothing to compare this with: with both vias selected KiCad drags
them as a block, which only marks what is in the way. KiCad's DRC checked 15
such edits and found nothing new (`pkg/router_probe/stack_reopen.py`).

`route.drag.*` with `spread` lays the tracks in `also` side by side around the
seed, from the first place in `way` to the cursor and at least that many
nanometres apart, in one undo step. It is refused for a via, without `also`
and without `way`. The matrix row "Spread Tracks" has the comparison with
KiCad.

For curves, KiCad dragged 295 paths beside a rounded corner in shove mode.
Ours then made room for the paths that KiCad saved:

| KiCad | Cases | Ours |
|---|---|---|
| Left the corner alone | 83 | The same in all |
| Left it alone with too little clearance, by its own DRC | 41 | Another radius |
| Replaced the arc by a straight track | 84 | Another radius in 20, straight in 54, refused in 10 |
| Saved the path across the corner, which shorts the nets | 87 | Another radius in 64, straight in 23 |

KiCad's DRC finds no clearance error or short on our boards. Keeping the
rounding is deliberate. In the 10 refused cases a loose end of the
neighbor is itself in the way: KiCad moves that end, ours keeps it.
The short circuits were seen with a scripted mouse, which moves faster
than a hand.

## Open-board obstacle queries

`"net":""` asks about copper without a net. Such a path may touch pads, vias and
tracks that have none either. KiCad 17.4 keeps pads without a net apart from
tracks and vias without one; that is not followed. Text on
copper, the board's edge and holes without copper stay in its way.

Call `kb_doc_engine_dispatch` with `route.board_hits` to return unique
item indices and UUIDs, or `route.board_walk` to detour one segment on
one copper layer. Both are read-only. Example payload in nm:

```json
{"net":"","copper":150000,"edge":250000,"hole":200000,"path":[{"a":{"x":0,"y":0},"b":{"x":5000000,"y":0},"trace":{"net":0,"width":150000,"layers":1}}]}
```

The outer net name is authoritative for every leg. Empty means anonymous.
Layer masks use KiCad bit indices (F.Cu 1, B.Cu 4, In1.Cu 16). For walking,
optional keepouts are rectangles with min_x, min_y, max_x and max_y.
Collision and walk queries include cached pours by default. Shove
queries default to `cached_pours: false` in both preview and planning,
following KiCad’s PNS syncZone. Keepouts remain active in both modes.
Set `cached_pours: true` to protect existing fills when a refill is
unavailable. The existing `commit_checked_route` checks saved fills and
can reject a preview if those fills need updating.

`route.board_hits` checks full clearances by default. Pass `"slack": 500`
to allow a shortfall of up to 500 nm, KiCad's DRC epsilon. Clearances
at or below the requested slack stay strict. The value applies only to
this query and must be between 0 and 1,000,000,000 nm inclusive. Plain
`route.board_hits` (without `shove`) skips `track_width` limits so
pre-existing thin tracks can still be dragged against custom clearances,
keepouts, and `disallow` rules; `route.board_walk`, `shove`, via size
constraints, and `disallow` stay enforced.

Call `pcbnew.router.commit_checked_refill(mut source, delta, now, project, rules)`
under the document writer lock with a trusted route plan and a task
provider. It requires an exact base sequence, computes a full board refill
after staging the route, and submits changed zone texts and the route as
one transaction. A lease on a changed zone or its influence area blocks
the transaction. New DRC errors also prevent publication. Inspect the
returned `RouteReview` for status, issues and unchecked rules. Rebuild
the router snapshot and invalidate subscriber caches after publication.
This opt-in operation can change fills away from the route and incurs
full refill and DRC costs.

A rule area's edge is the limit itself, as in KiCad: no clearance is
added, a track may touch it, and `trace.clearance` does not apply. A
detour follows the edges of the area, so its hollows stay usable.

### Rigid-flex boards

Call `pcbnew.router.add_regions_from(mut b, source)` on a freshly parsed
board, before `snapshot(move b)`. `source` is the build as
`pcbnew.drc.structure_source(path, supplied)` returns it. Regions and
bends then become rule areas, and every operation on the snapshot
respects them: queries, walking, shoving, drags and the optimizer.
A copper layer is closed to tracks and vias wherever no region has it in
its stack. The curved part of a bend is closed to vias on all copper
layers, but tracks may cross it. The areas have an empty UUID and are not
part of the document. Reading the board again drops them, so call it
after each new parse, and again when the build changes. Without a closed
outline or regions it adds nothing. A through via is refused where its
region lacks one of the layers.

`pcbnew.router.layer_change(b, input)` answers a layer command during
routing. The input names the point (`at`), the current layer (`from`) and
a layer (`to`), a direction (`step`, 1 or -1), or a pair of board layers
(`"toggle":{"top":0,"bottom":2}`). Toggle routes from the top of the
pair to the bottom and from any other layer to the top. It ignores
visibility and respects region restrictions. The two layers must be
distinct and enabled. Omit `to` when using `toggle`.

Optional inputs include `structure`, `project`, the shown layers (`visible`)
and how to pick the via (`spans`: `through`, `smallest` or `board`).
Stepping passes over layers the region lacks. Asking for one by name is
refused with KiCad's message. The reply gives the layer, the start and end
of the via, its kind and, for a microvia over several layers, the stack
from the project to take it apart into.

For an explicit via command, add `via_kind` (`through`, `blind`, `buried`
or `micro`) with either `to` or `toggle`. This overrides `spans` and
bypasses automatic stack selection. With `"via_kind":"micro"` and
`"toggle":{"top":0,"bottom":2}`, a four-layer board steps from F.Cu
to In1.Cu or from B.Cu to In2.Cu. A direct `to` selects that layer.
Blind and buried commands use the endpoint layers to determine the type.
Any via spanning both outer faces is through.

For a through via with `toggle`, the caller may supply the nearest
ratsnest endpoint as `"anchor":{"layers":4,"hole_layers":0}`. Both
numbers are board layer masks. The hole mask defaults to zero. The
example targets B.Cu. A multilayer endpoint selects its first copper
layer in stack order. If its copper or hole spans the board, the
selected routing pair wins. An endpoint on the current layer switches
to the other member of the pair if the current layer belongs to it.

Build `router_probe.via_span.main` as `PROBE` and run
`python3 pkg/router_probe/via_span_oracle.py PROBE KICAD_SOURCE`.
The script compiles the via helpers from a trusted KiCad source tree
using a C++17 compiler. It checks every ordered pair of layer IDs 0–64
on even copper counts 2–32, including disabled layers and equal endpoints.
Each row covers automatic classification, explicit through, blind, buried
and microvia requests, then the target from each enabled copper layer.
The native probe matched all 67,600 classifications, 270,400 explicit
types and 1,149,200 targets from the reference checkout at `b4f63751`.
A separate comparison with the three functions in the installed Linux
17.4 `_pcbnew.kiface` produced identical rows. These checks cover layer
decisions independently of interactive routing.

`python3 pkg/pcbnew/region_oracle.py PROBE --boards 60 --seed 100`
compares with KiCad, where `PROBE` is `router_probe.selection.main`. It
has both engines straighten detours round regions and rule areas.

The obstacle
index covers loaded layer primitives, hole spans, edge strokes and
track/via keepouts. To enable rule evaluation, pass `project` as project
JSON text or `rules` as design rule text. A positive `drill` in nm also
enables this mode for proposed vias. For `route.board_hits`, pass
`"via_kind":"micro"`, `"blind"`, `"buried"` or `"through"` alongside
`drill`. Omission defaults to through. Unknown values reject the query.
The kind selects the project diameter and drill minima and applies to
via predicates in custom rules. The caller supplies the layer mask and
is responsible for choosing a valid span. Physical hole clearance applies even
against same-net copper. Either kind of user physical rule activates the
implicit 1 mm barcode separation unless a matching rule overrides it.

An unassigned pad with pin type `free` and a short net name starting with
`unconnected-(` permits electrical contact. The hole remains an obstacle
and physical constraints still apply. Once assigned a regular net name
the pad follows the usual electrical rules.

Walk-around tests a straight track against another straight track with
KiCad's integer hull allowance. An obstacle longer than one tenth of the
resolved clearance allows 5 nm of rounding, subject to the zero-clearance
clamp. A shorter or equal obstacle allows 1 nm. Detour construction
retains the full clearance. A direct walk preview can therefore succeed
where a strict `route.board_hits` query still reports a near-tangent pair.
The allowance does not apply to leases, shove checks or via obstacles.

These checks do not establish board containment. Candidate detours enclose
blocking shapes in capsules and may miss feasible paths. Each result is rechecked against
the parsed shapes. Final DRC and commit-time lease checks remain necessary.

Blood callers can retain board_index for an unchanged parsed board and
call board_hits or board_walk on the same worker. Queries temporarily
append a stroke to that snapshot's geometry pool. Use independent snapshots
for parallel workers. The handle ABI retains one lazy snapshot per document.
A sequence change invalidates the parsed board on the next query, including
after undo and redo. Changes to copper, hole, edge or cached_pours rebuild
the index on the existing geometry. Different net names, paths and
keepouts are evaluated anew. Closing the handle drops the snapshot.

`open_parsed_board` builds the editable document and router snapshot from
one syntax tree. Each retains its own source bytes so the router can
resolve custom properties after open. Temporary tracks and vias use their
proposed widths, diameters and drills in property conditions.

Seven alternating QPP runs of `router_probe.open.main` on CPU 14 measured
median shared-open peak RSS of 364,048 KiB with retained source and
334,868 KiB without. The plain first query after open took 4.35 ms with
retained source (median), excluding a 209.50 ms median open. The query
covered the segment at (119, 70.4) to (119, 72.4) mm on F.Cu. A separate
run adding a 1 mm clearance for `B.Width == 0.2mm` returned nine identical
hits on shared and lazy opens. That shared first query took 113 ms with
rule preparation included before the optimization below.

For collision and walk previews, `snapshot_preview`
can compile the rule index directly against the open board. Area,
courtyard, stack and path predicates still use full preparation. The local
index follows translations and track reshapes and is replaced when the project, limits
or rules change. Changing only the drill or via kind reuses compiled rules. The snapshot applies project settings during the
query and restores the board setup afterward. Project text variables,
barcode relettering and component assignments use full preparation. Targets and barcodes can still require a syntax pass for width.

The [via-kind probe](../router_probe/src/via_kind.blood) uses the first
through via as an occupied target and loads the sibling project and rules.
Run `blood build router_probe.via_kind.main --release -o "$OUT"` and
`"$OUT" "$BASE"` with the board path stripped of its extension.
The 69 MiB monkey corpus vme-wren board includes a 0.2 mm hole minimum
under the FPGA and DDR. The probe alternates 0.6/0.3 mm through vias
and 0.45/0.2 mm F.Cu to In1.Cu microvias (diameter/drill).

Three release runs on CPU 14 at `f47c45c` gave median first-query costs
of 256.59 ms through and 237.14 ms micro. After one warm-up, all 120
alternating replies matched the corresponding fresh snapshot byte for
byte. Median switch times were 8.72 ms through and 1.64 ms micro (60
each). Times include JSON decoding and reply encoding. They exclude
board loading, snapshot construction, client encoding and UI work.

Five alternating QPP samples per condition compared the first query
after shared open on CPU 14 with the previous implementation. Each rule
required 1 mm clearance. Every pair returned byte-identical hits.

| Condition | Hits | Previous median (ms) | Local median (ms) |
| --- | ---: | ---: | ---: |
| `B.Width == 0.2mm` | 9 | 99.47 | 4.23 |
| `B.NetName == '/Channel 2/RUN'` | 6 | 53.76 | 6.02 |
| `B.Diameter == 0.6mm` | 5 | 116.22 | 6.13 |

Repeating the comparison with QPP’s project settings gave the following
first-query medians over five alternating runs. Hit lists matched byte
for byte against full preparation in every run.

| Project query | Hits | Full median (ms) | Local median (ms) |
| --- | ---: | ---: | ---: |
| Project only | 4 | 58.79 | 6.50 |
| `B.Width == 0.2mm` | 9 | 52.75 | 7.62 |
| `B.Diameter == 0.6mm` | 5 | 44.89 | 6.07 |

Both comparisons exclude file I/O and document opening. Shove previews
and coedit plans use the same local index under the same eligibility
rules. With QPP project settings, tracing the existing F.Cu RUN segment
from (119, 70.4) to (119, 72.4) in shove mode took 6.24 ms median versus
69.20 ms with full preparation (five alternating runs on CPU 14 with
cached pours enabled). This measures a clear path with no displacement.
With cached pours, offsets of ±0.1 through ±0.5 mm in 0.1 mm steps
were rejected by both versions. With the new shove default all ten
offsets produced previews. Positive offsets of 0.4 and 0.5 mm each
replaced six items. These probes check preview results only. The two-lane
unit fixture checks actual displacement and byte-identical committed
board text against full preparation.

A release probe built with `blood build router_probe.obstacles.main` checked
each existing straight track as anonymous copper against its own layer.
Single-run measurements in milliseconds on this machine:

| Board | Self hits | Parse | Index | All queries | Before caching, one ABI call |
| --- | ---: | ---: | ---: | ---: | ---: |
| QPP | 9289/9289 | 109.76 | 1.91 | 55.63 | 123.0 |
| FCC | 1468/1468 | 9.53 | 0.27 | 5.71 | 9.3 |
| FM1 | 1993/1993 | 17.17 | 0.39 | 13.03 | 16.9 |

The ABI column includes serialization and parsing with a preallocated
buffer. The QPP call exceeds 50 ms. Self hits verify obstacle coverage
only and provide no evidence about false positives or DRC parity.


The compiled `router_abi_test.py` replay measured a single anonymous
segment query per board using a preallocated output buffer. Timings
cover the C call, including JSON decoding and response generation.
Warm statistics use 100 identical requests at the same document revision.

| Board | First call (ms) | Warm median (ms) | Warm p95 (ms) |
| --- | ---: | ---: | ---: |
| QPP | 114.134 | 0.0069 | 0.0072 |
| FCC | 9.768 | 0.0034 | 0.0036 |
| FM1 | 15.608 | 0.0036 | 0.0037 |

The replay checked that both source UUIDs were detected, only the retained
one remained after a merge, and undo restored the original hit set. QPP
still exceeds 50 ms on first use and may incur the same cost after edits.
These measurements cover collision queries only.

### Sizes for a new route

`route.sizes` takes `net`, `layers` (one copper layer, as a mask), `at`,
`project` and `rules`, and for a pair also `mate`. It answers with `width`,
`via` and `drill`, and for a pair `pair_width` and `pair_gap`, all in nm: what
the custom rules want there, then the net's class, never below the board's
minimum. This is `PNS_KICAD_IFACE_BASE::ImportSizes` with the sizes of the net
class chosen. Two things are as in KiCad and may surprise:

- A single track on a net that has a partner gets the class's pair width.
- `pair_width` is the best width as it is written, even outside the rule's own
  limits. With `later` set, for a route that comes from another layer, it is
  put within them. All other sizes always are.

The app asks at the start of a route, and with `later` at each change of
layer. What was drawn before keeps its width. Sizes that the person chose
stay as they are, or with `Use Starting Track Width` on, only where the new
layer allows them: with `later` the answer has `within`, the least and the
greatest width and for a pair also gap.

## Copper text differential

Run `python3 pkg/kicad_ffi/router_text_test.py LIBRARY BOARD` with the fork
CLI on PATH (or KICAD_CLI set) and its QA board
`qa/data/pcbnew/connection_width_rules.kicad_pcb`. This strict test reads
the six F.Cu labels from the CLI Gerber, samples the midpoint of every
stroke and two nearby points, and checks each label UUID through
route.board_hits. The back-layer control uses the same midpoints.

The 20220621 fixture stores the effective 40 µm bold pen width. Before
the loader fix, the router applied bold again and clamped the result to
50 µm. That produced 245 false positives among 425 front-layer misses.

For board versions before 20260826, the reader now divides an explicit
bold stroke width by 1.6, rounds to the nearest nanometre and keeps a
minimum of 2 nm to avoid automatic sizing. Outline faces keep their
stored widths. In this fixture the recovered base is 25 µm. KiCad uses
that base to align DRC shapes and the effective 40 µm pen to align the
Gerber strokes. The routing index uses the plotted placement for plain
copper stroke text and fields. Text boxes, knockout text and cached
outline glyphs retain their existing geometry.

The rebuilt C ABI matched all 2,244 probes against KiCad 10.99.0-bp.17.4
on this fixture, covering 1,258 front-layer hits, 425 front-layer misses
and 561 back-layer controls.

## Retaining a preview across track and via edits

After committing a rigid translation of a straight track or via, a Blood
caller can apply `pcbnew.router.translate_snapshot(mut snap, item_index,
uuid, delta)` with a `pcbnew.geom.P` displacement in nm. Supply the
original item slot and UUID. The caller must know that only the position
changed and apply each edit exactly once before the next preview.
Plain previews and most configured
previews retain their packed trees and use a second tree for changed
copper and drills. Shove and line selection query both. A translation
invalidates configured snapshots with `fromTo()` or `isStackedVia()`
conditions because it can change membership beyond the moved item.

For committed changes to straight segment endpoints and widths, use
`pcbnew.router.reshape_tracks(mut snap, changes)`. Each `TrackEdit`
contains the original `item` slot and `uuid`, both new endpoints
(`start`, `end`) and the new `width`, all in nm. The caller must verify
that layers, nets and other fields stayed unchanged. A batch with
duplicate slots, mismatched IDs, degenerate lines or out-of-range
geometry fails before any mutation. Successful updates reuse point
storage and refresh the plain and local rule indexes once per batch.
Full spatial and connectivity rule state is discarded.

Use `pcbnew.router.splice_tracks(mut snap, remove, add)` to append
ordinary straight tracks or replace a suffix of earlier appends. Pass
the removed UUIDs in original board order, followed by `NewTrack`
records in the order they appear in the committed document. Each record
has a UUID, existing net name, one copper layer bit in `layers`, both
endpoints and a width in nm. The caller must verify that each new item
is unlocked, with no group, mask, custom fields or other overrides.
Use an empty removal list for additions, and an empty addition list to
undo them. The operation checks IDs, geometry and nets before mutation.
It scans the existing item IDs on addition, reuses the packed base tree,
and invalidates spatial, connectivity and cached property bindings.
Boards with table cells require reopening after append because the
reader places cells at the end of the item list.

For deletions of original tracks, call `pcbnew.router.delete_tracks(mut snap, ids)`
with the committed removals only. This accepts unlocked, ungrouped
straight tracks when each named net already occurs on an earlier
surviving item. Use `splice_tracks` for deletion of an appended suffix.
The two operations use separate batches. Deleting original tracks
compacts the item list and remaps footprint ranges, tables, targets,
generated groups and live obstacles. Resolve item numbers again after
success. The plain packed tree retains retired entries and unused
primitives until the snapshot closes. The next configured query rebuilds
its rule state.

After the document undoes the most recent original-track deletion,
call `pcbnew.router.restore_tracks(mut snap, ids)` with exactly the
UUIDs restored by that undo, in any order. Deleted records reuse their
original geometry. Surviving tracks keep any later changes. The snapshot
retains one record per missing original track. Restore batches in reverse
deletion order. Reopen for a partial undo, an out-of-order undo or a
UUID that still belongs to an appended track. Resolve item numbers again on success.

For a mixed edit, keep the original UUIDs separate from the appended
suffix. For example, to replace an original segment while keeping its
UUID, call `delete_tracks` first and then append its replacement using
`splice_tracks`. On undo, remove that suffix with `splice_tracks` before
calling `restore_tracks`. An unrelated appended segment can remain in
place. The two calls are independent. Keep previews paused until both
succeed and reopen from the committed document if either fails.

The deletion replay removed 64 original tracks per board in a private
document and compared with a fresh parse. It then undid the document
edit, checked the original bytes and restored the snapshot. All item
UUIDs and net numbers agreed in order at both stages, as did 384
collision responses after deletion and 384 after restoration. The
following single-run measurements exclude document updates and
subsequent rule preparation.

| Board | Delete (ms) | Restore (ms) |
| --- | ---: | ---: |
| FCC | 0.256 | 0.122 |
| FM1 | 0.306 | 0.315 |
| QPP | 3.156 | 0.637 |

The [reshape probe](../router_probe/src/reshape.blood) appended 64 tracks
per board, removed them and reshaped 64 existing tracks. It compared
plain and project queries against fresh indexes after the append and
again after removal plus reshape. All 1,536 hit lists matched. Single-run
batch timings in µs include ID checks and exclude document changes,
initial index construction and queries.

| Board | Append | Remove | Reshape |
| --- | ---: | ---: | ---: |
| FCC | 69.2 | 18.1 | 17.4 |
| FM1 | 102.0 | 9.4 | 13.0 |
| QPP | 753.6 | 22.4 | 17.4 |

Run `blood run router_probe.reshape.main -- "$BASE"` with the board
path without its extension. These APIs update preview state only.
On false, discard the snapshot and parse the committed revision.
Do the same after reordering, zone refill and unsupported geometry
or metadata changes. The document remains authoritative for saving
and undo.

## Interactive routing and dragging

These are direct Blood functions in `pcbnew.router`. The caller owns the
gesture and commits only on an explicit fix. Use a board item index for
`seed`, a `Point` in nanometres for `cursor` and the same source revision
for each preview in a drag. Discard a refused preview.

- **Draw a single-layer route.** Start with `begin_gesture(origin, trace, start_diagonal)`.
  Call `gesture_move(mut g, mut board, index, cursor, leases, margin, budget)`
  for each motion. `gesture_fix(mut g)` transfers the current preview to
  `g.fixed`. `gesture_unfix(mut g)` removes the last fix, including every
  leg it contributed. Neither function writes the document.
- **Drag a straight segment.** Build `board_index(board, limits)` once.
  `drag_segment(mut board, index, seed, cursor)` returns `Option<LineChanges>`.
  The line around the segment moves as in KiCad 10.99.0-bp.17.4: the
  segment shifts sideways to the cursor, its neighbors get longer or
  shorter, and corners are smoothed near the change. The ends of the
  line stay where they are, with a 45-degree leg back to them where one
  is needed. A line ends at a loose end, pad, via, branch, locked
  track, or a track of another width, mask layer or mask margin. The
  replacements take over the mask layer and margin of the track they
  replace, as via drags and shoves do. Tracks that do not change keep
  their UUIDs, where KiCad writes new ones. The track may jump over
  other copper if there is room at the cursor. If there is none, it goes
  around what is in the way, as KiCad's walk-around does, and else stops
  short. That holds for rule areas and arcs too. The line goes on past
  arcs of its own, and the arcs keep their place. As in KiCad, corners
  are not merged while the line has an arc in it. KiCad cuts an arc in
  two where the cursor is nearest to it and where the line crosses it;
  ours stays whole, the copper is the same. KiCad gives up on time (100 ms),
  which depends on the machine; ours after 300 hulls per drag, so the same
  drag always gives the same result. If a branch ends in
  the middle of the segment, the drag stops before the branch comes
  loose. This is deliberate: KiCad leaves it disconnected.
  Pass the result to `selection_delta(board, changes, actor, seq, ids, registry)`
  with one fresh UUID per segment in `changes.changed`.
  `walk_segment(mut board, index, seed, mouse)`, on a snapshot
  `preview_segment_walk`, does it along the way of the mouse from where the
  track was taken hold of: from a blocked place it halves the way back to
  the last one that worked, as KiCad does. `route.drag.*` does this when the
  request has a `way`. If `mouse` starts within half the track's width of a
  corner or a loose end, that goes to the cursor instead, here and in
  `shove_segment`. KiCad does the same to an end at a pad, via or branch,
  and pulls it off; here such a track moves along. With `bend` a rounded
  corner of the line may be cut, and what is left of it is in `arcs`.
- **Shove while dragging a segment.** `shove_segment(mut board, mut index,
  seed, mouse)` does the same drag in KiCad's mode "Shove": tracks and vias
  in the way move aside, and what cannot move is walked around. `mouse` is
  the way of the cursor from the start of the drag, not just its end: what
  was pushed returns only where nothing is in its way, so the result
  depends on it, as in KiCad. `preview_segment_shove(mut snap, seed, mouse,
  project, rules)` does it on a snapshot with the project's rules. The
  result, `ShoveChanges`, has the replaced tracks of all nets in `tracks`
  and the moved vias in `vias`; the vias keep their UUIDs. The board and the
  index are as before afterwards. KiCad gives up on time (350 ms), ours
  after a fixed number of steps, or once a line that goes to and fro lies
  as before. With one more argument, `bend`, a pushed
  track may have rounded corners: those the way around does not touch stay,
  one that it crosses is cut or straightened as in KiCad, and the new arcs
  are in `tracks.arcs`. Without `bend` such a track is not pushed. An arc
  that is itself in the way is not pushed: KiCad lays tracks across it and
  leaves a short, ours refuses. A drag that
  cuts an arc in the dragged line itself is refused without `bend` too.
  `pushed_vias(snap, result)` turns a result with moved vias into a
  `ViaDrag` for `via_drag_delta`; without moved vias use `selection_delta`.
  Through the C ABI, send `route.drag.preview` or `route.drag.commit` with
  `"shove":true` and a track as `seed`, and `"arcs":true` for `bend`. `x` and `y` are where the mouse is
  now; the optional `way`, `[{"x":..,"y":..}]`, has the places it was
  before, oldest first and at most 1000. Send the same `way` for the commit
  as for the preview it follows. Without it the drag goes straight there.
  Where the track stays as it was, as when the last place that worked is the
  first, the reply has no changes and the commit succeeds without a new
  revision.
- **Drag several tracks at once.** `preview_segments_drag(mut snap, seeds,
  mouse, project, rules, shove, bend)` drags the tracks in `seeds` together,
  in KiCad's mode "Shove" or, without `shove`, "Walk around". The first seed
  is the one under the mouse. Tracks parallel to it keep their distance to
  it, and may take the place another of them leaves; the others stay as
  they are. If `mouse` starts at a corner or loose end, the tracks that end
  beside it go along by their ends. The result is a `ShoveChanges` as above.
  Where one of the tracks cannot go, none does. Through the C
  ABI, add the UUIDs of the other tracks as `also` to a `route.drag.preview`
  or `route.drag.commit` that has a `way`.
- **Drag a differential pair.** A track of a pair takes the other half along
  in `preview_segment_walk`, `preview_segment_shove` and
  `preview_segments_drag`, as KiCad does with its setting for keeping pairs
  coupled, which is on by default. That needs a stretch of the other half
  beside it, of the same width, with a gap that the rules allow for a pair
  (up to 0.01 mm over the preferred gap if they give no maximum). Without
  one the track goes by itself. The ends of a coupled pair stay where they
  are, also loose ones. The last argument `alone` of the first two, or
  `"alone":true` in `route.drag.preview` and `route.drag.commit`, leaves the
  other half where it is.
- **Drag a via as the editor does.** `preview_via_follow(mut snap, seed,
  mouse, project, rules, shove, bend)` drags a via and its tracks along the way
  of the mouse, in KiCad's mode "Shove" or, without `shove`, "Walk around".
  `mouse` starts where the via was taken hold of. The result is a
  `ShoveChanges` as above. With `bend` the drag may cut the rounded corners
  of the via's own tracks: what is left of each is in `tracks.arcs`.
  `selection_delta` and `via_drag_delta` take one more UUID for each of
  them, after those for `changed`. Ask `via_follows(snap, seed, bend)`
  first; for vias it does not take, and for checks of a single place, use
  the following two. Through the C ABI, `"arcs":true` in
  `route.drag.preview` and `route.drag.commit` stands for `bend`. The reply
  then lists the new arcs in `arcs`, each with `x1`, `y1`, `mx`, `my` (the
  middle), `x2`, `y2`, `width`, `layer` and `net`; what they replace is in
  `removed`. Send the same value for the preview and its commit.
- **Drag a via.** Create `snapshot(move board)`. Pass the project and custom
  rule contents to `preview_via_drag(mut snap, seed, cursor, project, rules, allow_tracks)`.
  Set `allow_tracks` to permit rerouting attached straight tracks.
  The nearest stationary junction stays fixed.
- **Shove during a via drag.** Use
  `preview_via_shove(mut snap, seed, cursor, project, rules)` for a
  single via with optional straight leads. A through via without
  post-machining can push movable tracks and through vias on other nets
  away from the landing or the new leads. If a direct route would use
  fewer lead segments than walking around an obstacle, the preview tries
  to push the obstacle while keeping stationary taps. If that fails, it
  keeps the walk or tries clearing just the landing and routing again.
  Displaced vias need a uniform diameter across layers and no machining.
  Each keeps its UUID and drill size and appears in `plan.companions`.
  The preview includes all replacement segments in the same `ViaDrag`.
- **Drag a stack.** For a loose microvia column, for blind, buried and
  other vias at one place that share copper, or for a generated stack,
  use `preview_stack_drag(mut snap, seed, cursor, project, rules)` instead.
  All members move by the same displacement. A shared coaxial landing
  trace moves once. Generated stacks also translate their origin. For a
  staggered stack, the router checks each via against the layer sequence
  and each connecting track against its two landings. Short hop lists
  extend at the saved pitch along the last direction, or along positive X
  from the origin when fewer than two points are stored. The edit preserves
  implicit points and the UUID of each connecting track. Select
  the stack by any member via.
- **Shove during a stack drag.** Use
  `preview_stack_shove(mut snap, seed, cursor, project, rules)` to try
  the ordinary stack drag first. When walking fails or a direct path
  saves lead segments, the translated vias, staggered bridges and
  attached leads can push movable straight tracks and through vias
  on other nets. Shared landings and bridge taps move each lead once. Each landing uses its own layer span, via type and drill.
  Displaced vias retain their straight leads and stay outside the generator.
  Each moving via must have a uniform diameter across its layers and
  no post-machining.
  All via previews return `Option<ViaDrag>`.
- **Commit the via preview.** Supply one fresh UUID per segment in
  `plan.tracks.changed` to `via_drag_delta(snap, plan, actor, seq, ids, registry)`.
  Existing via UUIDs and attributes survive the position edits.
  The [document commit](#co-editing-and-operation-deltas) checks the
  entire delta. Refill affected pours before assessing final DRC and
  rebuild the snapshot after a refill or track replacement.

Via previews check individual layer diameters and reserve the largest
annulus for leases. `isStackedVia()` and `fromTo()` refer to the connections
at drag start. Position rules see the proposed geometry. For backdrilled
vias, hole-to-hole spacing uses the largest tool on each stack whenever
the two holes share a layer. Copper clearance uses the enlarged bore only
on layers reached by machining. A removed annulus cannot carry a trace.
Straight tracks ending at staggered via centres reroute in the same edit.
A same-net straight lead with exactly one endpoint on the interior
of a staggered bridge follows the junction as the bridge moves. The
bridge stays in the generator and the replacement lead uses fresh
segment UUIDs. The new lead must meet project width and clearance
rules. A lead that is locked or in a locked group, an off-centre overlap or both lead
ends on the bridge prevent the move.
Generators inside other generators, attached arcs, ambiguous off-centre taps and
locked members can prevent a move. Attached traces walk around obstacles.
When a landing hits another net's microvia column or stack, the router can move
a blocking stack with its own generator and attached leads. It samples
eight directions in 0.1 mm coordinate steps within 2 mm. It tries up to
32 candidate positions per search. Stacks blocking the landing
can move in different directions. Each can push a chain of stacks by
its own offset. The limit is eight blocking stacks across all chains.
Each chain avoids the others' old sites and previously accepted
destinations. Each stack retains its own generator. If a later
branch is blocked, the router tries an alternative site on an earlier
branch, allowing eight extra branch searches across the whole shove.
Direct blockers joined by a straight centre-to-centre track first try
moving together. The track keeps its UUID and each generator moves
by the same offset. If that fails for two stacks with just one shared
track and no taps or staggered bridges, they can move independently.
The router then walks between the new endpoints around the displaced
copper. Supply one new UUID per replacement segment at commit.
Locked tracks and unsupported junctions can prevent the move. The search
can miss valid positions between samples. With custom rules the pair check
uses the full search radius as a clearance floor.

## Replaying router fixtures

Run from the workspace root. Set `QA` to the fork's `qa/data/pcbnew`
directory and `BASE` to a project board path without `.kicad_pcb`.

```sh
blood run router_probe.gesture.main -- "$QA/pns_regressions"
blood run router_probe.drag.main -- "$QA/pns_regressions"
blood run router_probe.via_drag.main -- "$QA/pns_regressions"
blood run router_probe.stack_drag.main -- "$QA/drc_via_stack"
blood run router_probe.backdrill.main -- "$QA/issue25021"
blood run router_probe.fanout.main -- "$BASE"
```

| Probe | What the result covers |
| --- | --- |
| `gesture` | `backspace1` recorded 334 events, 10 fixes and 9 unfixes. Both final segments matched. |
| `drag` | The 18-event ultrasound recording matched three removed UUIDs and three added segments by endpoints, layer, width and net. |
| `via_drag` | Issue 23449 completed 103 events. Four previews were movable. The recording has no committed result or expected cursor positions. |
| `stack_drag` | Fifteen via selections across six boards moved and undid exactly, including six generated-stack selections. Four selections across two non-stack boards were refused. Keep the sibling `via_stacks.kicad_pcb` beside `drc_via_stack/`. The probe sets a 0.075 mm annular minimum in memory. |
| `backdrill` | Four independent 0.1 mm moves, three on backdrilled vias. Each move preserved the via UUID, machining mask and bore size on reparse, passed Blood DRC and undid byte for byte. |
| `fanout` | The first eligible via with at least two attached tracks moves 0.1 mm in positive X. The probe commits in memory, refills a copy, checks Blood DRC error identities and verifies byte-exact undo of the route edit. |

On Linux, run the stack probe through the KiCad DRC loader with
`KICAD_CLI` set to the executable.

```sh
blood build router_probe.stack_drag.main -o "$TMPDIR/stack_drag"
python3 pkg/router_probe/stack_reopen.py "$TMPDIR/stack_drag" "$QA/drc_via_stack" --cli "$KICAD_CLI"
```

The probe emits committed bytes only after verifying undo. Original and
edited boards use anonymous buffers without project sidecars. KiCad 17.4
confirmed 33 moved via positions across 15 selections, each shifted by
(+0.1, −0.05) mm. The comparison checks finding type, severity, layer,
exclusion, item IDs and item positions. It normalizes the transient
board UUID for the missing outline and ignores marker positions and
message wording. The fixtures have existing errors. These are drag
checks and do not exercise the multi-stack shove search.

For a shove, give `fanout` a second argument containing a JSON request.
The probe loads the sibling project and design rules and allocates item
IDs for the preview. Add `"atomic":true` to exercise `commit_checked_refill`
and verify a single revision. Without it, the probe edits a private
document and refills a separate copy for comparison. This QPP request
detours from the
existing RUN track at x = 119 mm and reconnects at the other end.

```sh
blood run router_probe.fanout.main -- "$BASE" '{
  "net":"/Channel 2/RUN",
  "path":[
    {"a":{"x":119000000,"y":70400000},"b":{"x":119400000,"y":70400000},"trace":{"net":0,"width":200000,"layers":1}},
    {"a":{"x":119400000,"y":70400000},"b":{"x":119400000,"y":72400000},"trace":{"net":0,"width":200000,"layers":1}},
    {"a":{"x":119400000,"y":72400000},"b":{"x":119000000,"y":72400000},"trace":{"net":0,"width":200000,"layers":1}}
  ]
}'
```

With the QPP fixture, offsets of ±0.4 and ±0.5 mm in this connected
example all passed with zero errors after refill and byte-exact undo.
The two positive offsets replaced six items and created eleven each.
The two negative offsets added the three requested legs only. These
tests add a parallel path while leaving the original RUN segment in place.

Exit 12 means the error identities changed after refill. An isolated
test segment can introduce an open on the new item even if all displaced
copper remains connected. The probe includes that error. It compares
the rendered, refilled edit to the original board as loaded and checks
that undo of the route alone restores the input bytes.

### Native loader check on Linux

Append `--stdout` to either fanout invocation to emit the refilled
board bytes after the error and undo checks succeed. The Linux helper
passes that stream through an anonymous seekable buffer to the native
KiCad board loader. Supply the optional shove JSON as one more argument
after the base path. Pass `via-shove` there to require a via drag that
displaces at least one track on another net. Use `via-push-via` to require
a displaced via. Use `via-push-lead` to require fewer lead segments than
the ordinary walk on the same drag and displacement of foreign copper.

```sh
blood build router_probe.fanout.main -o "$TMPDIR/fanout"
python3 pkg/router_probe/fanout_reopen.py --exact-drc --cli "$KICAD_CLI" "$TMPDIR/fanout" "$BASE"
```

The helper runs `pcb downgrade --dry-run`. No downgraded board is
written. Compatibility messages describe potential changes on export
to an older format. The dry run establishes that KiCad can load the
rendered bytes. QPP reports 60 footprint simulation exclusions that
would be lost on downgrade.

With `--drc` or `--exact-drc`, the helper also runs KiCad `pcb drc --severity-all
--all-track-errors` on the original board and on the refilled edit.
KiCad reads the stored pours without refilling. The temporary board
alias retains the original basename and links to sibling project and
rule files, footprint table, local `.pretty` directories and worksheets.
Dependencies outside that layout may resolve differently.

- `--drc` counts each finding by section, rule type, severity, exclusion,
  layer and sorted item UUIDs.
- `--exact-drc` compares complete finding records, including marker and
  item positions, descriptions, exclusion comments and item order.
  Both modes preserve duplicate counts and ignore the order of findings
  within a section and metadata such as the report date.

KiCad 10.99.0-bp.17.4 matched all original finding records for a via drag and
a `via-push-lead` edit on each of FCC, FM1 and QPP. FCC retained 33
findings including eight active errors. FM1 and QPP had none.
The four connected QPP RUN offsets above and a 0.2 mm wide QPP
F.Cu GND shove at x = 91.2 mm from y = 71.2 to 71.6 mm also passed
with zero findings. In total, all 11 edits loaded and passed `--exact-drc`.

These probes leave the fixtures on disk unchanged. The recorded gestures
check final geometry where available. They do not establish equivalence
for every intermediate cursor position or for live editor interaction.
