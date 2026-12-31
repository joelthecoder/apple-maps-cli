//! Read the MapsSync layout documented by mgcrea/cupertino (docs/maps.md).
//! SQLite never opens the source. Even a read-only connection can touch -shm,
//! while immutable mode can omit uncheckpointed WAL transactions.
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags, Row};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

const STORE: &str = "Library/Containers/com.apple.Maps/Data/Maps/MapsSync_0.0.1";

pub fn list(kind: &str, limit: usize) -> Result<Value> {
    let home = PathBuf::from(std::env::var_os("HOME").context("missing HOME")?);
    ensure!(home.is_absolute(), "expected absolute HOME");
    let path = home.join(STORE);
    // A concurrent Maps save may race the snapshot. Always retry with a fresh directory.
    for _ in 0..2 {
        match read(&path, kind, limit) {
            Err(e) if e.is::<SnapshotChanged>() => {
                std::thread::sleep(std::time::Duration::from_millis(80))
            }
            result => return result,
        }
    }
    read(&path, kind, limit)
}

fn fingerprint(path: &Path) -> Result<Option<(u64, u64, i64, i64)>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    let m = path.symlink_metadata()?;
    ensure!(m.is_file(), "expected a regular MapsSync file");
    Ok(Some((m.ino(), m.len(), m.mtime(), m.mtime_nsec())))
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

#[derive(Debug)]
struct SnapshotChanged;

impl std::fmt::Display for SnapshotChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MapsSync changed while reading; retry")
    }
}
impl std::error::Error for SnapshotChanged {}

fn snapshot(source: &Path, copy: &Path) -> Result<()> {
    let wal = sidecar(source, "-wal");
    let journal = sidecar(source, "-journal");
    let state = || -> Result<_> {
        ensure!(
            !journal.try_exists()?,
            "MapsSync has a journal; try again after Maps closes"
        );
        Ok((fingerprint(source)?, fingerprint(&wal)?))
    };
    let before = state()?;
    ensure!(before.0.is_some(), "MapsSync_0.0.1 was not found");
    fs::copy(source, copy)?;
    if before.1.is_some() {
        fs::copy(&wal, sidecar(copy, "-wal"))?;
    }
    ensure!(before == state()?, SnapshotChanged);
    Ok(())
}

fn read(source: &Path, kind: &str, limit: usize) -> Result<Value> {
    let dir = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let path = dir.path().join("MapsSync_0.0.1");
    snapshot(source, &path)
        .context("cannot snapshot Apple Maps data (your terminal may need Full Disk Access)")?;
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA temp_store=MEMORY")?;
    let items = query(&db, kind, limit).context("cannot read this MapsSync database layout")?;
    drop(db);
    dir.close()?;
    Ok(json!({"items":items}))
}

fn store_id(row: &Row<'_>, value: &mut Value) -> rusqlite::Result<()> {
    // Core Data UUIDs identify records here, not public MapKit place IDs.
    let id: String = row.get(0)?;
    if id.len() == 32 {
        value["storeId"] = json!(format!(
            "{}-{}-{}-{}-{}",
            &id[..8],
            &id[8..12],
            &id[12..16],
            &id[16..20],
            &id[20..]
        ));
    }
    Ok(())
}

fn place(row: &Row<'_>) -> rusqlite::Result<Value> {
    let name: Option<String> = row.get(1)?;
    let address: Option<String> = row.get(2)?;
    let coords = row
        .get::<_, Option<f64>>(3)?
        .zip(row.get::<_, Option<f64>>(4)?)
        .or(row
            .get::<_, Option<f64>>(5)?
            .zip(row.get::<_, Option<f64>>(6)?))
        .filter(|(lat, lon)| lat.abs() <= 90.0 && lon.abs() <= 180.0);
    let mut item = json!({});
    store_id(row, &mut item)?;
    if let Some(muid) = row.get::<_, Option<i64>>(7)?.filter(|&n| n != 0) {
        item["muid"] = json!((muid as u64).to_string());
        item["id"] = json!(format!("I{:016X}", muid as u64));
    }
    if let Some((lat, lon)) = coords {
        item["latitude"] = json!(lat);
        item["longitude"] = json!(lon);
    }
    if let Some(addr) = &address {
        item["address"] = json!(addr);
    }
    let name = name
        .or(address)
        .or_else(|| coords.map(|(lat, lon)| format!("{lat:.5}, {lon:.5}")))
        .unwrap_or_else(|| "Unnamed place".into());
    item["name"] = json!(name);
    Ok(item)
}

const PLACE: &str = "
    SELECT hex(p.ZIDENTIFIER), coalesce(nullif(p.ZCUSTOMNAME,''), nullif(p.ZMAPITEMNAME,'')),
           nullif(p.ZMAPITEMADDRESS,''), p.ZLATITUDE, p.ZLONGITUDE, m.ZLATITUDE, m.ZLONGITUDE, p.ZMUID";

const RECENTS: &str = "
    SELECT hex(p.ZIDENTIFIER),
           coalesce(nullif(p.ZCUSTOMNAME,''), nullif(p.ZQUERY,''), nullif(p.ZLOCATIONDISPLAY,''),
               CASE k.Z_NAME
                 WHEN 'HistoryDirectionsItem' THEN 'Directions'
                 WHEN 'HistoryEvDirectionsItem' THEN 'EV directions'
                 WHEN 'HistoryMultiPointRoute' THEN 'Multi-stop route'
                 WHEN 'HistoryTransitItem' THEN 'Transit'
                 WHEN 'HistoryRideShareItem' THEN 'Ride'
                 WHEN 'HistoryCuratedCollection' THEN 'Guide'
               END),
           NULL, p.ZLATITUDE1, p.ZLONGITUDE1, p.ZLATITUDE, p.ZLONGITUDE,
           CASE WHEN k.Z_NAME = 'HistoryPlaceItem' THEN p.ZMUID1 END
      FROM ZHISTORYITEM p LEFT JOIN Z_PRIMARYKEY k ON p.Z_ENT = k.Z_ENT
     ORDER BY p.ZMODIFICATIONTIME DESC, p.Z_PK DESC LIMIT ?";

fn entity(db: &Connection, name: &str) -> Result<i64> {
    Ok(db.query_row(
        "SELECT Z_ENT FROM Z_PRIMARYKEY WHERE Z_NAME = ?",
        [name],
        |r| r.get(0),
    )?)
}

fn query(db: &Connection, kind: &str, limit: usize) -> Result<Vec<Value>> {
    let sql = match kind {
        "saved" => format!(
            "{PLACE} FROM ZCOLLECTIONITEM p
            LEFT JOIN ZMIXINMAPITEM m ON m.Z_PK=p.ZMAPITEM
            WHERE p.Z_ENT={} ORDER BY p.ZMODIFICATIONTIME DESC, p.Z_PK DESC LIMIT ?",
            entity(db, "CollectionPlaceItem")?
        ),
        "favorites" => format!(
            "{PLACE} FROM ZFAVORITEITEM p
            LEFT JOIN ZMIXINMAPITEM m ON m.Z_PK=p.ZMAPITEM
            WHERE p.ZTYPE=1 AND ifnull(p.ZHIDDEN,0)=0
            ORDER BY p.ZPOSITIONINDEX, p.Z_PK LIMIT ?"
        ),
        "guides" => return guides(db, limit),
        "recents" => RECENTS.into(),
        _ => bail!("unknown MapsSync list"),
    };
    Ok(db
        .prepare(&sql)?
        .query_map([i64::try_from(limit)?], place)?
        .collect::<rusqlite::Result<_>>()?)
}

fn guides(db: &Connection, limit: usize) -> Result<Vec<Value>> {
    // Core Data embeds entity ordinals (6/7 or 7/8, depending on OS) in
    // many-to-many relationships. Only integers are substituted into SQL.
    let g = entity(db, "Collection")?;
    let i = entity(db, "CollectionItem")?;
    let mut members = db.prepare(&format!(
        "{PLACE} FROM Z_{g}PLACES j
        JOIN ZCOLLECTIONITEM p ON p.Z_PK=j.Z_{i}PLACES
        LEFT JOIN ZMIXINMAPITEM m ON m.Z_PK=p.ZMAPITEM
        WHERE j.Z_{g}COLLECTIONS=? ORDER BY p.ZPOSITIONINDEX,p.Z_PK"
    ))?;
    let mut stmt = db.prepare(
        "SELECT hex(ZIDENTIFIER), ifnull(ZTITLE,'Untitled Guide'), ZPLACESCOUNT, Z_PK
        FROM ZCOLLECTION ORDER BY ZMODIFICATIONTIME DESC,Z_PK DESC LIMIT ?",
    )?;
    let mut rows = stmt.query([i64::try_from(limit)?])?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        let mut guide = json!({"name": row.get::<_,String>(1)?});
        store_id(row, &mut guide)?;
        let count = usize::try_from(row.get::<_, i64>(2)?)?;
        let places = members
            .query_map([row.get::<_, i64>(3)?], place)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(
            places.len() == count,
            "inconsistent Maps Guide membership count"
        );
        guide["placesCount"] = json!(count);
        guide["places"] = Value::Array(places);
        items.push(guide);
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_uncheckpointed_pins_without_touching_sidecars() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test-db");
        let db = Connection::open(&path)?;
        db.execute_batch("
            PRAGMA journal_mode=WAL;
            CREATE TABLE ZFAVORITEITEM(Z_PK, ZIDENTIFIER, ZCUSTOMNAME, ZMAPITEMNAME, ZMAPITEMADDRESS,
              ZLATITUDE, ZLONGITUDE, ZMAPITEM, ZMUID, ZHIDDEN, ZTYPE, ZPOSITIONINDEX);
            CREATE TABLE ZMIXINMAPITEM(Z_PK, ZLATITUDE, ZLONGITUDE);
            INSERT INTO ZMIXINMAPITEM VALUES(1,51.04,-114.07);
            INSERT INTO ZFAVORITEITEM VALUES
              (1, X'00000000111122223333444444444444', 'Pin', 'Tower', 'Canada', NULL, NULL, 1,-1,0,1,3),
              (2, NULL, NULL, 'Hidden', NULL, 1,2, NULL,0,1,1,2),
              (3, NULL, NULL, 'Slot', NULL, 1,2, NULL,0,0,2,1);")?;
        let bytes = || ["", "-wal", "-shm"].map(|suffix| fs::read(sidecar(&path, suffix)).unwrap());
        let before = bytes();
        let pins = read(&path, "favorites", 5)?;
        assert_eq!(
            pins,
            json!({"items":[{
                "storeId":"00000000-1111-2222-3333-444444444444",
                "name":"Pin","address":"Canada","latitude":51.04,"longitude":-114.07,
                "muid": "18446744073709551615", "id":"IFFFFFFFFFFFFFFFF"
            }]})
        );
        assert_eq!(bytes(), before);
        Ok(())
    }

    #[test]
    fn library_includes_filed_and_unfiled_places_and_checks_guide_counts() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("
            CREATE TABLE Z_PRIMARYKEY(Z_ENT,Z_NAME);
            INSERT INTO Z_PRIMARYKEY VALUES (7,'Collection'),(8,'CollectionItem'),(9,'CollectionPlaceItem');
            CREATE TABLE ZCOLLECTION(Z_PK, ZIDENTIFIER, ZTITLE, ZPLACESCOUNT, ZMODIFICATIONTIME);
            INSERT INTO ZCOLLECTION VALUES (4, NULL,'Trips',1,0);
            CREATE TABLE Z_7PLACES(Z_7COLLECTIONS, Z_8PLACES);
            INSERT INTO Z_7PLACES VALUES (4,1);
            CREATE TABLE ZMIXINMAPITEM(Z_PK, ZLATITUDE, ZLONGITUDE);
            CREATE TABLE ZCOLLECTIONITEM(Z_PK, ZIDENTIFIER, ZCUSTOMNAME, ZMAPITEMNAME, ZMAPITEMADDRESS,
               ZLATITUDE, ZLONGITUDE, ZMAPITEM, ZMUID, Z_ENT, ZPOSITIONINDEX, ZMODIFICATIONTIME);
            INSERT INTO ZCOLLECTIONITEM VALUES
              (1,NULL,NULL,'Tower',NULL,1,2,NULL,0,9,1,1),
              (2,NULL,NULL,'Beach',NULL,3,4,NULL,NULL,9,2,2),
              (3,NULL,NULL,'Transit',NULL,NULL,NULL,NULL,NULL,10,3,3);")?;
        let saved = query(&db, "saved", 10)?;
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0]["name"], "Beach");
        assert_eq!(
            saved[1],
            json!({"name":"Tower","latitude":1.0,"longitude":2.0})
        );
        assert_eq!(
            query(&db, "guides", 1)?,
            vec![json!({"name":"Trips","placesCount":1,"places":[saved[1]]})]
        );
        db.execute("UPDATE ZCOLLECTION SET ZPLACESCOUNT=2", [])?;
        assert!(query(&db, "guides", 1).is_err());
        Ok(())
    }

    #[test]
    fn history_uses_matching_coordinate_pairs_and_respects_limit() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "
            CREATE TABLE Z_PRIMARYKEY(Z_ENT,Z_NAME);
            CREATE TABLE ZHISTORYITEM(Z_PK,Z_ENT,ZIDENTIFIER,ZCUSTOMNAME,ZQUERY,ZLOCATIONDISPLAY,
              ZLATITUDE1,ZLONGITUDE1,ZLATITUDE,ZLONGITUDE,ZMODIFICATIONTIME,ZMUID1);
            INSERT INTO Z_PRIMARYKEY VALUES(1,'HistoryPlaceItem');
            INSERT INTO ZHISTORYITEM VALUES
              (1,0,NULL,NULL,'Older',NULL,NULL,NULL,NULL,NULL,0,NULL),
              (2,1,NULL,NULL,NULL,NULL,5,NULL,3,4,1,42),
              (3,0,NULL,NULL,'Search',NULL,1,2,NULL,NULL,2,0);",
        )?;
        assert_eq!(
            query(&db, "recents", 2)?,
            vec![
                json!({"name":"Search","latitude":1.0,"longitude":2.0}),
                json!({"name":"3.00000, 4.00000","latitude":3.0,"longitude":4.0,"id":"I000000000000002A","muid":"42"})
            ]
        );
        Ok(())
    }

    #[test]
    fn rejects_missing_and_unsupported_stores() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("missing");
        assert!(read(&path, "saved", 1).is_err());
        assert!(!path.exists());
        fs::write(&path, b"not a sqlite store")?;
        assert!(read(&path, "saved", 1).is_err());
        Ok(())
    }
}
