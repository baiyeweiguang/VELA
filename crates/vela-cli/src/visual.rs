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
    let mut report = browser(
        svg,
        if crops { "crops" } else { "summary" },
        &serde_json::json!(names),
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
