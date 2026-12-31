use crate::cli::Format;
use serde_json::Value;
use std::io::{Result, Write};

pub fn write(v: &Value, format: Format, pretty: bool, mut out: impl Write) -> Result<()> {
    if pretty {
        return writeln!(out, "{v:#}");
    }
    if format == Format::Jsonl {
        for key in ["places", "items"] {
            if let Some(rows) = v[key].as_array() {
                let mut record = v.clone();
                for row in rows {
                    record[key] = Value::Array(vec![row.clone()]);
                    writeln!(out, "{record}")?;
                }
                return Ok(());
            }
        }
    }
    if format != Format::Text || v.get("$schema").is_some() {
        return writeln!(out, "{v}");
    }
    render(v, &mut out)
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn place(p: &Value, prefix: &str, out: &mut impl Write) -> Result<()> {
    write!(out, "{prefix}{}", text(&p["name"]))?;
    if p["favorite"] == true {
        write!(out, " ★")?;
    }
    if let Some(n) = p["placesCount"].as_u64() {
        writeln!(out, " ({n})")?;
        for member in p["places"].as_array().into_iter().flatten() {
            place(member, "  • ", out)?;
        }
        return Ok(());
    }
    if let Some(id) = p["id"].as_str() {
        write!(out, "  ·  {id}")?;
    }
    writeln!(out)?;
    if let Some(address) = p["address"].as_str() {
        writeln!(out, "  {address}")?;
    }
    if let (Some(lat), Some(lon)) = (p["latitude"].as_f64(), p["longitude"].as_f64()) {
        writeln!(out, "  {lat:.6}, {lon:.6}")?;
    }
    Ok(())
}

fn render(v: &Value, out: &mut impl Write) -> Result<()> {
    let action = text(&v["command"]);
    let source = text(&v["source"]);
    if source == "handoff" {
        let status = match text(&v["status"]) {
            "verified" => "Verified in Apple Maps",
            "alreadyPresent" => "Already present in Apple Maps",
            _ => "Pending in Apple Maps",
        };
        writeln!(
            out,
            "{status} · {} · {}",
            text(&v["kind"]),
            text(&v["place"]["name"])
        )?;
        if let Some(instruction) = v["instruction"].as_str() {
            writeln!(out, "{instruction} No change confirmed.")?;
        }
        return Ok(());
    }
    if action == "list" {
        let label = if source == "local" {
            "CLI library"
        } else {
            "Apple Maps"
        };
        writeln!(out, "{label} · {}", text(&v["kind"]))?;
    }
    if let Some(rows) = v["places"].as_array().or_else(|| v["items"].as_array()) {
        if rows.is_empty() {
            return writeln!(out, "No results.");
        }
        for row in rows {
            place(row, "", out)?;
            if action == "show" {
                for field in ["phone", "website", "url"] {
                    if let Some(detail) = row[field].as_str() {
                        writeln!(out, "  {detail}")?;
                    }
                }
            }
        }
    } else if source == "local" || source == "mapsSync" {
        let status = match (action, v["changed"] == true) {
            (_, false) => "Unchanged",
            ("save", _) => "Saved",
            ("star", _) if source == "mapsSync" => "Pinned",
            ("unstar", _) if source == "mapsSync" => "Unpinned",
            ("star", _) => "Starred",
            ("unstar", _) => "Unstarred",
            _ => "Removed",
        };
        writeln!(
            out,
            "{status} · {} · {}",
            if source == "mapsSync" {
                "Apple Maps"
            } else {
                "CLI library"
            },
            text(&v["place"]["name"])
        )?;
    } else if action == "open" {
        writeln!(out, "Opened in Apple Maps · {}", text(&v["place"]["name"]))?;
    } else if action == "doctor" {
        writeln!(out, "apple-maps {} · MapKit bridge OK", text(&v["version"]))?;
        writeln!(
            out,
            "Native library model · {}",
            if v["nativeModelSupported"] == true {
                "recognized"
            } else {
                "unsupported"
            }
        )?;
        if let Some(name) = v["probe"]["name"].as_str() {
            writeln!(out, "Live lookup OK · {name}")?;
        }
    } else {
        writeln!(
            out,
            "{} → {}",
            text(&v["from"]["name"]),
            text(&v["to"]["name"])
        )?;
        writeln!(
            out,
            "{} · {:.1} km · {:.0} min",
            text(&v["mode"]),
            v["distanceMeters"].as_f64().unwrap_or_default() / 1000.,
            (v["durationSeconds"].as_f64().unwrap_or_default() / 60.).ceil()
        )?;
        for step in v["steps"].as_array().into_iter().flatten() {
            let instruction = text(&step["instruction"]);
            if !instruction.is_empty() {
                writeln!(
                    out,
                    "  {instruction}  ({:.0} m)",
                    step["distanceMeters"].as_f64().unwrap_or_default()
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn jsonl_preserves_envelope_and_splits_only_rows() {
        let mut v = crate::envelope(
            "list",
            "mapsSync",
            json!({"kind":"guides","items":[{"places":[1,2]},{}]}),
        );
        let mut bytes = Vec::new();
        write(&v, Format::Jsonl, false, &mut bytes).unwrap();
        let lines: Vec<Value> = std::str::from_utf8(&bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["items"], json!([{"places":[1,2]}]));
        assert_eq!(lines[1]["schemaVersion"], 1);
        v["items"] = json!([]);
        bytes.clear();
        write(&v, Format::Jsonl, false, &mut bytes).unwrap();
        assert!(bytes.is_empty());
    }
}
