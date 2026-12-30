use super::{Index, Key, Kind, Value};
use anyhow::{Result, ensure};
use rusqlite::{Row, params};

pub enum Query<'a> {
    Equals(&'a str),
    /// SQLite FTS5 query, scoped to one opt-in field.
    Match(&'a str),
    Rectangle {
        west: f64,
        south: f64,
        east: f64,
        north: f64,
    },
}

fn key(row: &Row<'_>) -> rusqlite::Result<Key> {
    Ok(Key {
        object: row.get(0)?,
        revision: row.get(1)?,
    })
}

impl Index {
    /// Iterate stored metadata without opening objects or reading artifacts.
    pub fn visit(&self, mut visit: impl FnMut(Key, Value) -> Result<()>) -> Result<()> {
        self.visit_rows(None, |key, value, _| visit(key, value))
    }

    /// Include whether each record has an artifact of this format, without loading its bytes.
    pub fn visit_with_artifact(
        &self,
        format: &str,
        visit: impl FnMut(Key, Value, bool) -> Result<()>,
    ) -> Result<()> {
        self.visit_rows(Some(format), visit)
    }

    fn visit_rows(
        &self,
        format: Option<&str>,
        mut visit: impl FnMut(Key, Value, bool) -> Result<()>,
    ) -> Result<()> {
        let mut stmt = self.db.prepare(
            "SELECT r.object,r.revision,r.value,r.x,r.y,
             ?2 IS NOT NULL AND EXISTS(
                 SELECT 1 FROM artifacts a WHERE a.field=r.field AND a.object=r.object
                 AND a.revision=r.revision AND a.format=?2
             ) FROM records r WHERE r.field=?1 ORDER BY r.object",
        )?;
        let mut rows = stmt.query(params![self.id, format])?;
        while let Some(row) = rows.next()? {
            let value = if let Some(text) = row.get(2)? {
                Value::Text(text)
            } else if let Some(x) = row.get(3)? {
                Value::Point { x, y: row.get(4)? }
            } else {
                Value::Missing
            };
            visit(key(row)?, value, row.get(5)?)?;
        }
        Ok(())
    }

    /// Return revision-qualified candidates. The caller must intersect
    /// them with its current authorized selection before returning results.
    pub fn search(&self, predicate: Query<'_>) -> Result<Vec<Key>> {
        match predicate {
            Query::Match(expression) => {
                ensure!(self.kind == Kind::FullText, "expected a full-text field");
                let mut stmt = self.db.prepare(
                    "SELECT object,revision FROM terms JOIN records r ON r.id=terms.rowid
                     WHERE terms MATCH ?1 AND r.field=?2 ORDER BY rank",
                )?;
                Ok(stmt
                    .query_map(params![expression, self.id], key)?
                    .collect::<Result<_, _>>()?)
            }
            Query::Equals(text) => {
                ensure!(self.kind == Kind::Text, "expected a text field");
                let mut stmt = self.db.prepare_cached(
                    "SELECT object,revision FROM records WHERE field=?1 AND value=?2",
                )?;
                Ok(stmt
                    .query_map(params![self.id, text], key)?
                    .collect::<Result<_, _>>()?)
            }
            Query::Rectangle {
                west,
                south,
                east,
                north,
            } => {
                ensure!(self.kind == Kind::Point, "expected a point field");
                ensure!(
                    [west, east, south, north].iter().all(|n| n.is_finite())
                        && west <= east
                        && south <= north,
                    "invalid rectangle"
                );
                // SQLite R-tree bounds round out to f32. Intersect first,
                // then recheck against the original f64 values at the edges.
                let mut stmt = self.db.prepare_cached(
                    "SELECT r.object,r.revision
                    FROM points p CROSS JOIN records r ON r.id=p.id
                    WHERE p.east>=?1 AND p.west<=?2 AND p.north>=?3 AND p.south<=?4
                    AND r.field=?5 AND r.x BETWEEN ?1 AND ?2 AND r.y BETWEEN ?3 AND ?4",
                )?;
                Ok(stmt
                    .query_map(params![west, east, south, north, self.id], key)?
                    .collect::<Result<_, _>>()?)
            }
        }
    }
}
