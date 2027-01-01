use super::*;
use std::fmt::Write;

pub(super) fn literal(
    kind: &str,
    target: &str,
    text: String,
    at: usize,
    root: bool,
) -> Result<Node> {
    let error = |msg: &str| Error::new(at, "E_XML", msg);
    if matches!(kind, "comment" | "cdata" | "pi") && text.contains('\r') {
        return Err(error(&format!("!{kind} cannot contain carriage returns")));
    }
    if kind == "comment" && (text.contains("--") || text.ends_with('-')) {
        return Err(error("XML comments cannot contain -- or end with -"));
    }
    if kind == "pi" && text.contains("?>") || kind == "cdata" && text.contains("]]>") {
        return Err(error(&format!(
            "!{kind} contains a forbidden closing delimiter"
        )));
    }
    if root
        && (kind == "cdata"
            || kind == "text" && !text.trim_matches([' ', '\t', '\r', '\n']).is_empty())
    {
        return Err(error("Only XML whitespace, comments and processing instructions are allowed outside the root"));
    }
    Ok(Node {
        name: format!("!{kind}"),
        at,
        value: text,
        target: target.into(),
        ..Default::default()
    })
}
pub fn escape(s: &str, attr: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            '\n' if attr => out.push_str("&#10;"),
            '\t' if attr => out.push_str("&#9;"),
            '"' if attr => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}
pub fn serialize(nodes: &[Node]) -> String {
    serialize_sized(nodes, None)
}
pub(crate) fn serialize_sized(nodes: &[Node], size: Option<[f64; 2]>) -> String {
    serialize_indexed(nodes, size, |_, _| {})
}
pub(crate) fn serialize_indexed(
    nodes: &[Node],
    size: Option<[f64; 2]>,
    mut transform: impl FnMut(&Node, std::ops::Range<usize>),
) -> String {
    let mut out = String::new();
    let mut stack: Vec<_> = nodes.iter().rev().map(|n| (n, true, false)).collect();
    while let Some((node, top, close)) = stack.pop() {
        let name = &node.name;
        let v = &node.value;
        if close {
            write!(out, "</{name}>").unwrap();
            continue;
        }
        match name.as_str() {
            "!cdata" => write!(out, "<![CDATA[{v}]]>").unwrap(),
            "!comment" => write!(out, "<!--{v}-->").unwrap(),
            "!pi" => write!(
                out,
                "<?{}{}{v}?>",
                node.target,
                if v.is_empty() { "" } else { " " }
            )
            .unwrap(),
            "!raw-svg" => out.push_str(v),
            "!text" if top => out.push_str(v),
            "!text" => escape(v, false, &mut out),
            _ => {
                out.push('<');
                out.push_str(name);
                let mut root_attrs;
                let attrs = if let Some(size) = size.filter(|_| top) {
                    root_attrs = node.attrs.clone();
                    for (key, extent) in ["width", "height"].into_iter().zip(size) {
                        if root_attrs.get(key).is_none_or(|s| s.trim() == "auto") {
                            root_attrs.insert(key.into(), extent.to_string());
                        }
                    }
                    &root_attrs
                } else {
                    &node.attrs
                };
                for (k, s) in attrs {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    let start = out.len();
                    escape(s, true, &mut out);
                    if k == "transform" {
                        transform(node, start..out.len());
                    }
                    out.push('"');
                }
                if node.children.is_empty() {
                    out.push_str("/>");
                } else {
                    out.push('>');
                    stack.push((node, false, true));
                    stack.extend(node.children.iter().rev().map(|n| (n, false, false)));
                }
            }
        }
    }
    out
}
