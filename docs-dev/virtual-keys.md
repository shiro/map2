# Virtual keys and modifiers, `*` sources

Design record. User guide: docs/src/content/docs/guides/virtual-keys.md.

## Representation

- A virtual name is a `Key` with event code `EV_UNK { type: VIRTUAL_EVENT_TYPE (0x1_0000), code: id }`.
  The type is outside the kernel's 16-bit range, so it can't collide with a real event; the Writer
  drops the whole type. Because it is a `Key`, channels, `InputTracker`, `Emitter`, snapshots,
  reset/unplug release and the testing notation handle it without special cases.
- `&nav` (modifier) and `%launch` (key) share one id range (`src/modifier.rs`, `VirtualId`). The
  kind is stored per id in a lock-free `AtomicU8` table, because `Modifier::from_key` runs for every
  event; display names (`"&nav"`) live in a mutex-guarded, leaked `Vec`. Ids are never freed: they
  are baked into parsed mappings and snapshots. A name has one kind for the whole process.
- A virtual *modifier* is `Modifier::Virtual(id)` at `ModifierSet` bit `8 + id`. `ModifierSet` is a
  512-bit set (`[u64; 8]`), which caps the id range at 504 names; virtual keys also use ids from it
  (their bits are just never set). A virtual *key* is not a modifier, so it is a key everywhere.
- Unregistered ids of the virtual type aren't keys (`Key::from_key_event` returns None), so stray
  events pass through as "other" events and the Writer still drops them.

## Matching

- Exact matching as for hardware modifiers. A node only considers the virtual modifiers its own
  mapping patterns mention (`engine::matching_view`), so nodes that don't care are transparent.
- `*` is `ModifierPattern::wildcard`: part of the mapping key, so `*h` and `h` are distinct entries.
  `lookup_plan` tries the exact candidates first, then scans for matching `*` patterns and takes
  the one with the highest `specificity()` (ties: exact sides first, then a fixed order).
- What a match consumes is `ModifierPattern::consumed(held)`: everything for an exact match, the
  required modifiers for `*`. Hold mappings lift `consumed - output mods`, so extra modifiers stay
  down with a single-key target; sequences lift everything (unchanged `emit_seq`).
- `break_out_mismatched` breaks out of an activation when its pattern no longer matches: for exact
  mappings `matches(eff)`, for `*` mappings `required_satisfied_by(eff)` (only the required modifiers
  count, real or virtual; extra modifiers pass through).

## Decisions

1. `Key` + private event type instead of a new event variant: ordering with key events and every
   tracker come for free; the only exit (Writer) filters it.
2. Virtual modifiers never go to `map_fallback` (a catch-all upstream would silently eat layers);
   virtual keys do, like any key.
3. Lifting consumed virtual modifiers downstream, like `^a -> b` lifts ctrl, so a later node doesn't
   map the output again. The Writer drops the lift/restore events, so the device sees nothing.
4. Plain strings, no handle class: names are easy to build, store and send elsewhere; they are
   validated when parsed.
5. A mapper can't see what it sends itself; layer key and layer go in two mappers.
