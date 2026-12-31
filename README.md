<p align="center">
  <img src="Assets/maps-glass.svg" width="180" alt="apple-maps-cli icon">
</p>

# apple-maps-cli

Search Apple Maps, plan a route, and save or pin the exact place you found. The
`apple-maps` command uses native MapKit on macOS. No API key, current location,
or running Maps window is needed for search and directions.

```console
$ apple-maps search 'Calgary Tower' --limit 1
Calgary Tower  ·  I64BD068092775A82
  101 9 Ave SW, Calgary AB T2P 1J9, Canada
  51.044301, -114.063138
```

Use the Place ID to avoid picking another business with the same name.

```sh
apple-maps show I64BD068092775A82 --pretty
apple-maps directions --from id:I64BD068092775A82 --to 'Central Library, Calgary' --mode walking
apple-maps eta --from 'Calgary Tower' --to 'Calgary International Airport' --json
```

**These commands change Apple Maps.** On a supported Mac, they run without
clicks or a confirmation prompt. Changes may sync through iCloud.

```sh
apple-maps save I64BD068092775A82 --maps
apple-maps star I64BD068092775A82 --maps
apple-maps list favorites --maps
```

Native edits are experimental and use a private Apple model. See
[Apple Maps library](#apple-maps-library) for safeguards and limits.
Choose `--local` for the separate, offline CLI library.

## Install

Build with macOS 26 or newer, a current Rust toolchain with Cargo, Xcode with
the macOS 26 SDK or newer, and a valid Apple Development signing identity.
Native editing is gated to the MapsSync model tested on macOS 27.2.

```sh
make install
apple-maps doctor
apple-maps doctor --live
```

The installer puts the signed CLI in `~/.local/bin/apple-maps` and the signed
Swift bridge in `~/.local/libexec/apple-maps/apple-maps-bridge`. Put
`~/.local/bin` on `PATH`. Use `make install INSTALL_DIR=/usr/local/bin` to install
under a different prefix. Both executables use the same certificate. If
Keychain has multiple valid Apple Development identities, select one with
`make install SIGNING_IDENTITY=<SHA-1-fingerprint>`.

`doctor` checks the bridge and recognizes supported model versions without
reading the library or changing permissions. `--live` also resolves Calgary
Tower. Live MapKit requests require a network connection.

## Find and open places

```sh
apple-maps search 'coffee' --near 51.0443,-114.0631 --limit 3 --jsonl
apple-maps show I64BD068092775A82
apple-maps geocode '101 9 Ave SW, Calgary, AB'
apple-maps reverse 51.0443,-114.0631 --pretty
apple-maps open id:I64BD068092775A82
```

Search returns up to five results by default. Set `--limit` from 1 to 50.
`--near` biases the search toward a 20 km region. MapKit can return places
outside that region. Place IDs are optional in search and geocoding results.
Use a result with an ID for library actions. See Apple's
[Place ID guide](https://developer.apple.com/documentation/mapkit/identifying-unique-locations-with-place-ids).

`open` launches the Maps place card and can add a recent. It makes no promise
about saving or pinning. Only `open` and the optional manual handoff open Maps.

## Directions and ETA

```sh
apple-maps directions --from 51.0443,-114.0631 --to 'Calgary Zoo' --mode driving
apple-maps eta --from 'Calgary Tower' --to 'Central Library, Calgary' --mode transit
```

`--from`, `--to`, and `open` accept a quoted search, `LAT,LON`, or
`id:PLACE_ID`. Text selects the first match. Driving is the default.
Walking works for both commands. MapKit offers transit estimates only for
`eta` and availability varies by region. Directions include the first route's
instructions. Distances and durations in JSON use metres and seconds.

## Apple Maps library

| Command | Effect in Maps |
| --- | --- |
| `save ID --maps` | Adds a place to Saved Places without filing it in a Guide. |
| `star ID --maps` | Pins the place under Pinned. |
| `unstar ID --maps` | Unpins it and keeps a saved copy. |
| `remove ID --maps` | Removes an ordinary saved copy. A separate pin stays pinned. |
| `list saved --maps` | Lists saved places, including those filed in Guides. |
| `list favorites --maps` | Lists visible type-1 pins. Excludes special slots such as Home and Work. |
| `list guides --maps` | Lists Guides, the named collections you organize places into, with their members. |
| `list recents --maps` | Lists recent places, searches and routes. Some only expose coordinates or a generic label. |

The CLI uses **favorites** to mean pins. A Guide named Favorites is a separate
collection. Apple's [Guide documentation](https://support.apple.com/guide/maps/organize-places-with-custom-guides-mps23f9c5bb1/mac)
describes the distinction. The app may deduplicate or hide entries. The CLI
reports the records it can read. Lists default to 100 entries. Use `--limit`
from 1 to 10000. For Guides, the limit applies to collections.

### How automatic edits work

The Mac must already have a Maps library accessible to the terminal. macOS
may require Full Disk Access. The CLI never grants permissions or initializes
a missing native store. If access fails, the command exits with an error.

1. MapKit resolves the exact ID. The bridge requires an `I` followed by 16 hex
   digits. Apple's private MapsSync serializers prepare the place record for
   a saved place or pin. The bridge decodes it again and checks the public ID,
   numeric ID, name, coordinates and bytes before opening the store.
2. The [writer](native/MapsLibrary.swift) checks Apple's model checksum,
   required properties and store compatibility. It uses a single Core Data
   save with history tracking and remote notifications enabled. Migration
   is disabled. The CLI never executes SQL against the live Maps library.
3. A fresh fetch checks the requested state. A repeated save or star returns
   `alreadyPresent` and `changed: false`. Duplicate target records, incomplete
   records, conflicting locations and unsupported models fail closed. Removal
   refuses places with notes or Guide membership. If a command fails after a
   save, check the corresponding list before retrying.

**Verification covers the local store.** The integration is unofficial. Apple
can change the private APIs or data model. Tests used the installed macOS 27.2
model with temporary databases and public landmarks. Display in the live
Maps app and propagation to other devices remain unverified.

The [read-only reader](src/maps_sync.rs) snapshots the database and any
write-ahead log in a private temporary directory, rejects inconsistent copies,
queries the snapshot and removes it. `storeId` is a record UUID. Use the
`id` field for commands. `muid` is the unsigned place number as a decimal string.

### Optional manual handoff

If the private writer is unavailable, `apple-maps save ID --handoff` opens the
card for you to choose **Add**. For `star`, choose **Pin**. Unpinning and
removal also support a manual handoff. Add `--wait 60` to a save or star
handoff to check the corresponding list before opening, then poll for up to
60 seconds. The range is 1–300 seconds. With no number, `--wait` uses 60.
The CLI matches the numeric ID, or a matching name and coordinates within
0.00001° on both axes when the native ID is absent. A conflicting ID always
prevents a match. An unverified handoff returns `pending` and exit code 3.

## Separate local library

```sh
apple-maps save I64BD068092775A82 --local
apple-maps star I64BD068092775A82 --local
apple-maps list saved --local
apple-maps list favorites --local --jsonl
apple-maps unstar I64BD068092775A82 --local
apple-maps remove I64BD068092775A82 --local
```

`--local` only changes `~/Library/Application Support/apple-maps/places.sqlite3`.
Set `APPLE_MAPS_HOME` to use a different directory. Saving fetches the latest
MapKit details. Starring also saves a new place. Existing entries can be
starred, unstarred, listed and removed offline. Unstarring keeps the entry.
Removing it deletes both the saved entry and its star. There is no automatic
fallback between libraries.

## Output contract

Human-readable text is the default. Use `--json` for one compact object,
`--pretty` for indented JSON, or `--jsonl` for one compact object per result.
The equivalent `--format` choices are `text`, `json`, and `jsonl`.

```console
$ apple-maps reverse 51.0443,-114.0631 --pretty
{
  "command": "reverse",
  "places": [
    {
      "address": "Calgary Tower, 101 9 Ave SW, Calgary AB T2P 1J9, Canada",
      "latitude": 51.0442845,
      "longitude": -114.0631349,
      "name": "Calgary Tower",
      "url": "https://maps.apple.com/place?coordinate=51.0442845,-114.0631349"
    }
  ],
  "schemaVersion": 1,
  "source": "mapkit"
}
```

`apple-maps schema` prints the bundled [v1 JSON Schema](schema-v1.json).
JSONL retains the same envelope with one element in `places` or `items`.
An empty list produces zero lines. A route stays together with all steps.
Sources are `mapkit`, `mapsSync`, `handoff` and `local`. Missing optional
fields are omitted. Runtime errors go to stderr with `schemaVersion` and
`error` in machine formats. Usage errors print help text.

| Exit | Meaning |
| --- | --- |
| 0 | Success, including an already-present place |
| 1 | Runtime error or refused operation |
| 2 | Invalid arguments |
| 3 | Manual handoff pending |

## Development

Rust handles arguments, output, local storage and native listings. A signed
[Swift bridge](native/MapKitBridge.swift) handles MapKit and native edits.
The two exchange one JSON request and response over pipes.

```sh
make help
make ci
make check
make build
make smoke
make validate
make verify
```

`make check` runs formatting checks, Clippy, Rust and Swift tests, and offline
CLI tests. It requires Python 3, rustfmt, Clippy and the supported MapsSync
model. `make smoke` runs live Calgary requests. `make validate` uses
[uv](https://docs.astral.sh/uv/) to validate offline and live responses
against the schema. All library writes in these tests use disposable stores.
`make fixture` builds a separate signed test bridge that requires a synthetic
store path. See [the integration tests](tests/cli.py) for its use.
`make verify` checks installed signatures and runs the offline doctor.

### Continuous integration

[GitHub Actions](.github/workflows/ci.yml) runs `make ci` in one Ubuntu job
for code and build changes on `master` and pull requests targeting it.
Documentation and artwork alone skip CI. New runs cancel older ones on the
same ref. The job reuses Cargo builds for the same toolchain and dependencies.

The portable checks cover Rust formatting, Clippy, unit tests, Swift parsing
and formatting, and CLI tests with a simulated Maps bridge. Run `make check`
on a supported Mac for native compilation, signing and Core Data tests. No
signing credentials or personal Maps library are needed on GitHub.

### References

The native implementation builds on Cupertino's
[Maps research](https://github.com/mgcrea/cupertino/blob/main/docs/maps.md)
and [Core Data writer](https://github.com/mgcrea/cupertino/blob/main/apps/apple/Cupertino/StoreLane/MapsWriter.swift).
See [third-party notices](THIRD_PARTY_NOTICES.md).

## Icon assets

[SVG master](Assets/maps-glass.svg) · [Orca icon and rendering instructions](Assets/Orca/ProjectIcon/README.md)

## License

[MIT](LICENSE) © 2026 joelthecoder.
