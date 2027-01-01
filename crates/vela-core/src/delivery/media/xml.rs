//! XML 1.0 input shared by import, media policy and offline source lookup.
//! Do not load DTDs or external entities.
use crate::{
    frontend::{check_xml, format_source, is_qname, is_reserved, is_xml_name, VERSION},
    svg::{signature, SVG},
    Error, Node, Result,
};
use indexmap::IndexMap;
use quick_xml::{escape::unescape, events::Event, Reader};
use std::{
    collections::{BTreeSet, HashMap},
    str::from_utf8,
};

fn error(at: usize, msg: impl Into<String>) -> Error {
    Error::new(at, "E_XML", msg)
}
fn decoded(bytes: &[u8], at: usize) -> Result<String> {
    let s = from_utf8(bytes).map_err(|_| error(at, "Invalid UTF-8 in XML"))?;
    check_xml(s, at)?;
    Ok(if s.contains('\r') {
        s.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        s.to_owned()
    })
}

fn qualified_name(bytes: &[u8], at: usize, kind: &str) -> Result<String> {
    let name = decoded(bytes, at)?;
    if !is_qname(&name) {
        return Err(error(at, format!("Invalid XML {kind} name")));
    }
    Ok(name)
}

// Input has already passed XML character validation. Validate again after
// expanding references: an ASCII character reference can encode forbidden XML.
fn expanded(raw: String, at: usize) -> Result<String> {
    if !raw.contains('&') {
        return Ok(raw);
    }
    let value = unescape(&raw).map_err(|e| error(at, e.to_string()))?;
    check_xml(&value, at)?;
    Ok(value.into_owned())
}

fn namespace(node: &Node, parents: &[Node]) -> Result<String> {
    const XML: &str = "http://www.w3.org/XML/1998/namespace";
    const XMLNS: &str = "http://www.w3.org/2000/xmlns/";
    let resolve = |prefix: &str| -> Result<&str> {
        if prefix == "xml" {
            return Ok(XML);
        }
        let key = if prefix.is_empty() {
            "xmlns".to_owned()
        } else {
            format!("xmlns:{prefix}")
        };
        if let Some(uri) = node
            .attrs
            .get(&key)
            .or_else(|| parents.iter().rev().find_map(|n| n.attrs.get(&key)))
        {
            return Ok(uri);
        }
        if prefix.is_empty() {
            return Ok("");
        }
        Err(Error::new(
            node.at,
            "E_NAMESPACE",
            format!("Undeclared namespace prefix '{prefix}'"),
        ))
    };
    let mut expanded = HashMap::new();
    for (k, v) in &node.attrs {
        if k == "xmlns" || k.starts_with("xmlns:") {
            let prefix = k.strip_prefix("xmlns:").unwrap_or("");
            if prefix == "xmlns"
                || v == XMLNS
                || (prefix == "xml") != (v == XML)
                || (!prefix.is_empty() && v.is_empty())
            {
                return Err(Error::new(
                    node.at,
                    "E_NAMESPACE",
                    format!("Invalid namespace binding {k}='{v}'"),
                ));
            }
        } else if let Some((prefix, local)) = k.split_once(':') {
            if let Some(other) = expanded.insert((resolve(prefix)?, local), k) {
                return Err(Error::new(
                    node.at,
                    "E_DUP_ATTR",
                    format!("Attributes {k} and {other} resolve to the same XML attribute"),
                ));
            }
        }
    }
    resolve(node.name.split_once(':').map_or("", |(p, _)| p)).map(str::to_owned)
}

pub fn read_xml(data: &[u8]) -> Result<Vec<Node>> {
    decode(data, None)
}

/// Materialize an opaque literal only for native observations. The caller
/// still owns the original text for a lossless document build.
pub(crate) fn read_layer(vm: &mut crate::Execution, raw: &Node) -> Result<Vec<Node>> {
    decode(raw.value.as_bytes(), Some((vm, raw.at))).map_err(|mut e| {
        if e.code == "E_UNSUPPORTED" {
            e.message = "Native SVG cannot load DTDs or external entities".into();
        }
        e.at = raw.at;
        e
    })
}

fn decode(data: &[u8], mut layer: Option<(&mut crate::Execution, usize)>) -> Result<Vec<Node>> {
    let mut count = 0;
    let src = from_utf8(data)
        .map_err(|_| error(0, "Expected a UTF-8 SVG"))?
        .trim_start_matches('\u{feff}');
    let mut reader = Reader::from_str(src);
    reader.config_mut().expand_empty_elements = true;
    reader.config_mut().check_comments = true;
    let mut stack = vec![Node::default()];
    let mut root = false;
    let mut at = 0;
    let mut prev = 0;
    loop {
        let pos = reader.buffer_position() as usize;
        at += src[prev..pos].chars().count();
        prev = pos;
        let event = reader.read_event().map_err(|e| {
            error(
                at + usize::from(src[pos..].starts_with("</")) * 2,
                e.to_string(),
            )
        })?;
        let literal = |name: &str, value: String| Node {
            name: name.into(),
            at,
            value,
            ..Default::default()
        };
        let node = match event {
            Event::Eof => break,
            Event::DocType(_) => {
                return Err(Error::new(
                    at,
                    "E_UNSUPPORTED",
                    "Structured import does not parse DTDs. Use raw-svg! explicitly",
                ))
            }
            Event::Decl(decl) if pos == 0 => {
                decl.version().map_err(|e| error(at, e.to_string()))?;
                continue;
            }
            Event::Start(start) => {
                let mut node = Node {
                    name: qualified_name(start.name().as_ref(), at, "element")?,
                    at,
                    ..Default::default()
                };
                for attr in start.attributes() {
                    let attr = attr.map_err(|e| error(at, e.to_string()))?;
                    let key = qualified_name(attr.key.as_ref(), at, "attribute")?;
                    let mut raw = decoded(attr.value.as_ref(), at)?;
                    if raw.contains('<') {
                        return Err(error(at, "Unescaped < in attribute"));
                    }
                    if raw.contains(['\t', '\n']) {
                        raw = raw.replace(['\t', '\n'], " ");
                    }
                    node.attrs.insert(key, expanded(raw, at)?);
                }
                if let Some((vm, origin)) = &mut layer {
                    if stack.len() > vm.budget.limits.depth.min(128) {
                        return Err(Error::new(
                            *origin,
                            "E_BUDGET",
                            "Native SVG nesting limit reached",
                        ));
                    }
                    if stack.len() == 1 && node.name == "svg" && !node.attrs.contains_key("xmlns") {
                        node.attrs.insert("xmlns".into(), SVG.into());
                    }
                }
                node.namespace = namespace(&node, &stack)?;
                if stack.len() == 1 {
                    if root || node.local() != "svg" || node.namespace != SVG {
                        return Err(error(at, "Expected an svg root in the SVG namespace"));
                    }
                    root = true;
                }
                stack.push(node);
                continue;
            }
            Event::End(_) if stack.len() > 1 => stack.pop().unwrap(),
            Event::Text(t) => {
                let value = decoded(t.as_ref(), at)?;
                if let Some(i) = value.find("]]>") {
                    return Err(error(
                        at + value[..i].chars().count() + 2,
                        "Unexpected CDATA terminator in character data",
                    ));
                }
                literal("!text", value)
            }
            Event::GeneralRef(r) => {
                let raw = format!("&{};", decoded(r.as_ref(), at)?);
                literal("!text", expanded(raw, at)?)
            }
            Event::CData(c) => literal("!cdata", decoded(c.as_ref(), at)?),
            Event::Comment(c) => literal("!comment", decoded(c.as_ref(), at)?),
            Event::PI(p) => {
                let target = decoded(p.target(), at)?;
                if !is_xml_name(&target) || target.eq_ignore_ascii_case("xml") {
                    return Err(error(at, "Invalid XML processing instruction target"));
                }
                Node {
                    name: "!pi".into(),
                    target,
                    at,
                    value: decoded(p.content(), at)?
                        .trim_start_matches([' ', '\t', '\n'])
                        .to_owned(),
                    ..Default::default()
                }
            }
            _ => return Err(error(at, "Unexpected XML content")),
        };
        let mut node = node;
        if let Some((vm, origin)) = &mut layer {
            count += 1;
            if count > vm.budget.limits.nodes {
                return Err(vm.budget.exceeded(*origin, "nodes", count));
            }
            vm.budget.charge(*origin, 1, 256 + 96 * node.attrs.len())?;
            node.at = *origin;
        }
        if stack.len() == 1
            && (node.name == "!text" && !node.value.trim_matches([' ', '\t', '\n']).is_empty()
                || node.name == "!cdata")
        {
            return Err(error(at, "Unexpected character data outside the SVG root"));
        }
        let items = &mut stack.last_mut().unwrap().children;
        if let Some(prev) = items
            .last_mut()
            .filter(|n| n.name == "!text" && node.name == "!text")
        {
            prev.value.push_str(&node.value);
        } else {
            items.push(node)
        }
    }
    if !root || stack.len() != 1 {
        return Err(error(at, "Incomplete SVG document"));
    }
    Ok(stack.pop().unwrap().children)
}
pub fn quote(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}
fn name(s: &str) -> String {
    if is_reserved(s) || s.contains("--") {
        quote(s)
    } else {
        s.to_owned()
    }
}
fn atom(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-+_./:#%@".contains(&c))
        && !s.starts_with("//")
        && !s.starts_with("...")
    {
        return s.into();
    }
    if s.chars().count() > 8 && s.contains('\n') && !s.contains("\"\"\"") && !s.ends_with('"') {
        return format!("\"\"\"{s}\"\"\"");
    }
    quote(s)
}
pub fn attributes(n: &Node, top: bool) -> (Vec<&str>, IndexMap<&str, &str>) {
    let mut attrs: IndexMap<_, _> = n
        .attrs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    if top && n.name == "svg" && attrs.get("xmlns") == Some(&SVG) {
        attrs.shift_remove("xmlns");
    }
    let mut args = vec![];
    if n.namespace == SVG {
        let fields = signature(n.local());
        if fields.iter().all(|k| attrs.contains_key(*k)) {
            args.extend(fields.iter().map(|k| attrs.shift_remove(*k).unwrap()));
        }
    }
    (args, attrs)
}

pub type Group<'a> = BTreeSet<(&'a str, &'a str)>;

/// Optional substitutions for exact, static SVG extraction. Keys in the
/// macro table are source positions in the XML being rendered.
#[derive(Clone, Default)]
pub struct Plan<'a> {
    pub values: HashMap<&'a str, String>,
    pub groups: Vec<(Group<'a>, String)>,
    pub macros: HashMap<usize, String>,
}

impl Plan<'_> {
    fn value(&self, v: &str) -> String {
        self.values.get(v).cloned().unwrap_or_else(|| atom(v))
    }

    fn write_start(&self, out: &mut String, n: &Node, top: bool) {
        if n.is_element() {
            if !crate::svg::native_tag(&n.name)
                && !crate::svg::markup_tag(&n.name, &[])
                && !n.name.contains(':')
            {
                out.push_str(&quote(&n.name));
            } else {
                out.push_str(&name(&n.name));
            }
        } else {
            out.push_str(if n.name == "!text" {
                "characters"
            } else {
                n.name.trim_start_matches('!')
            });
        }
        out.push('!');
        if !n.is_element() {
            if !n.target.is_empty() {
                out.push(' ');
                out.push_str(&n.target)
            }
            out.push(' ');
            out.push_str(&self.value(&n.value));
            out.push(';');
            return;
        }
        let (args, mut fields) = attributes(n, top);
        for v in args {
            out.push(' ');
            out.push_str(&self.value(v));
        }
        for (group, var) in &self.groups {
            if group.iter().all(|&(k, v)| fields.get(k) == Some(&v)) {
                out.push_str(" ...$");
                out.push_str(var);
                for &(k, _) in group {
                    fields.shift_remove(k);
                }
            }
        }
        for (k, v) in fields {
            out.push(' ');
            out.push_str(&name(k));
            out.push('=');
            out.push_str(&self.value(v));
        }
    }

    pub fn render(&self, nodes: &[Node], root: bool) -> String {
        let mut text = String::new();
        let mut stack: Vec<_> = nodes.iter().rev().map(|n| (n, root, false)).collect();
        while let Some((n, top, close)) = stack.pop() {
            if close {
                text.push('}');
                continue;
            }
            if let Some(var) = self.macros.get(&n.at) {
                text.push_str(var);
                text.push_str("();");
                continue;
            }
            self.write_start(&mut text, n, top);
            if !n.is_element() {
                continue;
            }
            if n.children.is_empty() {
                text.push(';');
                continue;
            }
            if n.children.len() == 1
                && n.children[0].name == "!text"
                && !self.values.contains_key(n.children[0].value.as_str())
            {
                let raw = &n.children[0].value;
                let mut marker = String::new();
                while raw.contains(&format!("|{marker}}}")) {
                    marker.push('=')
                }
                text.push_str(&format!("{{{marker}|{raw}|{marker}}}"));
            } else {
                text.push('{');
                stack.push((n, false, true));

                stack.extend(n.children.iter().rev().map(|child| (child, false, false)));
            }
        }
        text
    }
}
pub fn equivalent(left: &[Node], right: &[Node]) -> bool {
    let mut stack = vec![(left, right)];
    while let Some((a, b)) = stack.pop() {
        if a.len() != b.len() {
            return false;
        }
        for (x, y) in a.iter().zip(b) {
            if x.name != y.name
                || x.target != y.target
                || x.value != y.value
                || x.attrs != y.attrs
                || x.namespace != y.namespace
            {
                return false;
            }
            stack.push((&x.children, &y.children));
        }
    }
    true
}
pub fn import_svg(data: &[u8], compact: bool) -> Result<String> {
    let nodes = read_xml(data)?;
    let mut stack: Vec<_> = nodes.iter().collect();
    while let Some(node) = stack.pop() {
        if super::is_animation(node.local()) || node.local() == "discard" {
            // Existing animations can refer to other elements by ID.
            let xml = crate::serialize(&nodes);
            return format_source(
                &format!("vela! {VERSION};raw-svg! {};", quote(&xml)),
                compact,
            );
        }
        stack.extend(&node.children);
    }
    let text = format!("vela! {VERSION};{}", Plan::default().render(&nodes, true));
    let source = format_source(&text, compact)?;
    let compiled =
        crate::Execution::script(Default::default()).compile(crate::Output::SVG, &source)?;
    if !equivalent(&nodes, &read_xml(&compiled)?) {
        return Err(error(0, "Cannot preserve XML content losslessly"));
    }
    Ok(source)
}
