//! Ordinary module calls exchange editable records. Only scene() returns a
//! deferred fragment. The existing collector owns validation and projection.
use super::*;
use std::{any::Any, rc::Weak};

pub(super) struct Site {
    object: Weak<dyn Any>,
    pub(super) fields: IndexMap<String, usize>,
    calls: Vec<(String, usize)>,
    call_files: Vec<usize>,
    file: usize,
    at: usize,
}

type V<H> = Value<<H as Host>::T>;
fn fields<H: Host>(vm: &mut H, v: &V<H>, at: usize) -> Result<IndexMap<String, V<H>>> {
    let Value::Object(o) = v else {
        return Err(invalid(at, "Expected a scene record"));
    };
    let data = o.borrow();
    vm.budget().charge(at, 1 + data.len(), 96 * data.len())?;
    Ok(data.clone())
}

pub(crate) fn invoke<H: Host>(
    vm: &mut H,
    name: &str,
    mut args: Vec<V<H>>,
    at: usize,
) -> Result<V<H>> {
    if name == "scene" {
        if args.len() == 1 {
            args.insert(0, Value::object(IndexMap::new()));
        }
        if let [v @ Value::Undefined, _] = args.as_mut_slice() {
            *v = Value::object(IndexMap::new());
        }
        if !matches!(args.as_slice(), [Value::Object(_), Value::Array(_)]) {
            return Err(invalid(at, "Expected scene([options,] children)"));
        }
        return vm.defer("std:3d.scene", args, at, emit);
    }
    if name == "group" {
        let [options, children @ Value::Array(_)] = args.as_slice() else {
            return Err(invalid(at, "Expected group(options, children)"));
        };
        let mut group = if matches!(options, Value::Undefined) {
            IndexMap::new()
        } else {
            fields(vm, options, at)?
        };
        group.insert("children".into(), children.clone());
        args = vec![Value::object(group)];
    }
    if !(1..=2).contains(&args.len()) {
        return Err(invalid(
            at,
            "Expected geometry fields and optional attributes",
        ));
    }
    let mut attributes = fields(vm, &args[0], at)?;
    let mut sites: IndexMap<_, _> = attributes
        .keys()
        .filter_map(|k| vm.argument_field(&args[0], k).map(|pos| (k.clone(), pos)))
        .collect();
    if let Some(style) = args.get(1).filter(|x| !matches!(x, Value::Undefined)) {
        for (k, v) in fields(vm, style, at)? {
            sites.shift_remove(&k);
            if let Some(pos) = vm.argument_field(style, &k) {
                sites.insert(k.clone(), pos);
            }
            attributes.insert(k, v);
        }
    }
    attributes.insert(
        "kind".into(),
        Value::Str(if name == "group" { "g" } else { name }.into()),
    );
    vm.budget().charge(at, 1, 160)?;
    let result = Value::object(attributes);
    // Keep provenance outside of mutable user data. A weak identity cannot
    // be spoofed by a copied field or reused for a later allocation.
    if let Value::Object(o) = &result {
        let object: Rc<dyn Any> = o.clone();
        // The native constructor itself is represented by the shape site.
        // Its caller may have returned before the scene is projected.
        let depth = vm.stack().len().saturating_sub(1);
        vm.budget().charge(at, 0, depth.saturating_mul(48))?;
        let site = Site {
            fields: sites,
            calls: vm.stack()[..depth].to_vec(),
            call_files: vm.call_files()[..depth].to_vec(),
            object: Rc::downgrade(&object),
            file: vm.file(),
            at,
        };
        vm.state_mut().origins.insert(Rc::as_ptr(o) as usize, site);
    }
    Ok(result)
}

fn emit<H: Host>(vm: &mut H, args: &[V<H>], at: usize) -> Result<Flow<H::T>> {
    let [options, Value::Array(children)] = args else {
        return Err(invalid(at, "Expected an array of children"));
    };
    collect(vm, at, |vm, active| {
        let mut header = fields(vm, options, at)?;
        let mut lights = Vec::new();
        let mut shapes = Vec::new();
        let children = children.borrow();
        vm.budget()
            .charge(at, children.len(), 128 * children.len())?;
        for (index, v) in children.iter().enumerate() {
            let (file, pos) = v
                .identity()
                .and_then(|key| vm.state().origins.get(&key))
                .filter(|s| s.object.strong_count() > 0)
                .map_or((vm.file(), at), |s| (s.file, s.at));
            let mut attrs = fields(vm, v, pos)?;
            let kind = match attrs.shift_remove("kind") {
                Some(Value::Str(name)) => name,
                None if attrs.contains_key("vertices") && attrs.contains_key("faces") => {
                    "mesh".into()
                }
                _ => {
                    return Err(invalid(
                        pos,
                        "Expected a mesh or a child record with a kind",
                    ))
                }
            };
            if kind == "light" {
                lights.push(Value::object(attrs));
            } else {
                shapes.push((
                    kind,
                    attrs,
                    file,
                    pos,
                    v.clone(),
                    vm.submission(&args[1], index, v),
                ));
            }
        }
        drop(children);
        if !lights.is_empty() {
            if header.contains_key("lights") {
                return Err(invalid(
                    at,
                    "Declare lights in options or children only once",
                ));
            }
            header.insert("lights".into(), Value::array(lights));
        }
        let config = header
            .into_iter()
            .map(|(k, v)| {
                let site = vm.argument_field(options, &k).unwrap_or(at);
                (Some(k), v, site)
            })
            .collect();
        camera::header_values(vm, active, config, |_, pos| pos)?;
        for (name, attrs, file, pos, id, trace) in shapes {
            shapes::object(vm, &name, pos, file, attrs, id, trace)?;
        }
        Ok(Flow::Next)
    })
}

pub(super) fn draw_record<H: Host>(
    vm: &mut H,
    v: &V<H>,
    at: usize,
    trace: crate::binding::Submission,
) -> Result<()> {
    let (file, pos) = v
        .identity()
        .and_then(|key| vm.state().origins.get(&key))
        .filter(|s| s.object.strong_count() > 0)
        .map_or((vm.file(), at), |s| (s.file, s.at));
    let mut attrs = fields(vm, v, pos)?;
    let kind = match attrs.shift_remove("kind") {
        Some(Value::Str(k)) => k,
        None if attrs.contains_key("vertices") && attrs.contains_key("faces") => "mesh".into(),
        _ => return Err(invalid(pos, "Expected a shape record")),
    };
    shapes::object(vm, &kind, pos, file, attrs, v.clone(), trace).map_err(|mut e| {
        e.file.get_or_insert(file);
        e
    })?;
    Ok(())
}

pub(super) fn producer<H: Host>(
    vm: &H,
    id: Option<usize>,
) -> Option<(&[(String, usize)], &[usize])> {
    let site = vm.state().origins.get(&id?)?;
    site.object.upgrade()?;
    Some((&site.calls, &site.call_files))
}
