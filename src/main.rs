mod cli;
mod handoff;
mod local;
mod maps_sync;
mod output;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use cli::{Action, Change, Cli, Format};
use serde_json::{Value, json};
use std::{
    env,
    io::Write,
    path::PathBuf,
    process::{Command, ExitCode, Stdio},
    time::Duration,
};

fn library() -> Result<PathBuf> {
    let dir = match env::var_os("APPLE_MAPS_HOME") {
        Some(dir) => {
            ensure!(!dir.is_empty(), "APPLE_MAPS_HOME is empty");
            PathBuf::from(dir)
        }
        None => env::home_dir()
            .context("cannot locate home directory")?
            .join("Library/Application Support/apple-maps"),
    };
    Ok(dir.join("places.sqlite3"))
}

fn bridge(request: Value) -> Result<Value> {
    let exe = env::current_exe()?;
    let dir = exe.parent().context("cannot locate executable directory")?;
    let path = if dir.ends_with("target/release") {
        dir.join("apple-maps-bridge")
    } else {
        dir.join("../libexec/apple-maps/apple-maps-bridge")
    };
    let mut child = Command::new(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("cannot start MapKit bridge; run make install")?;
    let write = child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes());
    let out = child.wait_with_output()?;
    write.context("cannot send request to MapKit")?;
    let response: Value = serde_json::from_slice(&out.stdout)
        .with_context(|| format!("invalid MapKit response ({})", out.status))?;
    if let Some(error) = response["error"].as_str() {
        anyhow::bail!("MapKit: {error}");
    }
    ensure!(
        out.status.success() && response.is_object(),
        "MapKit bridge failed ({})",
        out.status
    );
    Ok(response)
}

fn lookup(id: &str) -> Result<Value> {
    let mut value = bridge(json!({"command":"show","query":id}))?;
    let place = value["places"][0].take();
    ensure!(
        place["id"] == id,
        "could not confirm exact Place ID; use show to check the current ID"
    );
    Ok(place)
}

fn change(action: &str, args: Change) -> Result<Value> {
    let id = args.id.trim();
    ensure!(!id.is_empty(), "missing Apple Place ID");
    if args.maps {
        let result = bridge(json!({"command":action,"query":id}))?;
        ensure!(
            result["place"]["id"] == id
                && matches!(
                    result["status"].as_str(),
                    Some("verified" | "alreadyPresent")
                ),
            "Unexpected native response. Check Maps before retrying."
        );
        return Ok(envelope(action, "mapsSync", result));
    }
    if args.handoff {
        let result = handoff::run(
            action,
            id,
            args.wait.map(Duration::from_secs),
            lookup,
            |id| {
                let mut response = bridge(json!({"command":"open","query":format!("id:{id}")}))?;
                ensure!(response["opened"] == true, "Maps did not open");
                Ok(response["place"].take())
            },
            |kind| maps_sync::list(kind, i64::MAX as usize),
        )?;
        return Ok(envelope(action, "handoff", result));
    }
    let path = library()?;
    let place = match action {
        "save" => Some(lookup(id)?),
        "star" => Some(match local::find(&path, id)? {
            Some(p) => p,
            None => lookup(id)?,
        }),
        _ => None,
    };
    let result = local::run(&path, action, place.as_ref(), Some(id), 0)?;
    Ok(envelope(action, "local", result))
}

fn envelope(command: &str, source: &str, mut body: Value) -> Value {
    body["schemaVersion"] = json!(1);
    body["command"] = json!(command);
    body["source"] = json!(source);
    body
}

fn execute(action: Action) -> Result<Value> {
    let request = match action {
        Action::Search { query, near, limit } => {
            json!({"command":"search","query":query,"near":near,"limit":limit})
        }
        Action::Show { id } => json!({"command":"show","query":id}),
        Action::Geocode { address } => json!({"command":"geocode","query":address}),
        Action::Reverse { coordinates } => json!({"command":"reverse","query":coordinates}),
        Action::Open { place } => json!({"command":"open","query":place}),
        Action::Directions(ref route) | Action::Eta(ref route) => {
            let command = if matches!(action, Action::Directions(_)) {
                "directions"
            } else {
                "eta"
            };
            json!({"command":command,"from":route.from,"to":route.to,"mode":route.mode})
        }
        Action::Doctor { live } => {
            let mut response = bridge(json!({"command":"doctor"}))?;
            ensure!(response["available"] == true, "MapKit unavailable");
            response["version"] = json!(env!("CARGO_PKG_VERSION"));
            if live {
                response["probe"] = lookup("I64BD068092775A82")?;
            }
            return Ok(envelope("doctor", "mapkit", response));
        }
        Action::List {
            kind, maps, limit, ..
        } => {
            let (source, mut body) = if maps {
                ("mapsSync", maps_sync::list(&kind, limit as usize)?)
            } else {
                ensure!(
                    matches!(kind.as_str(), "saved" | "favorites"),
                    "Guides and recents require --maps"
                );
                (
                    "local",
                    local::run(&library()?, &kind, None, None, limit as usize)?,
                )
            };
            body["kind"] = json!(kind);
            return Ok(envelope("list", source, body));
        }
        Action::Save(change_args) => return change("save", change_args),
        Action::Star(change_args) => return change("star", change_args),
        Action::Unstar(change_args) => return change("unstar", change_args),
        Action::Remove(change_args) => return change("remove", change_args),
        Action::Schema => return Ok(serde_json::from_str(include_str!("../schema-v1.json"))?),
    };
    let body = bridge(request.clone())?;
    Ok(envelope(
        request["command"].as_str().unwrap(),
        "mapkit",
        body,
    ))
}

fn main() -> ExitCode {
    let args = Cli::parse();
    // Global flags can be given on opposite sides of the subcommand.
    if [args.format.is_some(), args.json, args.jsonl]
        .into_iter()
        .filter(|set| *set)
        .count()
        > 1
    {
        eprintln!("Choose one of --format, --json or --jsonl");
        return ExitCode::from(2);
    }
    let format = args.format.unwrap_or(if args.jsonl {
        Format::Jsonl
    } else if args.json || args.pretty || matches!(args.command, Action::Schema) {
        Format::Json
    } else {
        Format::Text
    });
    if args.pretty && format != Format::Json {
        eprintln!("--pretty requires JSON output");
        return ExitCode::from(2);
    }
    let result = execute(args.command).and_then(|value| {
        if let Err(error) = output::write(&value, format, args.pretty, std::io::stdout().lock())
            && error.kind() != std::io::ErrorKind::BrokenPipe
        {
            return Err(error.into());
        }
        Ok(if value["status"] == "pending" {
            ExitCode::from(3)
        } else {
            ExitCode::SUCCESS
        })
    });
    match result {
        Ok(status) => status,
        Err(e) => {
            let message = format!("{e:#}");
            if format == Format::Text {
                eprintln!("apple-maps: {message}");
            } else {
                eprintln!("{}", json!({"schemaVersion":1,"error":message}));
            }
            ExitCode::FAILURE
        }
    }
}
