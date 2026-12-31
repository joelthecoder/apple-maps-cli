"""Black-box checks of the CLI. No live library or Maps UI."""
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile

BIN = Path(sys.argv[1]).resolve()
SCHEMA = json.loads(Path("schema-v1.json").read_text())
ID = "I000000000000002A"


def run(*args, code=0):
    result = subprocess.run(
        [BIN, *args], text=True, capture_output=True, timeout=55, check=False
    )
    assert result.returncode == code, (args, result.returncode, result.stderr)
    return result.stdout if code in (0, 3) else result.stderr


def record(*args, code=0):
    obj = json.loads(run(*args, "--json", code=code))
    assert obj["schemaVersion"] == 1
    if "--validate" in sys.argv:
        import jsonschema
        jsonschema.validate(obj, SCHEMA)
    return obj


def smoke():
    tower = "I64BD068092775A82"
    assert record("doctor", "--live")["probe"]["id"] == tower
    found = record("search", "Calgary Tower", "--near", "51.044,-114.063", "--limit", "1")
    assert found["places"][0]["id"] == tower
    assert record("show", tower)["places"][0]["id"] == tower
    assert record("geocode", "101 9 Ave SW, Calgary, AB")["places"]
    assert record("reverse", "51.0443,-114.0631")["places"]
    route = ["--from", "id:" + tower, "--to", "Central Library, Calgary"]
    assert record("directions", *route, "--mode", "walking")["steps"]
    assert record("eta", *route)["durationSeconds"] > 0
    print("Live Calgary search, lookup, geocoding, reverse, directions and ETA passed.")


def sandbox(home):
    global BIN
    os.environ.update(HOME=str(home), APPLE_MAPS_HOME=str(home / "local"))
    os.environ.pop("FIXTURE_EVENT", None)
    cli = home / "bin/apple-maps"
    cli.parent.mkdir()
    shutil.copy2(BIN, cli)
    BIN = cli
    # Stand in for the app with synthetic rows and a private test prefix.
    bridge = home / "libexec/apple-maps/apple-maps-bridge"
    bridge.parent.mkdir(parents=True)
    bridge.write_text("""#!/usr/bin/env python3
import sys, json, os, sqlite3
request = json.load(sys.stdin)
place = dict(id="I000000000000002A", name="Fixture", latitude=5.0, longitude=1.0)
if request["command"] == "show":
    assert request["query"] == place["id"]
    print(json.dumps(dict(places=[place])))
else:
    assert request == {"command":"open", "query":"id:" + place["id"]}
    event = os.environ.get("FIXTURE_EVENT")
    if event:
        with sqlite3.connect(os.environ["FIXTURE_DB"]) as connection:
            connection.execute(event)
    print(json.dumps(dict(opened=True, place=place)))
""")
    bridge.chmod(0o700)
    assert not record("list", "--local")["items"]
    assert record("save", ID, "--local")["changed"]
    assert not record("save", ID, "--local")["changed"]
    assert record("star", ID, "--local")["place"]["favorite"]
    assert record("list", "favorites", "--local")["items"][0]["id"] == ID
    assert "★" in run("list", "--local")
    assert json.loads(run("--jsonl", "list", "--local"))["kind"] == "saved"
    assert not record("unstar", ID, "--local")["place"]["favorite"]
    assert record("remove", ID, "--local")["changed"]
    assert run("list", "--local", "--format", "jsonl") == ""
    assert record("remove", ID, "--local", code=1)["error"]
    assert record("open", "id:" + ID)["opened"]
    assert record("save", ID, "--handoff", code=3)["status"] == "pending"
    assert record("star", ID, "--handoff", "--wait", code=1)["error"]

    db = home / "Library/Containers/com.apple.Maps/Data/Maps/MapsSync_0.0.1"
    db.parent.mkdir(parents=True)
    os.environ["FIXTURE_DB"] = str(db)
    with sqlite3.connect(db) as conn:
        conn.executescript("""
        CREATE TABLE Z_PRIMARYKEY(Z_ENT, Z_NAME);
        INSERT INTO Z_PRIMARYKEY VALUES(9,'CollectionPlaceItem');
        CREATE TABLE ZMIXINMAPITEM(Z_PK, ZLATITUDE, ZLONGITUDE);
        CREATE TABLE ZCOLLECTIONITEM(Z_PK, Z_ENT, ZIDENTIFIER, ZCUSTOMNAME, ZMAPITEMNAME,
          ZMAPITEMADDRESS, ZLATITUDE, ZLONGITUDE, ZMUID, ZMAPITEM, ZMODIFICATIONTIME);
        CREATE TABLE ZFAVORITEITEM(Z_PK, ZIDENTIFIER, ZCUSTOMNAME, ZMAPITEMNAME, ZMAPITEMADDRESS,
          ZLATITUDE, ZLONGITUDE, ZMUID, ZMAPITEM, ZTYPE, ZHIDDEN, ZPOSITIONINDEX);
        """)
    wait = [ID, "--handoff", "--wait", "1"]
    os.environ["FIXTURE_EVENT"] = "INSERT INTO ZCOLLECTIONITEM(Z_ENT,ZMUID) VALUES(9,42)"
    assert record("save", *wait)["status"] == "verified"
    del os.environ["FIXTURE_EVENT"]
    assert record("save", *wait)["status"] == "alreadyPresent"
    assert record("star", *wait, code=3)["status"] == "pending"
    os.environ["FIXTURE_EVENT"] = (
        "INSERT INTO ZFAVORITEITEM(ZTYPE,ZMAPITEMNAME,ZLATITUDE,ZLONGITUDE)"
        " VALUES(1,'Fixture',5,1)"
    )
    assert record("star", *wait)["matchedBy"] == "nameAndCoordinates"
    assert record("list", "favorites", "--maps")["items"][0]["name"] == "Fixture"
    assert not record("list", "--local")["items"]


def native(live):
    global BIN
    BIN = Path("target/fixture/bin/apple-maps").resolve()
    with tempfile.TemporaryDirectory(dir=Path("target").resolve()) as home:
        path = Path(home) / "Library/Containers/com.apple.Maps/Data/Maps/MapsSync_0.0.1"
        path.parent.mkdir(parents=True)
        subprocess.run(["target/maps-library-tests", path], check=True)
        os.environ.update(HOME=home, APPLE_MAPS_FIXTURE_STORE=str(path))
        os.environ.pop("APPLE_MAPS_FIXTURE_COORDINATE", None)
        if not live:
            os.environ["APPLE_MAPS_FIXTURE_COORDINATE"] = "51.044,-114.063"
        place_id = "I64BD068092775A82" if live else ID

        def listing(kind):
            return record("list", kind, "--maps")["items"]

        assert listing("recents")[0]["id"] == ID
        assert not listing("saved") and not listing("favorites") and not listing("guides")
        for action, kind in (("save", "saved"), ("star", "favorites")):
            result = record(action, place_id, "--maps")
            assert result["source"] == "mapsSync" and result["status"] == "verified"
            assert result["changed"] and listing(kind)[0]["id"] == place_id
            assert record(action, place_id, "--maps")["status"] == "alreadyPresent"
            assert len(listing(kind)) == 1
        assert record("unstar", place_id, "--maps")["changed"]
        assert not listing("favorites") and listing("saved")[0]["id"] == place_id
        assert record("remove", place_id, "--maps")["changed"]
        assert not listing("saved") and len(listing("recents")) == 1
        print("Verified native actions and listings against a disposable Core Data store.")


def check(portable):
    assert json.loads(run("schema")) == SCHEMA
    if not portable:
        assert record("doctor")["available"]
        assert json.loads(run("doctor", "--pretty"))["source"] == "mapkit"
        assert record("reverse", "91,0", code=1)["error"]
    for command in ("search show geocode reverse directions eta open save star "
                    "unstar remove list doctor schema").split():
        assert "Usage:" in run(command, "--help")
    with tempfile.TemporaryDirectory() as root:
        sandbox(Path(root))
        for args in (["--json", "doctor", "--jsonl"], ["star", ID], ["save", ID, "--local", "--handoff"],
                     ["list", "--maps", "--local"], ["list"], ["save", ID, "--local", "--wait"],
                     ["save", ID, "--handoff", "--wait", "301"], ["doctor", "--jsonl", "--pretty"]):
            run(*args, code=2)
    print("Offline CLI, output, local library and synthetic Apple Maps handoff passed.")


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Remove PYTHONOPTIMIZE to run assertions")
    portable = "--portable" in sys.argv
    if "--live" in sys.argv:
        smoke()
    else:
        check(portable)
    if not portable:
        native("--live" in sys.argv)
