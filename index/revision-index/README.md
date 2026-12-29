# revision-index

A Rust library for local, disposable indexes of versioned objects. The only
runtime dependencies are anyhow and rusqlite with bundled SQLite. It has no
dependency on BIV, image codecs, Fabric, a daemon or a specific filesystem.

Each index belongs to one source and one versioned field. The caller supplies
stable object IDs and revision tokens. Change the token whenever an input to
the field changes. Use a new field name when changing extraction semantics.

- `Kind::FullText` indexes text with SQLite FTS5. `Query::Match` accepts
  words, phrases, prefixes and boolean expressions.
- `Kind::Text` supports exact matches via `Query::Equals`.
- `Kind::Point` supports bounding boxes via `Query::Rectangle` and an R-tree.

## A document index

```rust
use revision_index::{Index, Key, Kind, Query, Value};

# fn main() -> anyhow::Result<()> {
# let dir = tempfile::tempdir()?;
# let private_dir = dir.path();
let db = private_dir.join("notes.sqlite");
let mut body = Index::open(&db, "notebook", "body.v1", Kind::FullText, true)?
    .expect("enabled field");
let key = Key { object: "note-17".into(), revision: "3".into() };
body.put(&[(key.clone(), Value::Text("Repair the garden gate".into()))])?;
assert_eq!(body.search(Query::Match("garden AND rep*"))?, [key]);
# Ok(())
# }
```

Use `put` for synchronous batches. For resumable extraction use `stage` with
a change feed or `reconcile` with a **complete** inventory. Read `cursor`
before enumeration. If the source is offline or enumeration fails, skip
reconciliation. An empty inventory means all objects were deleted.

Process `jobs` outside transactions. `finish` atomically saves the field and
an optional format-tagged byte artifact only if that revision is still
pending. Leave transient failures pending. `Value::Missing` records that
a successful inspection found no value. `forget` removes the field, postings,
artifacts and queued work. It never modifies source objects.

Pass a path in a private directory. Values, search terms and artifacts are
local plaintext. Deletion does not guarantee forensic erasure. Search results
identify candidate revisions. The caller must check current authorization
and revision before serving protected content.

Adapted under MPL-2.0 from `crates/vault-sidecar` in fabric-rs at
`e6f2d235277449f87d1da214265217e3645c930b`. The library adds full-text fields,
inventory reconciliation and iteration over cached records.
