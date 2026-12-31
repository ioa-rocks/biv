//! One resumable materialization per field. A page describes only current
//! inputs. Expensive extraction happens outside SQLite transactions.
use super::{Index, Key, Value};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

pub struct Job {
    pub key: Key,
    pub size: u64,
}

pub enum Change {
    Refresh(Job),
    Remove(String),
}

fn position(db: &Connection, id: i64) -> Result<String> {
    Ok(db.query_row(
        "SELECT coalesce(p.cursor,'') FROM fields f
         LEFT JOIN progress p ON p.field=f.id WHERE f.id=?1",
        [id],
        |r| r.get(0),
    )?)
}

impl Index {
    pub fn cursor(&self) -> Result<String> {
        position(&self.db, self.id)
    }

    /// Atomically acknowledge a page and enqueue the latest revision for
    /// each object. A competing consumer must start again at the new cursor.
    pub fn stage(
        &mut self,
        after: &str,
        next: &str,
        reset: bool,
        changes: &[Change],
    ) -> Result<()> {
        ensure!(!next.is_empty(), "missing next cursor");
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(position(&tx, self.id)? == after, "index cursor changed");
        if reset {
            for table in ["records", "pending", "artifacts"] {
                tx.execute(&format!("DELETE FROM {table} WHERE field=?1"), [self.id])?;
            }
        }
        for delta in changes {
            let (object, revision) = match delta {
                Change::Refresh(job) => (&job.key.object, Some(&job.key.revision)),
                Change::Remove(id) => (id, None),
            };
            ensure!(
                !object.is_empty() && revision.is_none_or(|r| !r.is_empty()),
                "missing object or revision"
            );
            for table in ["records", "artifacts"] {
                tx.prepare_cached(&format!(
                    "DELETE FROM {table} WHERE field=?1 AND object=?2 AND revision IS NOT ?3"
                ))?
                .execute(params![self.id, object, revision])?;
            }
            match delta {
                Change::Remove(_) => {
                    tx.prepare_cached("DELETE FROM pending WHERE field=?1 AND object=?2")?
                        .execute(params![self.id, object])?;
                }
                Change::Refresh(job) => {
                    tx.prepare_cached(
                        "INSERT OR REPLACE INTO pending(field,object,revision,size)
                         VALUES(?1,?2,?3,?4)",
                    )?
                    .execute(params![
                        self.id,
                        object,
                        revision,
                        i64::try_from(job.size)?
                    ])?;
                }
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO progress VALUES(?1,?2)",
            params![self.id, next],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn pending_count(&self) -> Result<usize> {
        Ok(self.db.query_row(
            "SELECT count(*) FROM pending WHERE field=?1",
            [self.id],
            |row| row.get(0),
        )?)
    }

    /// Page by object so a missing input never blocks a later job.
    pub fn jobs(&self, after: &str) -> Result<Vec<Job>> {
        let mut stmt = self.db.prepare(
            "SELECT object,revision,size FROM pending
            WHERE field=?1 AND object>?2 ORDER BY object LIMIT 64",
        )?;
        Ok(stmt
            .query_map(params![self.id, after], |row| {
                Ok(Job {
                    key: Key {
                        object: row.get(0)?,
                        revision: row.get(1)?,
                    },
                    size: row.get::<_, i64>(2)? as u64,
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    pub fn artifact(&self, key: &Key, format: &str) -> Result<Option<Vec<u8>>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT data FROM artifacts
             WHERE field=?1 AND object=?2 AND revision=?3 AND format=?4",
        )?;
        Ok(stmt
            .query_row(params![self.id, key.object, key.revision, format], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Commit only if the job still refers to the staged revision.
    /// A cached value can be acknowledged without rewriting its artifact.
    pub fn finish(
        &mut self,
        key: Key,
        value: Value,
        artifact: Option<(&str, &[u8])>,
    ) -> Result<bool> {
        let tx = self.db.transaction()?;
        let claimed = tx.execute(
            "DELETE FROM pending WHERE field=?1 AND object=?2 AND revision=?3",
            params![self.id, key.object, key.revision],
        )?;
        if claimed == 0 {
            return Ok(false);
        }
        if let Some((format, data)) = artifact {
            tx.execute(
                "INSERT OR REPLACE INTO artifacts VALUES(?1,?2,?3,?4,?5)",
                params![self.id, key.object, key.revision, format, data],
            )?;
        }
        Self::write(&tx, self.id, self.kind, &[(key, value)])?;
        tx.commit()?;
        Ok(true)
    }
}

impl Index {
    /// Diff a *complete* inventory from a source without a change feed.
    /// Missing or failed scans must never be submitted as empty inventories.
    /// Supply the cursor observed before enumeration to reject racing updates.
    pub fn reconcile(
        &mut self,
        after: &str,
        next: &str,
        jobs: impl IntoIterator<Item = Job>,
    ) -> Result<()> {
        use std::collections::{HashMap, HashSet};
        ensure!(after != next, "expected a new cursor");
        let mut old = HashMap::new();
        let mut stmt = self.db.prepare(
            "SELECT object,revision FROM records WHERE field=?1
             UNION ALL SELECT object,revision FROM pending WHERE field=?1",
        )?;
        for row in stmt.query_map([self.id], key_pair)? {
            let (object, revision) = row?;
            old.insert(object, revision);
        }
        drop(stmt);
        let mut seen = HashSet::new();
        let mut changes = vec![];
        for job in jobs {
            ensure!(seen.insert(job.key.object.clone()), "duplicate object");
            if old.remove(&job.key.object).as_ref() != Some(&job.key.revision) {
                changes.push(Change::Refresh(job));
            }
        }
        changes.extend(old.into_keys().map(Change::Remove));
        self.stage(after, next, false, &changes)
    }
}

fn key_pair(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String)> {
    Ok((row.get(0)?, row.get(1)?))
}

impl Index {
    /// Find derived records whose optional artifact still needs extraction.
    pub fn without_artifact(&self, format: &str) -> Result<Vec<Key>> {
        let mut stmt = self.db.prepare(
            "SELECT r.object,r.revision FROM records r WHERE r.field=?1 AND NOT EXISTS
            (SELECT 1 FROM artifacts a WHERE a.field=r.field AND a.object=r.object
            AND a.revision=r.revision AND a.format=?2)",
        )?;
        Ok(stmt
            .query_map(params![self.id, format], |row| {
                Ok(Key {
                    object: row.get(0)?,
                    revision: row.get(1)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }
}
