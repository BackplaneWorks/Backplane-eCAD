# How an edit reaches the screen

Status: the design that the editor is being moved to. "Today" says what it replaces.

## Today

An edit of the person, whatever it is and however many items it is about, and each undo and redo, is made by a twin of
the document on another thread (`engine/deferred.rs`, `editors/pane/deferred.rs`). The twin has the last state's memory
to make the next one in, reads it, and is installed whole. Meanwhile:

- The window waits for it for at most 5 ms (`PATIENCE`), so that what is soon made is in the next picture. That is the
  only number that decides anything, and only how soon the result is seen.
- Until then a board shows what is moved where it goes, and everything else as the tool showed it last (`Until`).
- Frames do not ask the engine for anything. Panning, zooming and drawing go on.
- Input that needs the document as it will be is held and done in its order, at the places on the board it was meant for
  (`Input`, `release_held`). So are agents' requests. Something else that is moved of what is being moved joins it.
- What follows from an edit is given to `make` as `then`, and comes after it, or after its refusal.
- New parts of a schematic get their numbers there too (`Numbering`), which is to read every sheet of the project.

What stands out on the canvas is drawn on another thread in the same way, and the last one is shown until then
(`Drawing` in `canvas/paint.rs`).

Still made on the window's thread, after waiting for what is being made:

- Dialogs and rarer commands that call `apply` and not `commit` or `make`.
- Edits that constraints of a board are solved after, if it has any.
- Edits that add sheets to a schematic, and undo that several sheets have a part in.
- Edits while a review or a plan is shown.

`settle()` is still what keeps a read from seeing an older document. `Scene::shift`, `dropped`, `left`, `Pending::part`,
`pending_whole`, `goes_on_moving`, `leaves_moves` and `is_all` are what is left of showing moves in a way of their own.

## Rules

1. **One way for every edit.** One item or all of them, board or schematic, any `Edit`, undo and redo, a person or an
   agent. No path is chosen by the number of items, by "all of the board", or by the kind of gesture.
2. **Cost follows the change.** Work on the window's thread does not grow with the document. Work elsewhere grows with
   what changed, and where it cannot yet, the place is listed below.
3. **A number that decides something is derived** from a cost, a frame's time or the size of the window, and says so.
   It may change how fast a result comes, never what the result is.
4. **The document decides.** What is shown early is a guess that the engine's answer replaces.

## Parts

**Writer.** One thread for each open document owns the engine session. It takes steps (a list of edits that is undone as
one, with what follows from them: constraints, teardrops, names) in order, and answers each with a `Delta` or a refusal.
Nobody else writes, so there is no busy engine to retry and no twin to copy.

**Snapshot.** What the writer publishes after a step: an immutable, cheaply cloned view (`Arc`s shared with the one
before it) named by its revision. Drawing, picking, panels and tools read a snapshot and never wait. A read that must
have the latest revision (save, DRC, export, an agent's read after its own write) says so by asking for `at_least(revision)`
and does not run on the window's thread.

**Delta.** What a step changed, from one revision to the next:

    added, removed: ids      changed: ids
    carried: [(ids, rigid transform)]      regions: [box, layers]      tables: nets | layers | rules | ...

Everything derived takes a delta and brings itself up to date: meshes, raster tiles, pick index, ratsnest, outline, net
colours, constraints, the 3D view. A whole board that moves is a delta with one `carried` entry and no regions; it
has no code of its own. Whoever cannot follow a delta rebuilds itself on a worker and shows its last state until then.

**Overlay.** Steps that are sent and not yet answered, as the window shows them over the snapshot: per step the ids
that are hidden and what is drawn instead (the same shapes under a transform, or other shapes, or nothing). Move, rotate,
flip, delete, paste, place and route all have one already: what the tool was showing in the hand. When the snapshot
reaches a step's revision its entry goes. When a step is refused, its entry and those that build on it go, and the
person is told why. Picking and snapping see the snapshot through the overlay.

`shift`, `dropped`, `left`, `part`, `goes_on_moving` and `leaves_moves` are all replaced by this list.

## Order of work

1. `Delta` from the engine's change log, and each derived part following it. Every step is useful alone.
   - Done: `engine/delta.rs`. Each reading of a document keeps what changed since the last one, so that whoever follows
     asks neither the engine nor the thread that has it. The scene of a board, the texts of tracks, the groups, the
     constraints and the sub-grids go by it.
   - Done: what is made from the items. `Followed` (`engine/recycle.rs`) finds the items again that a step left alone, and
     the numbers of items, the pieces, the names of nets and the look for drill charts go by it. A `Delta` names the nets
     it touched, and the ratsnest looks at no others. The names on copper are not kept at all: `canvas/labels.rs` makes
     those in sight when they are drawn. Shapes, words and airwires are shared with the state before, not copied.
   - Next: `carried` and `regions`, which the engine has to say; a scene in parts that the next one shares; then the
     lookup of a board (`board_index.rs`), net colours, the outline and the 3D view.
   - Reading only what changed (`kb_scene_export`) is worth little now: to copy all items, strings, primitives and points
     of 100 000 items out of the engine takes about 2 ms of an edit.
2. Snapshots, and reads moved to them, until no read needs `settle()`.
3. The writer thread for all edits; the overlay taken from the tools' previews.
   - Done: all that goes through `commit`, undo and redo, on boards and schematics, as said under "Today".
   - Next: the rest of `apply`'s callers; a writer that stays instead of a twin for each edit; what is moved, turned,
     flipped or gone as one overlay over the snapshot, for further edits to go on from before the first is made.
4. Agents through the same queue.

## How it is checked

- **Equivalence.** Random sequences of every kind of edit, with undo and redo, on generated boards and schematics:
  after each step everything that followed deltas equals the same thing built from nothing.
- **Scaling.** Each operation at 1, 100 and all items, on generated documents of about 1k, 10k and 100k items of
  different make (many small parts, few large pours, dense text, deep sheets). The test fails on growth with the document
  where the change stayed the same, not on a time of one machine. (`engine/scaling_tests.rs` measures it so far.) Real boards are a second check, not the target.
- **Slow engine.** With an engine that takes as long as it likes for each step, every tool goes on working, in the right
  order, and refusals take back just what they should (`editors/pane/deferred_move_tests.rs`).
- **Window's thread.** It never calls the engine. Those tests count its calls while an edit is made, and there are none.

## Still proportional to the document

To be kept true as the work goes on:

- `Doc::refresh` copies all items and strings of the scene and walks over them a few times, without hashing and without
  looking into any shape. An edit that adds or removes something also lists all shapes again (`Carry::merge`), and
  `Scene::refresh_with` and `Scene::is_moved` compare all of them, by reference where nothing changed.
- The ratsnest walks over all items to find those of the nets it looks at, and gives the whole list of airwires back.
- `read_letterings`, and `Board` in `engine/board_index.rs`, which is made anew for each revision.
- In the engine: an edit of the sections for layers, teardrops or nets, boards older than 20200922 and every edit of a
  schematic make the whole scene anew, and most edits other than of tracks the routing board.
- `net_numbers.rs::number_nets` writes and parses the whole board for each edit that names a net, on boards of KiCad 9
  and older.
- A board that has constraints is written and parsed after every edit; one without is not.
