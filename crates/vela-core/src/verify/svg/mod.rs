//! A lazily decoded index of the serialized SVG shared across observations.
use super::{animation::Track, geometry::Contours, number::*, Check};
use crate::{media, Node};
use regex::Regex;
use std::{cell::OnceCell, collections::HashMap, sync::LazyLock};
pub(super) mod gradient;
pub(super) mod path;
pub(super) mod pattern;
mod style;
mod viewport;
pub(super) use viewport::Viewport;
mod transform;
pub(super) use style::inherited;
use style::paint_only;
pub(super) use transform::*;
pub(super) type Point = [Range; 2];
pub(super) fn include(r: &mut Range, v: &Q) {
    if v < &r.lo {
        r.lo = v.clone()
    } else if v > &r.hi {
        r.hi = v.clone()
    }
}
pub(super) fn scalar(n: i32) -> Range {
    Range::point(int(n))
}

pub(super) fn numbers(text: &str) -> Check<Vec<Q>> {
    static LIST: LazyLock<Regex> = LazyLock::new(|| {
        let n = r"[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?";
        Regex::new(&format!(r"^{n}(?:(?:\s*,\s*|\s+){n}){{0,5}}$")).unwrap()
    });
    if text.len() > 512 || !LIST.is_match(text.trim()) || !text.is_ascii() {
        return Err("Invalid SVG transform arguments".into());
    }
    text.split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .map(decimal)
        .collect()
}

pub(super) fn get<'a>(node: &'a Node, k: &str) -> &'a str {
    node.attrs.get(k).map_or("", String::as_str)
}
pub(super) fn reference(s: &str) -> Check<&str> {
    let url = s
        .trim()
        .strip_prefix("url(")
        .and_then(|v| v.strip_suffix(')'))
        .ok_or("Expected an internal SVG reference")?
        .trim();
    let url = match url.chars().next() {
        Some(q @ ('\'' | '"')) => url[1..].strip_suffix(q).ok_or("Unclosed SVG reference")?,
        _ => url,
    };
    url.strip_prefix('#')
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "Expected an internal SVG reference".into())
}
pub(super) fn charge(fuel: &mut usize, n: usize) -> Check<()> {
    *fuel = fuel.checked_sub(n).ok_or("Verification budget exceeded")?;
    Ok(())
}

pub(super) struct Element {
    pub(super) node: Node,
    pub(super) parent: Option<usize>,
    pub(super) children: Vec<usize>,
    pub(super) tracks: OnceCell<Check<Vec<Track>>>,
    pub(super) circle: OnceCell<Check<super::artifact::Circle>>,
    pub(super) endpoints: OnceCell<Check<Box<[Track]>>>,
    pub(super) contours: OnceCell<Check<Contours>>,
}
#[derive(Default)]
pub(super) struct Scene {
    pub(super) elements: Vec<Element>,
    // Eligibility is checked on the raw tree before the observation index
    // absorbs animations and drops style or non-element nodes.
    pub(super) circle_profile: bool,
    scale: OnceCell<Check<Q>>,
    pub(super) ids: HashMap<String, usize>,
    // Local observation aliases never participate in raw SVG href/url resolution.
    local: HashMap<String, Option<usize>>,
    pub(super) cover_boxes: std::cell::RefCell<HashMap<usize, (Range, Point)>>,
    patterns: std::cell::RefCell<HashMap<usize, pattern::Tile>>,
    gradients: std::cell::RefCell<HashMap<usize, gradient::Gradient>>,
}
pub(super) fn href(n: &Node) -> Option<&str> {
    n.attrs
        .get("href")
        .or_else(|| n.attrs.get("xlink:href"))
        .map(String::as_str)
}

impl Scene {
    pub(super) fn index(&self, id: &str) -> Check<usize> {
        if let Some(&i) = self.ids.get(id) {
            return Ok(i);
        }
        if id.contains('.') {
            if let Some(&i) = self.ids.get(&id.replace('.', "--")) {
                return Ok(i);
            }
        }
        // Quantified claims lower dotted paths to their scoped spelling.
        // The emitted SVG may keep just the globally unique leaf.
        match self.local.get(id).or_else(|| {
            if id.contains("--") {
                self.local.get(&id.replace("--", "."))
            } else {
                None
            }
        }) {
            Some(Some(i)) => Ok(*i),
            Some(None) => Err(format!(
                "Ambiguous SVG id {id}. Qualify it with the group id"
            )),
            None => Err(format!("Unknown SVG id {id}")),
        }
    }
    pub(super) fn instance(&self, n: &Node) -> Check<usize> {
        href(n)
            .and_then(|s| s.strip_prefix('#'))
            .and_then(|key| self.ids.get(key))
            .copied()
            .ok_or_else(|| "Unknown local reference".into())
    }

    // Walk the definition tree from the supplied node upwards. A use or
    // clip instance keeps its own transform path, separate from this walk.
    pub(super) fn lineage(&self, start: Option<usize>) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(start, |&i| self.elements[i].parent)
    }
    pub(super) fn ancestors(&self, e: &Element) -> impl Iterator<Item = usize> + '_ {
        self.lineage(e.parent)
    }

    pub(super) fn read(bytes: &[u8]) -> Check<Self> {
        if bytes.len() > 64 << 20 {
            return Err("SVG exceeds the 64 MiB verification budget".into());
        }
        if bytes.windows(2).any(|p| p == b"<?") {
            return Err("Expected an isolated SVG within the verification budget".into());
        }
        let mut roots = media::read_xml(bytes).map_err(|e| e.message)?;
        if roots.len() != 1 {
            return Err("Expected an isolated SVG".into());
        }
        let mut scene = Self {
            circle_profile: bytes.len() <= 4 << 20
                && roots[0].children.iter().all(|n| {
                    n.name == "circle"
                        && !n.attrs.contains_key("transform")
                        && !n.attrs.contains_key("class")
                        && n.children.iter().all(|a| a.name == "animate")
                }),
            ..Self::default()
        };
        let mut stack = vec![(roots.pop().unwrap(), None::<usize>, String::new())];
        let mut seen = std::collections::HashSet::new();
        while let Some((mut n, parent, scope)) = stack.pop() {
            if !n.is_element() {
                continue;
            }
            if n.name.contains(':')
                || n.namespace != crate::svg::SVG
                || matches!(
                    n.name.as_str(),
                    "script" | "link" | "foreignObject" | "animateColor"
                )
                || n.attrs.keys().any(|k| k.starts_with("on") || k == "xml:id")
            {
                return Err("External transforms or styling cannot be verified".into());
            }
            if n.name == "style" {
                if !paint_only(&n) {
                    return Err("External transforms or styling cannot be verified".into());
                }
                continue;
            }
            let i = scene.elements.len();
            if i >= 262144 {
                return Err("SVG element verification budget exceeded".into());
            }
            if let Some(id) = n.attrs.get("id") {
                if !seen.insert(id.clone()) {
                    return Err("Ambiguous SVG id".into());
                }
                scene.ids.insert(id.clone(), i);
                if !scope.is_empty() {
                    let path = crate::svg::qualified(&scope, id).replace("--", ".");
                    scene
                        .local
                        .entry(path)
                        .and_modify(|x| *x = None)
                        .or_insert(Some(i));
                }
                if let Some((_, leaf)) = id.rsplit_once("--") {
                    scene
                        .local
                        .entry(leaf.to_owned())
                        .and_modify(|i| *i = None)
                        .or_insert(Some(i));
                }
            }
            let scope = crate::svg::child_scope(&scope, &n);
            for child in std::mem::take(&mut n.children) {
                if matches!(
                    child.name.as_str(),
                    "animate" | "animateTransform" | "animateMotion" | "set"
                ) {
                    if child
                        .attrs
                        .get("id")
                        .is_some_and(|id| !seen.insert(id.clone()))
                        || child.attrs.contains_key("xml:id")
                        || child
                            .attrs
                            .keys()
                            .any(|k| k == "href" || k.ends_with(":href") || k.starts_with("on"))
                        || !child.children.is_empty()
                        || child.namespace != crate::svg::SVG
                    {
                        return Err("Expected a direct, isolated animation".into());
                    }
                    n.children.push(child);
                } else {
                    stack.push((child, Some(i), scope.clone()))
                }
            }
            if let Some(parent_index) = parent {
                scene.elements[parent_index].children.push(i);
            }
            scene.elements.push(Element {
                children: vec![],
                node: n,
                parent,
                tracks: OnceCell::new(),
                circle: OnceCell::new(),
                endpoints: OnceCell::new(),
                contours: OnceCell::new(),
            });
        }
        if scene.elements.first().is_none_or(|e| e.node.name != "svg") {
            return Err("Expected an SVG root".into());
        }
        for e in &mut scene.elements {
            e.children.reverse();
        }
        Ok(scene)
    }
}
#[cfg(test)]
mod index_tests {
    use super::*;

    #[test]
    fn large_unrelated_geometry_does_not_change_local_evidence() {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 60" width="100" height="60"><path d="M0 0{}"/><circle id="c" cx="4" cy="4" r="3"/></svg>"#,
            "l1 0".repeat(1 << 20)
        );
        let scene = Scene::read(svg.as_bytes()).unwrap();
        assert_eq!(scene.circle("c").unwrap().r, int(3));
        assert!(scene.elements.iter().all(|e| e.endpoints.get().is_none()));
        assert!(!scene.circle_profile);
    }
}
