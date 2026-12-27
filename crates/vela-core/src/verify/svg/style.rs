use super::*;
// The SVG optimizer can pool presentation attributes in simple class
// rules. This grammar cannot select transforms, geometry or animation.
// A paint query on a styled element still needs a real cascade.
pub(super) fn paint_only(n: &Node) -> bool {
    static RULES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?:\s*\.[a-zA-Z_][a-zA-Z_0-9-]*\s*\{",
            r"(?:\s*(?:fill|stroke|opacity|stroke-(?:width|opacity|linejoin|linecap|miterlimit|dasharray))",
            r"\s*:\s*[a-zA-Z0-9.#% -]+;?)+\})+\s*$"
        )).unwrap()
    });
    let [text] = n.children.as_slice() else {
        return false;
    };
    n.attrs.is_empty()
        && matches!(text.name.as_str(), "!text" | "!cdata")
        && RULES.is_match(&text.value)
}

pub(in crate::verify) fn inherited<'a>(path: &[&'a Element], key: &str) -> Option<&'a str> {
    path.iter()
        .rev()
        .find_map(|e| e.node.attrs.get(key))
        .map(String::as_str)
}
