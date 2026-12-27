//! Concise terminal diagnostics for verification claims.
use super::{Error, Io, Json};

// Keep terminal output bounded even for a large rig. Each manifest row
// retains the object IDs, exact enclosure and the condition's block index.
pub(super) fn proof_summary(io: &mut Io, claims: &[Json]) -> std::io::Result<()> {
    let mut groups = std::collections::BTreeMap::new();
    let mut poses = 0;
    let mut velocities = 0;
    for claim in claims.iter().filter(|c| c["status"] == "proved") {
        for state in claim["state_checks"].as_array().into_iter().flatten() {
            if state.get("velocity_limit").is_some() {
                velocities += 1;
            } else {
                poses += 1;
            }
        }
        for row in claim["interval_checks"].as_array().into_iter().flatten() {
            let field = |key: &str| row[key].as_str().unwrap_or("");
            let end = if row["end_inclusive"] == true {
                "]"
            } else {
                ")"
            };
            let domain = format!("[{}, {}{end} s", field("start"), field("end"));
            let op = field("operator");
            let label = match field("kind") {
                "anchor_distance" | "distance" => {
                    let kind = if field("kind") == "anchor_distance" {
                        "anchor distance"
                    } else {
                        "distance"
                    };
                    format!("{kind} {op} {} {}", field("limit"), field("unit"))
                }
                "point_in_paint" => "point in paint".into(),
                "point_visible" => "point visible".into(),
                "visible_subset" => "visible region contained".into(),
                "visible_nonempty" => "visible region nonempty".into(),
                "painted_in_viewport" => {
                    let sides = ["left", "top", "right", "bottom"];
                    let margins = sides.map(|k| {
                        let v = row["margin_lower"][k].as_str().unwrap_or("");
                        // Truncating nonnegative margins preserves a lower bound.
                        &v[..v.find('.').map_or(v.len(), |i| (i + 3).min(v.len()))]
                    });
                    let id: String = row["objects"][0]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .take(60)
                        .collect();
                    format!(
                        "#{id} painted in viewport · margins L/T/R/B ≥ {} user units",
                        margins.join("/")
                    )
                }
                _ => "interval check".to_string(),
            };
            let (count, bound) = groups
                .entry((domain, label))
                .or_insert((0usize, None::<&str>));
            *count += 1;
            let upper = matches!(op, "≤" | "<=" | "<");
            if upper || matches!(op, "≥" | ">=" | ">") {
                let value = row["bounds"][if upper { "upper" } else { "lower" }].as_str();
                if let Some(v) = value {
                    // Normalized nonnegative decimal bounds, with no loss
                    // of precision even for coordinates above 2^53.
                    let cmp = |old: &str| {
                        let digits = |s: &str| s.find('.').unwrap_or(s.len());
                        digits(v).cmp(&digits(old)).then_with(|| v.cmp(old))
                    };
                    if bound.is_none_or(|old| {
                        if upper {
                            cmp(old).is_gt()
                        } else {
                            cmp(old).is_lt()
                        }
                    }) {
                        *bound = Some(v);
                    }
                }
            }
        }
    }
    if groups.is_empty() && poses + velocities == 0 {
        return Ok(());
    }
    write!(
        io.errors,
        "proved · claims {}",
        claims.iter().filter(|c| c["status"] == "proved").count()
    )?;
    if poses + velocities > 0 {
        write!(
            io.errors,
            " · pose comparisons {poses} · velocity comparisons {velocities}"
        )?;
    }
    writeln!(io.errors)?;
    let mut previous = "";
    const MAX_GROUPS: usize = 10;
    for ((domain, label), (count, bound)) in groups.iter().take(MAX_GROUPS) {
        if previous != domain {
            writeln!(io.errors, "  continuous {domain}")?;
            previous = domain;
        }
        write!(io.errors, "    {count} × {label}")?;
        if let Some(v) = bound {
            write!(io.errors, " · bound {v}")?;
        }
        writeln!(io.errors)?;
    }
    if groups.len() > MAX_GROUPS {
        writeln!(
            io.errors,
            "  … {} more groups in manifest",
            groups.len() - MAX_GROUPS
        )?;
    }
    Ok(())
}

fn location(claim: &Json) -> &Json {
    claim.get("witness").unwrap_or(&claim["diagnostic"])
}

fn has_objects(err: &Error) -> bool {
    err.details.get("verification").is_some_and(|claim| {
        claim["scope"] == "artifact"
            && location(claim)["objects"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
    })
}

// Leave machine-readable diagnostics intact. Bound the normal terminal
// summary independently of group size and number of sibling assertions.
pub(super) fn local_failure(err: &Error, file: &str) -> Option<String> {
    if !has_objects(err) {
        return None;
    }
    let report = &err.details["verification"];
    let d = location(report);
    let fmt = |x: &Json| x.as_str().map_or_else(|| x.to_string(), str::to_owned);
    let mut msg = fmt(&report["status"]);
    let c = &d["comparison"];
    if let Some(t) = d.get("t") {
        msg.push_str(&format!(" at {}s", fmt(t)));
    } else if let Some(t) = c["closest"]["time"].as_str() {
        msg.push_str(&format!(" at {t}s"));
    } else if let Some(t) = d["interval"]["display"].as_str() {
        msg.push_str(&format!(" in {t}s"));
    } else if let Some(times) = c["times"].as_array() {
        msg.push_str(&format!(
            " at {}s",
            times.iter().map(fmt).collect::<Vec<_>>().join(", ")
        ));
    }
    for id in d["objects"].as_array()?.iter().take(4) {
        let name = fmt(id);
        msg.push_str(&format!(" #{}", name.chars().take(72).collect::<String>()));
        if let Some(src) = d["sources"]
            .as_array()
            .and_then(|v| v.iter().find(|x| x["id"] == *id))
        {
            if let Some(path) = src["file"].as_str().filter(|p| *p != file) {
                msg.push_str(&format!(" {path}"));
            }
            msg.push_str(&format!(":{}", src["line"]));
        }
    }
    if let Some(pair) = c["display"].as_str() {
        msg.push_str(&format!("\n  {pair}"));
    } else if let (Some(a), Some(b), Some(op)) = (
        c["left"]["display"].as_str(),
        c["right"]["display"].as_str(),
        c["operator"].as_str(),
    ) {
        msg.push_str(&format!(" · bounds {a} {op} {b}"));
    } else if let Some([a, b]) = c["values"].as_array().map(Vec::as_slice) {
        msg.push_str(&format!(" · {} vs {}", fmt(a), fmt(b)));
    }
    if let Some(reason) = report["reason"].as_str() {
        msg.push_str(&format!(" · {reason}"));
        if let Some(t) = d["sample"]["time"].as_str() {
            msg.push_str(&format!(
                " · sampled {} at {t}s",
                fmt(&d["sample"]["value"]["display"])
            ));
        }
        if let Some(blocked) = d["blocked_element"].as_str() {
            msg.push_str(&format!(" · {blocked}"));
        }
        if let Some(hint) = d["hint"].as_str() {
            msg.push_str(&format!("\n  {hint}"));
        }
    } else if let Some(attr) = c["attribute"]
        .as_str()
        .filter(|_| c["display"].is_null())
        .filter(|_| {
            ["difference", "limit", "unit"]
                .iter()
                .all(|k| !c[*k].is_null())
        })
    {
        msg.push_str(&format!(
            " · {attr} {} exceeds {} {}",
            fmt(&c["difference"]),
            fmt(&c["limit"]),
            fmt(&c["unit"])
        ));
    } else if let Some(op) = c["operator"]
        .as_str()
        .filter(|_| c["left"].is_string() || c["left"].is_number())
    {
        msg.push_str(&format!(
            " · failed {} {op} {}",
            fmt(&c["left"]),
            fmt(&c["right"])
        ));
        if let Some(unit) = c["unit"].as_str() {
            msg.push_str(&format!(" {unit}"))
        }
    }
    if let Some(delta) = c["violation_lower"].as_str() {
        msg.push_str(&format!(" · violation ≥ {delta}"));
    }
    if let Some([a, b]) = c["closest"]["points"].as_array().map(Vec::as_slice) {
        let point = |p: &Json| {
            format!(
                "({:.3}, {:.3})",
                p["point"][0].as_f64().unwrap_or_default(),
                p["point"][1].as_f64().unwrap_or_default()
            )
        };
        msg.push_str(&format!(
            "\n  contour pair {} → {} · SVG units",
            point(a),
            point(b)
        ));
    }
    if let Some(claim) = report["condition"]["text"]
        .as_str()
        .or_else(|| report["claim"].as_str())
        .filter(|s| s.chars().count() <= 120)
    {
        msg.push_str(&format!(
            "\n  {}",
            claim.split_whitespace().collect::<Vec<_>>().join(" ")
        ));
    }
    Some(msg)
}
