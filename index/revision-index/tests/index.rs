use anyhow::Result;
use revision_index::{Index, Key, Kind, Query, Value};

fn key(rev: &str) -> Key {
    Key {
        object: "item".into(),
        revision: rev.into(),
    }
}

#[test]
fn scopes_revisions_and_forgetting() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("index");
    let open = |scope, enable| Index::open(&path, scope, "title.v1", Kind::Text, enable);
    assert!(open("a", false)?.is_none());
    assert!(!path.exists());
    let mut a = open("a", true)?.unwrap();
    let b = open("b", true)?.unwrap();
    let text = Value::Text("sea".into());
    a.put(&[(key("1"), text.clone())])?;
    assert_eq!(a.search(Query::Equals("sea"))?, vec![key("1")]);
    assert!(b.search(Query::Equals("sea"))?.is_empty());
    assert_eq!(a.get(&key("2"))?, None);
    assert!(Index::open(&path, "a", "title.v1", Kind::Point, true).is_err());
    a.put(&[(key("2"), Value::Missing)])?;
    assert_eq!(a.get(&key("2"))?, Some(Value::Missing));
    assert!(a.search(Query::Equals("sea"))?.is_empty());
    open("a", false)?.unwrap().forget()?;
    let fresh = open("a", true)?.unwrap();
    assert!(a.put(&[(key("3"), text)]).is_err());
    assert_eq!(fresh.get(&key("2"))?, None);
    assert_eq!(fresh.get(&key("3"))?, None);
    Ok(())
}

#[test]
fn point_bounds_are_exact_and_batches_atomic() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut idx =
        Index::open(&dir.path().join("index"), "a", "gps.v1", Kind::Point, true)?.unwrap();
    let x = 151.123456789;
    let bounds = |east| Query::Rectangle {
        west: 150.,
        east,
        south: -34.,
        north: -33.5,
    };
    idx.put(&[(key("1"), Value::Point { x, y: -33.5 })])?;
    assert!(idx.search(bounds(x - 1e-9))?.is_empty());
    assert!(
        idx.put(&[
            (key("2"), Value::Missing),
            (key("3"), Value::Text("bad".into()))
        ])
        .is_err()
    );
    assert_eq!(idx.search(bounds(x))?, vec![key("1")]);
    assert!(idx.search(bounds(f64::NAN)).is_err());
    idx.put(&[(key("2"), Value::Missing)])?;
    assert!(idx.search(bounds(x))?.is_empty());
    Ok(())
}

#[test]
fn pending_work_survives_restart_and_old_jobs_cannot_publish() -> Result<()> {
    use revision_index::{Change, Job};
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("worker");
    let open = || {
        Ok::<_, anyhow::Error>(Index::open(&db, "bucket", "tags.v1", Kind::Text, true)?.unwrap())
    };
    let job = |r| {
        Change::Refresh(Job {
            key: key(r),
            size: 12,
        })
    };
    let mut idx = open()?;
    idx.stage("", "page1", false, &[job("old")])?;
    drop(idx);
    let mut idx = open()?;
    assert_eq!(idx.cursor()?, "page1");
    let old = idx.jobs("")?.pop().unwrap();
    assert!(idx.stage("", "page2", false, &[]).is_err());
    idx.stage("page1", "page2", false, &[job("new")])?;
    assert!(!idx.finish(old.key, Value::Missing, None)?);
    let fmt = "format.v1";
    assert!(idx.finish(
        key("new"),
        Value::Text("sea".into()),
        Some((fmt, b"result"))
    )?);
    assert!(!idx.finish(key("new"), Value::Missing, None)?);
    assert_eq!(idx.artifact(&key("new"), fmt)?.unwrap(), b"result");
    idx.stage("page2", "page3", false, &[Change::Remove("item".into())])?;
    assert!(idx.artifact(&key("new"), fmt)?.is_none());
    assert!(idx.get(&key("new"))?.is_none());
    idx.stage("page3", "page4", false, &[job("retry")])?;
    idx.stage("page4", "new-source", true, &[])?;
    assert!(idx.jobs("")?.is_empty());
    idx.forget()?;
    assert_eq!(open()?.cursor()?, "");
    Ok(())
}

#[test]
fn document_postings_follow_revisions_scope_and_deletion() -> Result<()> {
    use revision_index::Job;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("documents");
    let open =
        |source| Index::open(&path, source, "body.v1", Kind::FullText, true).map(Option::unwrap);
    let mut notes = open("notes")?;
    let mut other = open("inbox")?;
    let phrase = Query::Match("\"summer holiday\"");
    notes.put(&[(key("1"), Value::Text("Summer holiday at sea".into()))])?;
    other.put(&[(key("1"), Value::Text("work".into()))])?;
    assert_eq!(notes.search(phrase)?, [key("1")]);
    assert!(other.search(Query::Match("summer"))?.is_empty());
    let job = |r| Job {
        key: key(r),
        size: 42,
    };
    notes.reconcile("", "1", [job("1")])?;
    assert!(notes.jobs("")?.is_empty());
    notes.reconcile("1", "2", [job("2")])?;
    assert!(notes.search(Query::Match("summer"))?.is_empty());
    assert!(notes.finish(key("2"), Value::Text("snow falling".into()), None)?);
    assert_eq!(notes.search(Query::Match("snow AND fall*"))?, [key("2")]);
    notes.reconcile("2", "3", [])?;
    assert!(notes.search(Query::Match("snow"))?.is_empty());
    other.forget()?;
    let mut fresh = open("inbox")?;
    fresh.put(&[(key("3"), Value::Text("new".into()))])?;
    assert!(fresh.search(Query::Match("work"))?.is_empty());
    Ok(())
}
