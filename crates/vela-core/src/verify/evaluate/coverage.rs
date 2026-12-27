//! Compact evidence from successful, unconditional time quantifiers.
use super::{geometry, Term, Val};
use crate::verify::{
    diagnostic::{decimal, enclosure, exact},
    number::{Range, Q},
    points::Point,
};
use serde_json::{json, Value as Json};

pub(super) fn distance_terms<'a>(op: &str, args: &'a [Term]) -> Option<&'a [Term]> {
    match (op, args) {
        ("dist", pair) => Some(pair),
        ("norm", [Term::Apply(diff, pair)]) if matches!(diff.as_str(), "-" | "−") => Some(pair),
        _ => None,
    }
}

fn fixed(term: &Term) -> bool {
    match term {
        Term::Number(_) | Term::String(_) => true,
        Term::Name(n) => n != "t",
        Term::Apply(_, args) => args.iter().all(fixed),
        _ => false,
    }
}

fn local_anchor(term: &Term) -> bool {
    matches!(term, Term::Apply(op, args) if op=="svg.point" &&
        matches!(args.as_slice(), [id, Term::Name(t), xy @ ..]
            if t=="t" && fixed(id) && xy.iter().all(fixed)))
}

#[derive(Default)]
pub(super) struct Coverage {
    pub checks: Vec<Json>,
    active: Option<Distance>,
    relation: Option<&'static str>,
    viewport: bool,
    margins: Option<[Q; 4]>,
}

struct Distance {
    fixed_anchors: bool,
    reversed: bool,
    op: String,
    anchors: Option<Json>,
    bounds: Option<Range>,
    limit: Option<Q>,
    pixels: bool,
}

impl Coverage {
    // A root universal block is evaluated one condition at a time. Do not
    // infer unconditional constraints from an implication or a nested binder.
    pub fn begin(&mut self, body: &Term) {
        let Term::Chain(ops, terms) = body else {
            return;
        };
        let ([op], [lhs, rhs]) = (ops.as_slice(), terms.as_slice()) else {
            return;
        };
        if op == "∈" {
            self.relation = match rhs {
                Term::Apply(op, _) if op == "@painted" => Some("point_in_paint"),
                Term::Apply(op, _) if op == "@visible" => Some("point_visible"),
                _ => None,
            };
            return;
        }
        if matches!(lhs, Term::Apply(k,_) if k == "@visible") {
            self.relation = match (op.as_str(), rhs) {
                ("⊆", Term::Apply(k, _)) if k == "@disk" => Some("visible_subset"),
                ("≠" | "!=", Term::Apply(k, _)) if k == "@empty" => Some("visible_nonempty"),
                _ => None,
            };
            return;
        }
        self.viewport = op == "⊆"
            && matches!(rhs, Term::Name(view) if view=="svg.viewport")
            && matches!(lhs, Term::Apply(name,xy) if name=="@painted" && matches!(xy.get(1),Some(Term::Name(t)) if t=="t"));
        if self.viewport {
            return;
        }
        if matches!(op.as_str(), "=" | "==") && local_anchor(lhs) && local_anchor(rhs) {
            self.active = Some(Distance {
                fixed_anchors: true,
                reversed: false,
                op: op.clone(),
                anchors: None,
                bounds: Some(Range::point(super::int(0))),
                limit: Some(super::int(0)),
                pixels: false,
            });
            return;
        }
        let (measure, op, limit) = geometry::ordered(lhs, op, rhs);
        let Term::Apply(name, args) = measure else {
            return;
        };
        let Some([a, b]) = distance_terms(name, args) else {
            return;
        };
        if fixed(limit) {
            self.active = Some(Distance {
                fixed_anchors: local_anchor(a) && local_anchor(b),
                reversed: std::ptr::eq(measure, rhs),
                op: op.to_owned(),
                anchors: None,
                bounds: None,
                limit: None,
                pixels: false,
            });
        }
    }

    pub fn anchors(&mut self, a: &str, p: &Point, b: &str, q: &Point) {
        let Some(d) = &mut self.active else { return };
        if !d.fixed_anchors || d.anchors.is_some() {
            return;
        }
        let point = |id: &str, xy: &Point| -> Option<Json> {
            Some(
                json!({"id": id, "xy": [exact(xy[0].singleton().ok()?), exact(xy[1].singleton().ok()?)]}),
            )
        };
        if let (Some(a), Some(b)) = (point(a, p), point(b, q)) {
            d.anchors = Some(json!([a, b]));
        }
    }

    // Only accepted leaves contribute. Never include a parent that needed
    // subdivision or a point probe used to search for a counterexample.
    pub fn accepted(&mut self, a: &Val, b: &Val, pixels: Option<&(Range, Range)>) {
        if self.viewport {
            if let (Val::Set(subject), Val::Set(viewport)) = (a, b) {
                if let Some(values) = subject.viewport_margins(viewport) {
                    if let Some(current) = &mut self.margins {
                        for (m, v) in current.iter_mut().zip(values) {
                            if v < *m {
                                *m = v;
                            }
                        }
                    } else {
                        self.margins = Some(values);
                    }
                } else {
                    self.viewport = false;
                    self.margins = None;
                }
            }
            return;
        }
        let Some(d) = &mut self.active else { return };
        let (x, y) = match (a, b, pixels) {
            (_, _, Some((x, y))) => (x, y),
            (Val::N(x), Val::N(y), None) => (x, y),
            _ => {
                self.active = None;
                return;
            }
        };
        let (value, limit) = if d.reversed { (y, x) } else { (x, y) };
        let Ok(limit) = limit.singleton() else {
            self.active = None;
            return;
        };
        d.pixels = pixels.is_some();
        d.limit.get_or_insert_with(|| limit.clone());
        if let Some(bounds) = &mut d.bounds {
            if value.lo < bounds.lo {
                bounds.lo = value.lo.clone();
            }
            if value.hi > bounds.hi {
                bounds.hi = value.hi.clone();
            }
        } else {
            d.bounds = Some(value.clone());
        }
    }

    pub fn finish(&mut self, mut row: Json) {
        if let Some(Distance {
            anchors,
            bounds: Some(bounds),
            limit: Some(limit),
            op,
            pixels,
            ..
        }) = self.active.take()
        {
            if let Some(anchors) = anchors {
                row["kind"] = json!("anchor_distance");
                row["anchors"] = anchors;
            } else {
                row["kind"] = json!("distance");
            }
            let margin = match op.as_str() {
                "≥" | ">=" | ">" => Some(&bounds.lo - &limit),
                "≤" | "<=" | "<" => Some(&limit - &bounds.hi),
                _ => None,
            };
            if let Some(margin) = margin {
                row["margin_lower"] = json!(decimal(&margin, false));
            }
            row["operator"] = json!(op);
            row["limit"] = json!(exact(&limit));
            row["unit"] = json!(if pixels { "CSS px" } else { "user units" });
            row["bounds"] = enclosure(&bounds);
            row["bounds"]["upper"] = json!(decimal(&bounds.hi, true));
            row["bounds"]["lower"] = json!(decimal(&bounds.lo, false));
        } else if let Some(relation) = self.relation.take() {
            row["kind"] = json!(relation);
        } else if let Some(margins) = self.margins.take() {
            self.viewport = false;
            row["kind"] = json!("painted_in_viewport");
            let [left, top, right, bottom] = margins.map(|q| decimal(&q, false));
            row["margin_lower"] = json!({"left":left,"top":top,"right":right,"bottom":bottom});
            row["unit"] = json!("user units");
        }
        self.checks.push(row);
    }
}
