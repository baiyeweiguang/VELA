//! Point observations in scene coordinates, before rasterization and compositing.
use super::*;
use serde_json::{json, Value};

struct Hit<'a> {
    rank: u8,
    node: &'a Node,
    transform: Transform,
    tied: bool,
    hidden: bool,
}

fn locate<'a>(
    nodes: &'a SceneNodes,
    name: &str,
    parent: Transform,
    scope: &str,
    best: &mut Option<Hit<'a>>,
    cancel: &CancelToken,
) -> Result<()> {
    for (i, node) in nodes.authored().enumerate() {
        if i.is_multiple_of(256) {
            cancel.check()?;
        }
        let world = compose(parent, node.transform);
        let mut consider = |id: &str, hidden| {
            let rank = crate::svg::scoped_match(scope, id, name);
            if rank > 0 {
                match best {
                    Some(hit) if hit.rank >= rank => hit.tied |= hit.rank == rank,
                    _ => {
                        *best = Some(Hit {
                            rank,
                            node,
                            transform: world,
                            tied: false,
                            hidden,
                        })
                    }
                }
            }
        };
        if let Some(id) = node.id.as_ref() {
            consider(id, false);
        }
        if let NodeKind::Vector(layer) = &node.kind {
            for (index, id) in layer.hidden_ids.iter().enumerate() {
                if index.is_multiple_of(256) {
                    cancel.check()?;
                }
                consider(id, true);
            }
        }
        if let NodeKind::Group(children) = &node.kind {
            let path = node
                .id
                .as_deref()
                .map(|id| crate::svg::qualified(scope, id));
            locate(
                children,
                name,
                world,
                path.as_deref().unwrap_or(scope),
                best,
                cancel,
            )?;
        }
    }
    Ok(())
}

impl Scene {
    /// A geometry measurement, independent of the device grid. A path, group
    /// or resolved vector layer has no implicit center. Never substitute its
    /// conservative paint bounds for geometric evidence.
    pub fn object(&self, name: &str, cancel: &CancelToken) -> Result<Value> {
        let mut best = None;
        let name = name.strip_prefix('@').unwrap_or(name);
        locate(&self.nodes, name, IDENTITY, "", &mut best, cancel)?;
        let Some(Hit {
            node,
            transform,
            tied,
            hidden,
            ..
        }) = best
        else {
            return Err(Error::new("E_OBJECT", format!("No Scene IR node named {name}. Check the scoped ID or inspect pixels for objects inside a vector layer"),0));
        };
        if tied {
            return Err(Error::new(
                "E_OBJECT_AMBIGUOUS",
                format!("Ambiguous object {name}. Use a qualified name such as group.{name}"),
                node.origin,
            ));
        }
        if hidden {
            return Err(Error::new(
                "E_UNSUPPORTED",
                format!("Object {name} is inside a resolved vector layer. Inspect pixels for that region"),
                node.origin,
            ));
        }
        let invalid = || Error::new("E_RANGE", "Non-finite world geometry", node.origin);
        if !transform.iter().all(|x| x.is_finite()) {
            return Err(invalid());
        }
        // A vector layer bakes the authored attributes into its display
        // tree. Its wrapper's identity and unit opacity are not evidence.
        if matches!(node.kind, NodeKind::Vector(_)) {
            return Ok(json!({"id":node.id,"origin":node.origin,"kind":"vector"}));
        }
        let mut item = json!({"id":node.id, "origin":node.origin, "transform":transform, "opacity":node.opacity});
        item["kind"] = json!(match &node.kind {
            NodeKind::Group(_) => "group",
            NodeKind::Vector(_) => unreachable!(),
            NodeKind::Draw { geometry, fill, .. } => {
                match fill {
                    Some(Paint::Solid(rgba)) => item["fill"] = json!(rgba),
                    None => item["fill"] = json!("none"),
                    _ => {}
                }
                let shape = match **geometry {
                    Geometry::Circle(x, y, r) => Some(("circle", x, y, r, r)),
                    Geometry::Ellipse(x, y, rx, ry) => Some(("ellipse", x, y, rx, ry)),
                    Geometry::Rect(x, y, w, h) => Some(("rect", x, y, w / 2., h / 2.)),
                    Geometry::Path(_) => None,
                };
                if let Some((kind, x, y, rx, ry)) = shape {
                    let [a, b, c, d, e, f] = transform;
                    let (mut cx, mut cy) = (a * x + c * y + e, b * x + d * y + f);
                    if kind == "rect" {
                        // Match the raster anchor: translate the corner before
                        // adding small dimensions at a large absolute position.
                        cx += a * rx + c * ry;
                        cy += b * rx + d * ry;
                    }
                    let span = |x: f64, y: f64| {
                        if kind == "rect" {
                            x.abs() + y.abs()
                        } else {
                            x.hypot(y)
                        }
                    };
                    let (dx, dy) = (span(a * rx, c * ry), span(b * rx, d * ry));
                    let bounds = [cx - dx, cy - dy, dx * 2., dy * 2.];
                    if !bounds.iter().all(|x| x.is_finite()) {
                        return Err(invalid());
                    }
                    item["center"] = json!([cx, cy]);
                    item["bounds"] = json!(bounds);
                    kind
                } else {
                    "path"
                }
            }
        });
        Ok(item)
    }
}
