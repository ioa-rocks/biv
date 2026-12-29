#![doc = include_str!("../README.md")]
mod query;
mod work;
use anyhow::{Result, ensure};
pub use query::Query;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::path::Path;
pub use work::{Change, Job};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    FullText,
    Point,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::FullText => "fulltext",
            Self::Point => "point",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub object: String,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Successfully examined but this field was absent. Never store read errors.
    Missing,
    Text(String),
    Point {
        x: f64,
        y: f64,
    },
}

pub struct Index {
    db: Connection,
    id: i64,
    kind: Kind,
}

impl Index {
    /// Open one versioned field in an application-private database. An
    /// ordinary lookup never creates a database or opts a source in.
    pub fn open(
        path: &Path,
        source: &str,
        name: &str,
        kind: Kind,
        enable: bool,
    ) -> Result<Option<Self>> {
        ensure!(
            !source.is_empty() && !name.is_empty(),
            "missing source or field"
        );
        if !enable && !path.try_exists()? {
            return Ok(None);
        }
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        if enable {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let db = Connection::open_with_flags(path, flags)?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.execute_batch("PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON;")?;
        if enable {
            db.execute_batch(include_str!("schema.sql"))?;
            db.execute(
                "INSERT INTO fields(source,name,kind) VALUES(?1,?2,?3)
                ON CONFLICT(source,name) DO NOTHING",
                params![source, name, kind.name()],
            )?;
        } else if !db.table_exists(None, "fields")? {
            return Ok(None);
        }
        let field = db
            .query_row(
                "SELECT id,kind FROM fields WHERE source=?1 AND name=?2",
                [source, name],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        let Some((id, stored)) = field else {
            return Ok(None);
        };
        ensure!(
            stored == kind.name(),
            "field type changed, use a new schema version"
        );
        Ok(Some(Self { db, id, kind }))
    }

    /// An older writer cannot resurrect a forgotten index. Field IDs are
    /// never reused and every record references a live field.
    pub fn forget(self) -> Result<()> {
        self.db
            .execute("DELETE FROM fields WHERE id=?1", [self.id])?;
        Ok(())
    }

    pub fn get(&self, key: &Key) -> Result<Option<Value>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT value,x,y FROM records
            WHERE field=?1 AND object=?2 AND revision=?3",
        )?;
        Ok(stmt
            .query_row(params![self.id, key.object, key.revision], |row| {
                Ok(if let Some(value) = row.get(0)? {
                    Value::Text(value)
                } else if let Some(x) = row.get(1)? {
                    Value::Point { x, y: row.get(2)? }
                } else {
                    Value::Missing
                })
            })
            .optional()?)
    }

    /// Reuse one read snapshot across a listing. Gather the revision tokens
    /// before calling this so slow filesystem or network reads stay outside
    /// the transaction.
    pub fn lookup<'a>(
        &mut self,
        keys: impl IntoIterator<Item = &'a Key>,
    ) -> Result<Vec<Option<Value>>> {
        let snapshot = self.db.unchecked_transaction()?;
        let values = keys
            .into_iter()
            .map(|key| self.get(key))
            .collect::<Result<_>>()?;
        snapshot.commit()?;
        Ok(values)
    }

    /// Stage extraction outside this call. A batch either commits in full
    /// or leaves the previous values and all secondary indexes intact.
    pub fn put(&mut self, records: &[(Key, Value)]) -> Result<()> {
        let tx = self.db.transaction()?;
        Self::write(&tx, self.id, self.kind, records)?;
        // A direct update supersedes any previously staged work for this object.
        for (key, _) in records {
            tx.prepare_cached("DELETE FROM pending WHERE field=?1 AND object=?2")?
                .execute(params![self.id, key.object])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn write(tx: &Connection, id: i64, kind: Kind, records: &[(Key, Value)]) -> Result<()> {
        {
            let mut discard =
                tx.prepare("DELETE FROM artifacts WHERE field=?1 AND object=?2 AND revision<>?3")?;
            let mut remove = tx.prepare("DELETE FROM records WHERE field=?1 AND object=?2")?;
            let mut insert = tx.prepare(
                "INSERT INTO records(field,object,revision,value,x,y)
                VALUES(?1,?2,?3,?4,?5,?6)",
            )?;
            for (key, val) in records {
                ensure!(
                    !key.object.is_empty() && !key.revision.is_empty(),
                    "missing object or revision"
                );
                let (value, x, y) = match val {
                    Value::Missing => (None, None, None),
                    Value::Text(t) if matches!(kind, Kind::Text | Kind::FullText) => {
                        (Some(t), None, None)
                    }
                    Value::Point { x, y }
                        if kind == Kind::Point
                            && x.is_finite()
                            && y.is_finite()
                            && x.abs() <= f32::MAX as f64
                            && y.abs() <= f32::MAX as f64 =>
                    {
                        (None, Some(x), Some(y))
                    }
                    _ => anyhow::bail!("invalid value for {:?}", kind),
                };
                discard.execute(params![id, key.object, key.revision])?;
                remove.execute(params![id, key.object])?;
                insert.execute(params![id, key.object, key.revision, value, x, y])?;
            }
        }
        Ok(())
    }
}
