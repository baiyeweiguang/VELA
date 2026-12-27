//! Advisory observations of the delivered SVG. Never enter the proof cache.
use super::{fs, locate, Error, Io, Json};
use std::{env, process::Command};
use vela_core::Result;

fn error(msg: impl Into<String>) -> Error {
    Error::new(0, "E_RENDER", msg.into())
}

fn browser(svg: &[u8], mode: &str, payload: &Json) -> Result<Json> {
    if svg.is_empty() {
        return Err(error("Visual inspection needs an SVG work"));
    }
    let io = |e: std::io::Error| error(format!("Cannot stage visual inspection ({e})"));
    let dir = tempfile::tempdir().map_err(io)?;
    let path = dir.path();
    fs::write(path.join("scene.svg"), svg).map_err(io)?;
    fs::write(
        path.join("request.json"),
        serde_json::to_vec(payload).unwrap(),
    )
    .map_err(io)?;
    let python = env::var_os("VELA_PYTHON")
        .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
    const SCRIPT: &str = concat!(
        include_str!("../../../python/vela/_browser.py"),
        "\n",
        include_str!("visual.py"),
    );
    fs::write(path.join("render.py"), SCRIPT).map_err(io)?;
    let output = Command::new(python)
        .args(["-I", "render.py"])
        .arg(mode)
        .current_dir(path)
        .output()
        .map_err(|e| {
            let msg = format!(
                "Cannot start Python for visual inspection ({e}). Set VELA_PYTHON to the interpreter path"
            );
            error(msg)
        })?;
    if !output.status.success() {
        let msg = String::from_utf8_lossy(&output.stderr);
        return Err(error(format!(
            "Visual inspection failed. {}",
            msg.trim().chars().take(1500).collect::<String>()
        )));
    }
    let report: Json =
        serde_json::from_slice(&output.stdout).map_err(|_| error("Invalid Chromium report"))?;
    Ok(report)
}

pub(super) fn inspect(svg: &[u8], meta: &Json, crops: bool) -> Result<Json> {
    let origins: Vec<_> = meta["origins"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["name"].as_str().is_some_and(|s| !s.starts_with('!')))
        .collect();
    let names: Vec<_> = origins.iter().map(|row| &row["name"]).collect();
    let mut checks = vec![];
    for (i, claim) in meta["verification"]["claims"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        if claim["status"] != "proved" || claim["component"].is_string() {
            continue;
        }
        for row in claim["interval_checks"].as_array().into_iter().flatten() {
            if row["kind"] == "anchor_distance" {
                let mut check = row.clone();
                check["claim_index"] = i.into();
                checks.push(check);
            }
        }
    }
    let mut report = browser(
        svg,
        if crops { "crops" } else { "summary" },
        &serde_json::json!({"names":names, "checks":checks}),
    )?;
    if report["source_map"] == true {
        if let Some(risks) = report["risks"].as_array_mut() {
            for item in risks {
                for key in ["object", "other"] {
                    let Some(i) = item[key]["index"].as_u64().map(|x| x as usize) else {
                        continue;
                    };
                    let Some(row) = origins.get(i) else { continue };
                    let mut origin = (*row).clone();
                    if locate::enrich(&mut origin, &meta["inspection"], i).is_ok() {
                        item[key]["source"] = origin
                    }
                }
            }
        }
    }
    Ok(report)
}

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

pub(super) fn summary(io: &mut Io, report: &Json, json: bool) -> std::io::Result<()> {
    let risks = report["risks"].as_array().unwrap();
    if json {
        let mut brief = report.clone();
        for item in brief["risks"].as_array_mut().unwrap() {
            item.as_object_mut().unwrap().remove("crop_png");
        }
        return writeln!(io.errors, "{}", serde_json::json!({"visual":brief}));
    }
    writeln!(
        io.errors,
        "visual {} · {} Chromium samples · {} risks",
        report["status"].as_str().unwrap(),
        report["times"].as_array().unwrap().len(),
        report["risk_count"]
    )?;
    let replay = &report["coverage"]["anchor_replay"];
    if let Some(rows) = replay["checks"].as_array() {
        let excess = rows
            .iter()
            .filter(|r| r["excess"].as_f64() > replay["allowance"].as_f64())
            .count();
        writeln!(io.errors,"  sampled {} anchor distances · {} Chromium seeks · {excess} outside bounds beyond {} · {} skipped",
            rows.len(),replay["seeks"],replay["allowance"],replay["skipped"])?;
    }
    if let Some(checks) = report["coverage"]["jump_checks"].as_array() {
        for check in checks {
            let edges = check["edges"].as_array().unwrap();
            let edge = edges
                .iter()
                .find(|v| v["status"] == "visible" || v["status"] == "unresolved")
                .or_else(|| edges.iter().find(|v| v["status"] == "no-visible-jump"))
                .unwrap_or(&edges[0]);
            write!(
                io.errors,
                "  sampled #{} · {}",
                check["id"].as_str().unwrap_or(""),
                edge["status"].as_str().unwrap_or("")
            )?;
            if let Some(mean) = edge["excess"]["mean_delta"].as_f64() {
                write!(
                    io.errors,
                    " near {:.6}s · local excess {mean:.3}/255",
                    edge["times"][2].as_f64().unwrap_or_default()
                )?;
            }
            writeln!(io.errors)?;
        }
    }
    if report["truncated"] == true {
        writeln!(
            io.errors,
            "  partial inspection · see manifest for coverage"
        )?;
    }
    let seam = &report["coverage"]["seam"];
    if !seam.is_null() {
        writeln!(
            io.errors,
            "  sampled seam · mean Δ {:.3}/255 · excess {:.3} · reset {:.3}",
            seam["mean_delta"].as_f64().unwrap_or_default(),
            seam["excess"]["mean_delta"].as_f64().unwrap_or_default(),
            seam["reset"]["mean_delta"].as_f64().unwrap_or_default()
        )?;
    }
    for risk in risks {
        let source = &risk["object"]["source"];
        if let Some(file) = source["file"].as_str() {
            write!(io.errors, "{file}:{}:{} ", source["line"], source["column"])?;
        }
        write!(
            io.errors,
            "{} at {:.6}s",
            risk["kind"].as_str().unwrap(),
            risk["time"].as_f64().unwrap_or_default()
        )?;
        for key in ["object", "other"] {
            if let Some(name) = risk[key]["name"].as_str() {
                write!(io.errors, " {name}")?;
                if let Some(id) = risk[key]["id"].as_str().filter(|v| !v.is_empty()) {
                    write!(io.errors, " #{id}")?;
                }
            }
        }
        if let Some(ids) = risk["objects"].as_array() {
            for id in ids {
                write!(io.errors, " #{}", id.as_str().unwrap_or_default())?;
            }
        }
        if risk["kind"] == "anchor-drift" {
            writeln!(
                io.errors,
                " · measured {} vs proved {} {}",
                risk["measured"],
                risk["bounds"],
                risk["unit"].as_str().unwrap_or("")
            )?;
            continue;
        }
        writeln!(io.errors, " {}", risk["box"])?;
    }
    Ok(())
}

fn location(claim: &Json) -> &Json {
    claim.get("witness").unwrap_or(&claim["diagnostic"])
}

pub(super) fn has_objects(err: &Error) -> bool {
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

pub(super) fn evidence(svg: &[u8], claim: &Json) -> Json {
    browser(svg, "evidence", claim).unwrap_or_else(|e| {
        serde_json::json!({
            "status":"unavailable","reason":e.message
        })
    })
}
