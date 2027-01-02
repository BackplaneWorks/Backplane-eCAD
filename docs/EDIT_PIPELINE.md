# How an edit reaches the screen

Status: the design that the editor is being moved to. "Today" says what it replaces.

## Today

`KicadBloodPane::commit` has two ways. A move of more than 128 items of a board, without constraints, sub-grids or
another actor, is shown at once and made on another thread (`engine/deferred.rs`). Every other edit is applied, and
the scene read anew, before the next frame. The first way is carried by `Scene::shift`, `dropped` and `left`,
`Pending::part`, `pending_whole`, `goes_on_moving`, `leaves_moves` and `is_all`, and about sixty reads in `engine.rs`
call `settle()`, which waits for the thread. An edit of another kind cannot use any of it.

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
   - Next: `carried` and `regions`, which the engine has to say; reading only what changed (`kb_scene_export` can give
     it) and a scene in parts that the next one shares; then the ratsnest, the lookup of a board (`board_index.rs`), net
     colours, the outline and the 3D view.
2. Snapshots, and reads moved to them, until no read needs `settle()`.
3. The writer thread for all edits; the overlay taken from the tools' previews; `engine/deferred.rs` goes.
4. Agents and undo through the same queue.

## How it is checked

- **Equivalence.** Random sequences of every kind of edit, with undo and redo, on generated boards and schematics:
  after each step everything that followed deltas equals the same thing built from nothing.
- **Scaling.** Each operation at 1, 100 and all items, on generated documents of about 1k, 10k and 100k items of
  different make (many small parts, few large pours, dense text, deep sheets). The test fails on growth with the document
  where the change stayed the same, not on a time of one machine. Real boards are a second check, not the target.
- **Slow engine.** With an engine that takes a second for each step, every tool goes on working, in the right order, and
  refusals take back just what they should.
- **Window's thread.** It never calls the engine. A debug build fails when it does.

## Still proportional to the document

To be kept true as the work goes on:

- `Doc::refresh` copies all items and strings of the scene; `Scene::refresh_with` and `Scene::is_moved` compare all items.
- The ratsnest of a board, `read_letterings`, and `Board` in `engine/board_index.rs`, which is made anew for each revision.
- `net_numbers.rs::number_nets` writes and parses the whole board for each edit that names a net, on boards of KiCad 9
  and older.
- A board that has constraints is written and parsed after every edit; one without is not.
