//! The user makes the change in Maps. Only the corresponding MapsSync list
//! can turn a pending handoff into a confirmed result.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn match_by(place: &Value, row: &Value) -> Option<&'static str> {
    let id = place["id"].as_str()?;
    if let Some(muid) = row["muid"].as_str() {
        // Known POI identifiers encode the unsigned Maps ID in hexadecimal.
        // Never use proximity to override a conflicting identity.
        let expected = u64::from_str_radix(id.strip_prefix('I')?, 16).ok()?;
        return (expected == muid.parse::<u64>().ok()?).then_some("muid");
    }
    let name = place["name"].as_str()?.trim();
    if name.is_empty() || !name.eq_ignore_ascii_case(row["name"].as_str()?.trim()) {
        return None;
    }
    for field in ["latitude", "longitude"] {
        if (place[field].as_f64()? - row[field].as_f64()?).abs() > 0.00001 {
            return None;
        }
    }
    Some("nameAndCoordinates")
}

pub fn run(
    action: &str,
    id: &str,
    wait: Option<Duration>,
    lookup: impl FnOnce(&str) -> Result<Value>,
    open: impl FnOnce(&str) -> Result<Value>,
    mut list: impl FnMut(&str) -> Result<Value>,
) -> Result<Value> {
    let (kind, instruction) = match action {
        "save" => (
            "saved",
            "Choose Add on the place card to save it to Saved Places.",
        ),
        "star" => (
            "favorites",
            "Choose Pin on the place card and confirm it under Pinned.",
        ),
        "unstar" => ("favorites", "Unpin this place under Pinned in Maps."),
        "remove" => ("saved", "Remove this place from Saved Places in Maps."),
        _ => anyhow::bail!("unknown handoff"),
    };
    let mut response = json!({"kind":kind,"opened":false,"status":"pending"});
    let mut check = |place: &Value| -> Result<_> {
        let snapshot = list(kind)?;
        let items = snapshot["items"]
            .as_array()
            .context("invalid native listing")?;
        Ok(items.iter().find_map(|row| match_by(place, row)))
    };
    if wait.is_some() {
        ensure!(
            matches!(action, "save" | "star"),
            "--wait supports save and star only"
        );
        let place = lookup(id)?;
        if let Some(method) = check(&place).context(
            "cannot verify the library before opening Maps; omit --wait for a manual handoff",
        )? {
            response["place"] = place;
            response["status"] = json!("alreadyPresent");
            response["matchedBy"] = json!(method);
            return Ok(response);
        }
    }
    let place = open(id)?;
    ensure!(
        place["id"] == id,
        "Maps returned another Place ID; action unverified"
    );
    response["opened"] = json!(true);
    response["place"] = place;
    if let Some(duration) = wait {
        eprintln!("In Apple Maps: {instruction} Waiting for confirmation…");
        let deadline = Instant::now() + duration;
        loop {
            if let Some(method) =
                check(&response["place"]).context("Maps opened, but library verification failed")?
            {
                response["status"] = json!("verified");
                response["matchedBy"] = json!(method);
                return Ok(response);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            std::thread::sleep(remaining.min(Duration::from_secs(1)));
        }
    }
    response["instruction"] = json!(instruction);
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;

    const ID: &str = "IFFFFFFFFFFFFFFFF";
    fn place(id: &str) -> Result<Value> {
        Ok(json!({"id":id,"name":"Example","latitude":52.0,"longitude":-115.0}))
    }
    fn never(_: &str) -> Result<Value> {
        panic!("unexpected side effect")
    }

    #[test]
    fn checks_the_correct_list_before_and_after_opening() -> Result<()> {
        for (action, kind) in [("star", "favorites"), ("save", "saved")] {
            let mut calls = 0;
            let result = run(
                action,
                ID,
                Some(Duration::ZERO),
                place,
                place,
                |requested| {
                    assert_eq!(requested, kind);
                    calls += 1;
                    Ok(if calls == 1 {
                        json!({"items":[]})
                    } else {
                        json!({"items":[{"muid":u64::MAX.to_string()}]})
                    })
                },
            )?;
            assert_eq!(calls, 2);
            assert_eq!(result["status"], "verified");
            assert_eq!(result["matchedBy"], "muid");
            assert_eq!(result["opened"], true);
        }
        Ok(())
    }

    #[test]
    fn already_present_and_unavailable_never_open_maps() -> Result<()> {
        let result = run("save", ID, Some(Duration::ZERO), place, never, |_| {
            Ok(json!({"items":[
                {"name":"EXAMPLE","latitude":52.000001,"longitude":-115.0}
            ]}))
        })?;
        assert_eq!(result["status"], "alreadyPresent");
        assert_eq!(result["matchedBy"], "nameAndCoordinates");
        assert_eq!(result["opened"], false);
        assert!(
            run("star", ID, Some(Duration::ZERO), place, never, |_| bail!(
                "unreadable"
            ))
            .is_err()
        );
        assert!(run("remove", ID, Some(Duration::ZERO), never, never, never).is_err());
        Ok(())
    }

    #[test]
    fn timeout_and_manual_open_are_pending() -> Result<()> {
        let result = run("star", ID, Some(Duration::ZERO), place, place, |_| {
            Ok(json!({"items":[
                {"name":"Example","latitude":52.0,"longitude":-115.0,"muid":"1"},
                {"name":"Example","latitude":52.0,"longitude":-113.0},
                {"name":"Other","latitude":52.0,"longitude":-115.0},
                {"name":"Example"}
            ]}))
        })?;
        assert_eq!(result["status"], "pending");
        assert_eq!(result["opened"], true);
        assert_eq!(
            run("save", ID, None, never, place, never)?["status"],
            "pending"
        );
        assert!(run("save", ID, None, never, |_| bail!("failed"), never).is_err());
        Ok(())
    }
}
