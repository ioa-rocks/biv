CREATE TABLE IF NOT EXISTS fields (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source TEXT NOT NULL,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    UNIQUE(source, name)
);
CREATE TABLE IF NOT EXISTS records (
    id INTEGER PRIMARY KEY,
    field INTEGER NOT NULL REFERENCES fields ON DELETE CASCADE,
    object TEXT NOT NULL,
    revision TEXT NOT NULL,
    value TEXT,
    x REAL,
    y REAL,
    UNIQUE(field, object),
    CHECK ((x IS NULL) = (y IS NULL) AND (x IS NULL OR value IS NULL))
);
CREATE INDEX IF NOT EXISTS by_value ON records(field, value) WHERE value IS NOT NULL;
CREATE VIRTUAL TABLE IF NOT EXISTS points USING rtree(id, west, east, south, north);
CREATE TRIGGER IF NOT EXISTS insert_point AFTER INSERT ON records WHEN new.x IS NOT NULL BEGIN
    INSERT INTO points VALUES(new.id, new.x, new.x, new.y, new.y);
END;
CREATE TRIGGER IF NOT EXISTS delete_point AFTER DELETE ON records WHEN old.x IS NOT NULL BEGIN
    DELETE FROM points WHERE id=old.id;
END;

-- A cursor advances with the outstanding work, even when a particular
-- input cannot be read yet. Forgetting a field drops everything it owns.
CREATE TABLE IF NOT EXISTS progress (
    field INTEGER PRIMARY KEY REFERENCES fields ON DELETE CASCADE,
    cursor TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS pending (
    field INTEGER REFERENCES fields ON DELETE CASCADE,
    object TEXT NOT NULL, revision TEXT NOT NULL, size INTEGER NOT NULL,
    PRIMARY KEY(field,object)
);
CREATE TABLE IF NOT EXISTS artifacts (
    field INTEGER REFERENCES fields ON DELETE CASCADE,
    object TEXT NOT NULL, revision TEXT NOT NULL, format TEXT NOT NULL, data BLOB NOT NULL,
    PRIMARY KEY(field,object)
);

-- Only fields explicitly declared fulltext participate in token search.
-- Store content in records. FTS stores just the inverted index.
CREATE VIRTUAL TABLE IF NOT EXISTS terms USING fts5(value,content='');
CREATE TRIGGER IF NOT EXISTS index_terms AFTER INSERT ON records
WHEN new.value IS NOT NULL AND (SELECT kind FROM fields WHERE id=new.field)='fulltext'
BEGIN
    INSERT INTO terms(rowid,value) VALUES(new.id,new.value);
END;
CREATE TRIGGER IF NOT EXISTS remove_terms BEFORE DELETE ON records
WHEN old.value IS NOT NULL AND (SELECT kind FROM fields WHERE id=old.field)='fulltext'
BEGIN
    INSERT INTO terms(terms,rowid,value) VALUES('delete',old.id,old.value);
END;
-- Cascade deletion runs after the parent row has gone. Clear records
-- while the field kind is still available to the trigger above.
CREATE TRIGGER IF NOT EXISTS clear_records BEFORE DELETE ON fields BEGIN
    DELETE FROM records WHERE field=old.id;
END;
