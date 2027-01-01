//! Reverse lookup reads and verifies compiled files. No source execution.
use super::{
    hash,
    project::{self, Project},
    Result,
};
use serde_json::{json, Value as Json};
use std::{
    collections::HashMap,
    fs,
    path::{Component, Path, PathBuf},
};
use vela_core::{delivery::media::read_xml, Node, Source};

fn checked(path: &Path, digest: &Json) -> Result<Vec<u8>> {
    if !path.is_file() {
        return Err(format!("File not found: {}", path.display()).into());
    }
    let data = fs::read(path)?;
    if hash(&data)
        != digest
            .as_str()
            .ok_or("Invalid SHA-256 in compiler manifest")?
    {
        return Err(format!(
            "SHA-256 mismatch for {}. Use files from the same build",
            path.display()
        )
        .into());
    }
    Ok(data)
}

fn project_map(svg: &Path) -> Result<Option<Json>> {
    let svg = std::path::absolute(svg)?;
    let cwd = std::env::current_dir()?;
    // The entry path can use an expanded Windows 8.3 working directory.
    // Resolve only that directory so safe() can still reject SVG symlinks.
    let cwd = if svg.starts_with(&cwd) {
        cwd
    } else {
        cwd.canonicalize()?
    };
    let Ok(rel) = svg
        .strip_prefix(&cwd)
        .or_else(|_| svg.strip_prefix(dunce::simplified(&cwd)))
    else {
        return Ok(None);
    };
    let (profile, entry) = if let Ok(p) = rel.strip_prefix("build") {
        ("build", p)
    } else if let Ok(p) = rel.strip_prefix("release") {
        ("release", p)
    } else {
        return Ok(None);
    };
    if entry.extension().is_none_or(|x| x != "svg")
        || !entry
            .components()
            .all(|x| matches!(x, Component::Normal(_)))
    {
        return Ok(None);
    }
    let p = Project::from_relative(&entry.with_extension(""), profile == "release");
    project::safe(rel)?;
    project::safe(&p.mapping)?;
    project::safe(&p.directory.join(project::RECORD))?;
    let record = project::read_record(&p.directory);
    let row = &record[profile];
    if row["map"].is_null() {
        if p.mapping.exists() {
            return Err(format!(
                "No matching build record for {}. Specify --manifest",
                p.mapping.display()
            )
            .into());
        }
        return Ok(None);
    }
    let meta: Json = serde_json::from_slice(&checked(&p.mapping, &row["map"])?)?;
    let source = meta["source"].as_str().ok_or("Invalid manifest source")?;
    if p.directory != Project::new(Path::new(source), false)?.directory
        || meta["output_sha256"] != row["svg"]
    {
        return Err(format!(
            "Source map {} does not match the build record",
            p.mapping.display()
        )
        .into());
    }
    Ok(Some(meta))
}

fn find<'a>(
    nodes: &'a [Node],
    origins: &Json,
    id: Option<&str>,
    index: Option<isize>,
    path: Vec<isize>,
) -> Result<(&'a Node, usize)> {
    if index.is_some_and(|n| n < 0) || path.iter().any(|&n| n < 0) {
        return Err("Element and child indices must be nonnegative".into());
    }
    let origins = origins.as_array().ok_or("Invalid manifest origins")?;
    let mut stack: Vec<_> = nodes.iter().rev().map(|n| (n, String::new())).collect();
    let mut elements = vec![];
    let mut target = None;
    let mut best = 0;
    let mut ambiguous = false;
    while let Some((node, scope)) = stack.pop() {
        if !node.is_element() {
            continue;
        }
        if !origins
            .get(elements.len())
            .is_some_and(|row| row["name"] == node.name)
        {
            return Err("SVG element order differs from the manifest origins".into());
        }
        let rank = match id {
            Some(value) => ["id", "xml:id"]
                .iter()
                .filter_map(|&key| node.attrs.get(key))
                .map(|id| vela_core::delivery::svg::scoped_match(&scope, id, value))
                .max()
                .unwrap_or_default(),
            None => u8::from(elements.len() == index.unwrap_or(0) as usize),
        };
        if rank > best {
            best = rank;
            target = Some(node);
            ambiguous = false;
        } else if rank != 0 && rank == best {
            ambiguous = true;
        }
        elements.push(node);
        let scope = vela_core::delivery::svg::child_scope(&scope, node);
        stack.extend(node.children.iter().rev().map(|n| (n, scope.clone())));
    }
    if origins.len() != elements.len() {
        return Err("The manifest contains more element origins than the SVG".into());
    }
    if ambiguous {
        return Err(format!(
            "ID '{}' is ambiguous. Qualify the group path or use --index",
            id.unwrap_or_default()
        )
        .into());
    }
    let mut selected = target.ok_or_else(|| match id {
        Some(id) => format!("No element found with ID '{id}'"),
        None => format!("Element index {} is out of range", index.unwrap_or(0)),
    })?;
    for child in path {
        selected = selected
            .children
            .iter()
            .filter(|n| n.is_element())
            .nth(child as usize)
            .ok_or("Child index out of range. --path counts only element nodes")?;
    }
    let i = elements
        .iter()
        .position(|&n| std::ptr::eq(n, selected))
        .ok_or("Missing element")?;
    Ok((selected, i))
}

fn sources(meta: &Json) -> Result<HashMap<String, Source>> {
    let entry = meta["source"].as_str().ok_or("Invalid manifest source")?;
    if entry == "<stdin>" {
        return Err("locate requires a manifest compiled from a source file".into());
    }
    if let Some(digest) = meta.get("program_sha256") {
        let raw = checked(Path::new(entry), digest)?;
        let embedded = vela_core::Execution::program_sources(std::str::from_utf8(&raw)?)?;
        let records = meta["sources"]
            .as_array()
            .ok_or("Missing program source map")?;
        if records.len() != embedded.len() || records[0]["sha256"] != meta["source_sha256"] {
            return Err("Program sources differ from the manifest".into());
        }
        let mut files = HashMap::new();
        for (source, row) in embedded.into_iter().zip(records) {
            if row["sha256"] != hash(source.text.as_bytes()) {
                return Err("Embedded source SHA-256 mismatch".into());
            }
            let key = row["file"].as_str().ok_or("Invalid program origin")?;
            if files.insert(key.to_owned(), source).is_some() {
                return Err("Duplicate program origin".into());
            }
        }
        return Ok(files);
    }
    let raw = checked(Path::new(entry), &meta["source_sha256"])?;
    let mut files = HashMap::new();
    let absolute = Path::new(entry).canonicalize()?;
    let abs = absolute.to_string_lossy().into_owned();
    files.insert(
        entry.into(),
        Source::new(entry.into(), String::from_utf8(raw)?),
    );
    if abs != entry {
        files.insert(abs, files[entry].clone());
    }
    let Some(records) = meta["sources"].as_array() else {
        return Ok(files);
    };
    let path = records
        .first()
        .and_then(|r| r["path"].as_str())
        .ok_or("Invalid manifest module path")?;
    if records[0]["sha256"] != meta["source_sha256"] {
        return Err("The manifest entry file does not match its module path".into());
    }
    let mut relative = Path::new(path);
    if records.len() == 1 {
        files.insert(path.into(), files[entry].clone());
        return Ok(files);
    }
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
        || relative.as_os_str().is_empty()
        || !absolute.ends_with(relative)
    {
        return Err("The manifest entry file does not match its module path".into());
    }
    let mut root = absolute.as_path();
    while let Some(dir) = relative.parent() {
        root = root.parent().ok_or("Invalid entry module path")?;
        relative = dir;
    }
    for record in &records[1..] {
        let rel = Path::new(record["path"].as_str().ok_or("Invalid module path")?);
        if rel.extension().is_none_or(|ext| ext != "vela")
            || !rel.components().all(|c| matches!(c, Component::Normal(_)))
        {
            return Err("Invalid module path in the manifest".into());
        }
        let path = project::resolve(&root.join(rel))?;
        if !path.starts_with(root) || path.extension().is_none_or(|ext| ext != "vela") {
            return Err("Invalid module path in the manifest".into());
        }
        let text = String::from_utf8(checked(&path, &record["sha256"])?)?;
        let name = dunce::simplified(&path).to_string_lossy().into_owned();
        files.insert(name.clone(), Source::new(name, text));
    }
    Ok(files)
}

fn enrich(result: &mut Json, data: &Json, index: usize) -> Result<()> {
    let number = &data["elements"][index];
    if number.is_null() {
        return Ok(());
    }
    let id = number
        .as_u64()
        .ok_or("Invalid drawing instance in the manifest")? as usize;
    let row = &data["instances"][id];
    let header = row["header"]
        .as_u64()
        .ok_or("Invalid field source in the manifest")? as usize;
    let mut frame = row["frame"]
        .as_u64()
        .ok_or("Invalid expansion path in the manifest")? as usize;
    let mut path = vec![];
    while frame != 0 {
        let next = &data["frames"][frame - 1];
        let parent = next[0]
            .as_u64()
            .ok_or("Invalid expansion parent in the manifest")? as usize;
        if parent >= frame {
            return Err("Invalid expansion parent in the manifest".into());
        }
        path.push(&next[1]);
        frame = parent;
    }
    let mut loops = vec![];
    let mut depth = 0;
    for values in path.into_iter().rev() {
        if let Some(args) = values.get("args") {
            let call = result["calls"].get_mut(depth).ok_or("Invalid call frame")?;
            call["args"] = args.clone();
            if values.get("offset").is_some() {
                let mut emit = values.clone();
                emit.as_object_mut().unwrap().remove("args");
                call["emit"] = emit;
            }
            depth += 1;
        } else {
            let mut record = values.clone();
            if !record.is_object() {
                return Err("Invalid expansion path in the manifest".into());
            }
            record["depth"] = depth.into();
            loops.push(record)
        }
    }
    result["instance"] = number.clone();
    result["instances"] = row["instances"].clone();
    result["callsite_instances"] = row["callsite_instances"].clone();
    result["fields"] = data["headers"][header].clone();
    if !loops.is_empty() {
        result["loops"] = Json::Array(loops)
    }
    Ok(())
}

pub fn locate(
    svg: &Path,
    manifest: Option<PathBuf>,
    id: Option<String>,
    index: Option<isize>,
    path: Vec<isize>,
) -> Result<Json> {
    let mut meta = if let Some(meta) = if manifest.is_none() {
        project_map(svg)?
    } else {
        None
    } {
        meta
    } else {
        let file = manifest.unwrap_or_else(|| svg.with_extension("json"));
        if !file.is_file() {
            return Err(format!(
                "Compiler manifest {} not found. Specify it with --manifest",
                file.display()
            )
            .into());
        }
        serde_json::from_slice(&fs::read(file)?)?
    };
    if meta["opaque"] == true {
        return Err("Whole-document raw-svg! has no element-level source map".into());
    }
    let nodes = read_xml(&checked(svg, &meta["output_sha256"])?)?;
    let Some(rows) = meta.get_mut("origins").and_then(Json::as_array_mut) else {
        return Err("Invalid compiler manifest origins".into());
    };
    rows.retain(|o| o["name"].as_str().is_some_and(|s| !s.starts_with('!')));
    let (node, i) = find(&nodes, &meta["origins"], id.as_deref(), index, path)?;
    let origin = &meta["origins"][i];
    let files = sources(&meta)?;
    let position = |file: &Json, offset: &Json| -> Result<Json> {
        let name = file
            .as_str()
            .or_else(|| meta["source"].as_str())
            .ok_or("Invalid source file")?;
        let src = files.get(name).ok_or("Invalid origin file")?;
        let at = offset.as_u64().ok_or("Invalid source offset")? as usize;
        if at > src.text.chars().count() {
            return Err("Source offset is out of range".into());
        }
        Ok(src.position(at))
    };
    let mut result = position(&origin["file"], &origin["offset"])?;
    if meta.get("program_sha256").is_some() {
        result["program"] = meta["source"].clone();
    }
    result["index"] = i.into();
    result["name"] = json!(node.name);
    if matches!(
        node.local(),
        "animate" | "animateMotion" | "animateTransform" | "set"
    ) {
        let mut animation = json!({});
        for k in [
            "attributeName",
            "type",
            "begin",
            "dur",
            "repeatCount",
            "calcMode",
            "additive",
        ] {
            if let Some(value) = node.attrs.get(k) {
                animation[k] = json!(value)
            }
        }
        if let Some(values) = node.attrs.get("values") {
            animation["keyframes"] = json!(values.trim_end_matches(';').split(';').count());
        } else if node.attrs.contains_key("from")
            && (node.attrs.contains_key("to") || node.attrs.contains_key("by"))
        {
            animation["keyframes"] = json!(2);
        }
        if let Some(times) = node.attrs.get("keyTimes") {
            animation["keyTimes"] = if times.len() <= 256 {
                json!(times)
            } else {
                json!({"count":times.split(';').count()})
            };
        }
        result["animation"] = animation;
    }
    if let Some(id) = node
        .attrs
        .get("id")
        .or_else(|| node.attrs.get("xml:id"))
        .filter(|s| !s.is_empty())
    {
        result["id"] = json!(id)
    }
    let mut calls = Vec::new();
    for call in origin["calls"]
        .as_array()
        .ok_or("Invalid origin call stack")?
    {
        let mut pos = position(&call["file"], call.get("offset").unwrap_or(&call[1]))?;
        pos["name"] = call.get("name").unwrap_or(&call[0]).clone();
        calls.push(pos);
    }
    result["calls"] = Json::Array(calls);
    enrich(&mut result, &meta["inspection"], i)?;
    // An offline archive can outlive its extraction directory. Resolve
    // argument sites against the same verified files as the call stack.
    if let Some(fields) = result.get_mut("fields").and_then(Json::as_object_mut) {
        for field in fields.values_mut() {
            if let Some(argument) = field.get_mut("argument") {
                *argument = position(&argument["file"], &argument["offset"])?;
            }
        }
    }
    Ok(result)
}
