//! A fragment is one contiguous paint operation plus its transitive local
//! resources. The synthetic root has no viewBox: transforms, group opacity
//! and clip stacks on ancestors belong to the surrounding numerical scene.
use super::*;
use std::{collections::HashSet, fmt::Write};

fn write_attrs(markup: &mut String, attrs: &Style<'_>) {
    for (name, value) in attrs {
        write!(markup, " {name}=\"").unwrap();
        crate::svg::escape(value, true, markup);
        markup.push('"');
    }
}

fn references(attrs: &IndexMap<impl AsRef<str>, impl AsRef<str>>, mut found: impl FnMut(&str)) {
    static URL: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r#"(?i)url\(\s*['"]?#([^'")\s]+)"#).unwrap());
    for (name, value) in attrs {
        let (name, value) = (name.as_ref(), value.as_ref());
        if name == "href" || name.ends_with(":href") {
            if let Some(id) = value.trim().strip_prefix('#') {
                found(id);
            }
        } else if value.contains('#') && value.contains('(') {
            for captures in URL.captures_iter(value) {
                found(&captures[1]);
            }
        }
    }
}

impl Lower<'_> {
    pub(in crate::scene::lower) fn needs_layer(&self, n: &Element, style: &Style<'_>) -> bool {
        if requires_layer(n, self.root) {
            return true;
        }
        if n.local() == "use"
            && self.reference(n, self.origin(n)).is_ok_and(|(_, target)| {
                matches!(
                    target.local(),
                    "symbol" | "svg" | "text" | "image" | "a" | "switch"
                )
            })
        {
            return true;
        }
        // Resolve inherited paints only at their point of use. An unused
        // pattern or a complex sibling must not force an entire group here.
        let draw = !matches!(n.local(), "g" | "svg" | "use");
        for key in ["clip-path", "fill", "stroke"] {
            if !draw && key != "clip-path" {
                continue;
            }
            let Some(value) = n
                .attrs
                .get(key)
                .map(String::as_str)
                .or_else(|| style.get(key).copied())
            else {
                continue;
            };
            if !value.trim().starts_with("url(") {
                continue;
            }
            let Some(id) = value
                .strip_prefix("url(#")
                .and_then(|s| s.strip_suffix(')'))
            else {
                return true;
            };
            if let Some(target) = self.ids.get(id) {
                if requires_layer(target, self.root)
                    || target.local() == "clipPath"
                        && target.children.iter().any(|c| requires_layer(c, self.root))
                {
                    return true;
                }
            }
        }
        false
    }

    pub(in crate::scene::lower) fn layer(
        &mut self,
        n: &Element,
        style: &Style<'_>,
        at: usize,
    ) -> Result<NodeKind> {
        let [w, h] = self.viewport.user_size;
        let mut markup =
            format!(r#"<svg width="{w}" height="{h}" xmlns="http://www.w3.org/2000/svg""#);
        for (name, value) in &self.root.attrs {
            if name.starts_with("xmlns:") {
                write!(markup, " {name}=\"").unwrap();
                crate::svg::escape(value, true, &mut markup);
                markup.push('"');
            }
        }
        markup.push('>');
        let mut seen = HashSet::new();
        let mut resources = Vec::new();
        let mut include = |key: &str, resources: &mut Vec<_>| {
            let id = percent_encoding::percent_decode_str(key).decode_utf8_lossy();
            if let Some((&id, &target)) = self.ids.get_key_value(id.as_ref()) {
                if seen.insert(id) && !std::ptr::eq(target, n) {
                    resources.push(target);
                }
            }
        };
        references(style, |key| include(key, &mut resources));
        let mut work = vec![n];
        let mut text = false;
        let mut visited = HashSet::new();
        loop {
            while let Some(item) = work.pop() {
                if !visited.insert(std::ptr::from_ref(item)) {
                    continue;
                }
                text |= item.local() == "text";
                references(&item.attrs, |key| include(key, &mut resources));
                work.extend(&item.children);
            }
            let Some(next) = resources.pop() else { break };
            if visited.contains(&std::ptr::from_ref(next)) {
                continue;
            }
            if markup.len() > self.layer_budget {
                return Err(Error::new(
                    "E_BUDGET",
                    "SVG fragments exceed the output budget",
                    at,
                ));
            }
            markup.push_str("<defs>");
            markup.push_str(&crate::serialize(std::slice::from_ref(next)));
            markup.push_str("</defs>");
            work.push(next);
        }
        markup.push_str("<g");
        write_attrs(&mut markup, style);
        markup.push('>');
        markup.push_str(&crate::serialize(std::slice::from_ref(n)));
        markup.push_str("</g></svg>");
        self.layer_budget = self
            .layer_budget
            .checked_sub(markup.len())
            .ok_or_else(|| Error::new("E_BUDGET", "SVG fragments exceed the output budget", at))?;
        // Keep an independent image's authored placement. usvg exports
        // it as a unit rectangle with a synthetic transform otherwise.
        let output = if n.local() == "image"
            && seen.is_empty()
            && n.children.is_empty()
            && !n.attrs.contains_key("id")
            && !n.attrs.contains_key("xml:id")
        {
            VectorMarkup::Inline
        } else {
            |_| VectorMarkup::Resolved
        };
        // Dependencies and inherited styles are part of the key. The
        // caller always supplies the current origin and ancestor matrix.
        let mut key = digest(&markup);
        // A use instance does not expose the definition's descendant IDs.
        if !self.active.is_empty() {
            key = Sha256::new_with_prefix(b"vela/scene/vector-instance/1")
                .chain_update(key)
                .finalize()
                .into();
        }
        let layer = if let Some(tree) = self.ports.and_then(|p| p.spatial::<VectorLayer>(key)) {
            self.stats.add("vector_layer_hits", 1);
            tree
        } else {
            let mut tree = resolve(markup, at, text, key, output)?;
            if self.active.is_empty() {
                tree.record_hidden(&n.children);
            }
            let tree = Arc::new(tree);
            if let Some(ports) = self.ports {
                ports.put_spatial(key, tree.clone(), tree.bytes);
            }
            self.stats.add("vector_layer_builds", 1);
            tree
        };
        self.image_budget = self
            .image_budget
            .checked_sub(layer.image_bytes)
            .ok_or_else(|| {
                Error::new(
                    "E_MEMORY_BUDGET",
                    "Embedded images exceed the decoded pixel limit",
                    at,
                )
            })?;
        Ok(NodeKind::Vector(layer))
    }
}
