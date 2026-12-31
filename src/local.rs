//! A private SQLite library independent of the Maps app and iCloud.

use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    fs,
    io::{ErrorKind, Read},
    os::unix::fs::DirBuilderExt,
    path::Path,
};
use tempfile::NamedTempFile;

const APP_ID: i32 = i32::from_be_bytes(*b"AMAP");

// Publish a fully initialized, owner-only file without replacing a concurrent first save.
fn initialize(path: &Path) -> Result<()> {
    let parent = parent_dir(path);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let tmp = NamedTempFile::new_in(parent)?;
    {
        let db = Connection::open_with_flags(tmp.path(), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.pragma_update(None, "application_id", APP_ID)?;
        db.pragma_update(None, "user_version", 1)?;
        db.execute_batch(
            "CREATE TABLE places (
                seq INTEGER PRIMARY KEY,
                id TEXT UNIQUE NOT NULL,
                data TEXT NOT NULL,
                favorite INTEGER NOT NULL
            )",
        )?;
    }
    match tmp.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn open(path: &Path, read_only: bool) -> Result<Connection> {
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    // /var and /tmp are symlinks on macOS. Resolve directories but reject file links.
    let path = parent_dir(path)
        .canonicalize()?
        .join(path.file_name().context("invalid library path")?);
    // Even opening an unrelated WAL database could create sidecars. Check SQLite's
    // application ID (header offset 68) before opening it and again on the connection.
    ensure!(
        path.symlink_metadata()?.is_file(),
        "local library must be a regular file"
    );
    let mut header = [0; 72];
    fs::File::open(&path)?
        .read_exact(&mut header)
        .context("invalid local library")?;
    ensure!(
        header[68..] == APP_ID.to_be_bytes(),
        "not an apple-maps local library"
    );
    let db = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    let app_id: i32 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    ensure!(app_id == APP_ID, "not an apple-maps local library");
    let version: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(version == 1, "unsupported local library version {version}");
    Ok(db)
}

fn decode(row: &rusqlite::Row<'_>) -> Result<Value> {
    let data: String = row.get(0)?;
    let favorite: bool = row.get(1)?;
    let mut place: Value = serde_json::from_str(&data).context("invalid saved place")?;
    ensure!(place.is_object(), "invalid saved place");
    place["favorite"] = json!(favorite);
    Ok(place)
}

fn lookup(db: &Connection, id: &str) -> Result<Option<Value>> {
    let mut stmt = db.prepare("SELECT data, favorite FROM places WHERE id = ?1")?;
    stmt.query([id])?.next()?.map(decode).transpose()
}

pub fn find(path: &Path, id: &str) -> Result<Option<Value>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    lookup(&open(path, true)?, id)
}

pub fn run(
    path: &Path,
    action: &str,
    place: Option<&Value>,
    id: Option<&str>,
    limit: usize,
) -> Result<Value> {
    let exists = path.try_exists()?;
    if matches!(action, "saved" | "favorites") {
        if !exists {
            return Ok(json!({"items":[]}));
        }
        let db = open(path, true)?;
        let mut stmt = db.prepare(
            "SELECT data, favorite FROM places WHERE (?1 = 0 OR favorite = 1)
             ORDER BY seq DESC LIMIT ?2",
        )?;
        let mut items = Vec::new();
        let mut rows = stmt.query(params![action == "favorites", i64::try_from(limit)?])?;
        while let Some(row) = rows.next()? {
            items.push(decode(row)?);
        }
        return Ok(json!({"items":items}));
    }

    let input = match action {
        "save" | "star" => Some(place.context("missing place")?),
        "unstar" | "remove" => None,
        _ => bail!("unknown local action {action}"),
    };
    let id = match input {
        Some(p) => p["id"].as_str(),
        None => id,
    }
    .filter(|s| !s.trim().is_empty())
    .context("a local place requires an Apple place ID")?;

    if !exists {
        ensure!(input.is_some(), "place {id} is not saved locally");
        initialize(path)?;
    }
    let mut db = open(path, false)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous = lookup(&tx, id)?;
    let (result, changed) = if let Some(p) = input {
        let favorite = action == "star" || previous.as_ref().is_some_and(|v| v["favorite"] == true);
        let mut result = p.clone();
        result
            .as_object_mut()
            .context("expected place")?
            .remove("favorite");
        let data = result.to_string();
        result["favorite"] = json!(favorite);
        let changed = previous.as_ref() != Some(&result);
        if changed {
            tx.execute(
                "INSERT INTO places (id, data, favorite) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET data = excluded.data, favorite = excluded.favorite",
                params![id, data, favorite],
            )?;
        }
        (result, changed)
    } else {
        let mut result = previous.with_context(|| format!("place {id} is not saved locally"))?;
        if action == "remove" {
            tx.execute("DELETE FROM places WHERE id = ?1", [id])?;
            (result, true)
        } else {
            let changed = tx.execute(
                "UPDATE places SET favorite = 0 WHERE id = ?1 AND favorite = 1",
                [id],
            )?;
            result["favorite"] = json!(false);
            (result, changed != 0)
        }
    };
    tx.commit()?;
    Ok(json!({"place":result,"changed":changed}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn place(id: &str) -> Value {
        json!({"id": id, "name":"Test Place", "latitude":1.0, "longitude":2.0})
    }

    #[test]
    fn offline_star_keeps_favorite_out_of_the_snapshot() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("library.db");
        assert!(find(&db, "A")?.is_none());
        run(&db, "save", Some(&place("A")), None, 1)?;
        let saved = find(&db, "A")?.unwrap();
        run(&db, "star", Some(&saved), None, 1)?;
        assert_eq!(find(&db, "A")?.unwrap()["favorite"], true);
        let raw: String =
            open(&db, true)?.query_row("SELECT data FROM places", [], |r| r.get(0))?;
        assert_eq!(serde_json::from_str::<Value>(&raw)?, place("A"));
        let link = tmp.path().join("symlink.db");
        std::os::unix::fs::symlink(&db, &link)?;
        assert!(run(&link, "remove", None, Some("A"), 1).is_err());
        assert!(find(&db, "A")?.is_some());
        Ok(())
    }

    #[test]
    fn save_star_unstar_remove() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("private/library.db");
        let act = |action| run(&db, action, Some(&place("A")), Some("A"), 10);
        assert_eq!(act("saved")?["items"], json!([]));
        assert!(act("remove").is_err());
        assert!(!db.exists());

        assert_eq!(act("save")?["place"]["favorite"], false);
        assert_eq!(db.metadata()?.permissions().mode() & 0o077, 0);
        assert_eq!(
            db.parent().unwrap().metadata()?.permissions().mode() & 0o077,
            0
        );
        assert_eq!(act("save")?["changed"], false);
        assert_eq!(act("star")?["changed"], true);
        assert_eq!(act("star")?["changed"], false);
        assert_eq!(act("save")?["place"]["favorite"], true);
        assert_eq!(act("favorites")?["items"], act("saved")?["items"]);
        assert_eq!(act("unstar")?["changed"], true);
        assert_eq!(act("unstar")?["changed"], false);
        assert_eq!(act("favorites")?["items"], json!([]));
        assert_eq!(act("saved")?["items"][0]["id"], "A");
        assert_eq!(act("remove")?["changed"], true);
        assert_eq!(act("saved")?["items"], json!([]));
        assert!(act("unstar").is_err());
        Ok(())
    }

    #[test]
    fn star_saves_and_filters_before_limiting() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("library.db");
        run(&db, "star", Some(&place("A")), None, 1)?;
        run(&db, "save", Some(&place("B")), None, 1)?;
        let mut update = place("A");
        update["name"] = json!("Updated");
        assert_eq!(run(&db, "save", Some(&update), None, 1)?["changed"], true);
        let saved = run(&db, "saved", None, None, 1)?;
        assert_eq!(saved["items"].as_array().unwrap().len(), 1);
        assert_eq!(saved["items"][0]["id"], "B");
        let favorites = run(&db, "favorites", None, None, 1)?;
        assert_eq!(favorites["items"][0]["name"], "Updated");
        run(&db, "remove", None, Some("A"), 1)?;
        assert_eq!(run(&db, "favorites", None, None, 1)?["items"], json!([]));
        Ok(())
    }

    #[test]
    fn refuses_missing_ids_and_unrelated_databases() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("other.db");
        assert!(run(&db, "save", Some(&place("")), None, 1).is_err());
        assert!(!db.exists());
        Connection::open(&db)?.execute_batch("CREATE TABLE places(data TEXT)")?;
        let before = fs::read(&db)?;
        assert!(run(&db, "save", Some(&place("A")), None, 1).is_err());
        assert_eq!(fs::read(&db)?, before);
        Ok(())
    }
}
