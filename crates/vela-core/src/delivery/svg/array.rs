//! Serialize array-valued SVG attributes with field-specific checks.
use super::*;

pub(super) fn accepts(tag: &str, key: &str) -> bool {
    (matches!(tag, "polyline" | "polygon") && key == "points")
        || matches!(
            key,
            "transform" | "gradientTransform" | "patternTransform" | "stroke-dasharray" | "viewBox"
        )
        || (matches!(tag, "text" | "tspan") && matches!(key, "x" | "y" | "dx" | "dy" | "rotate"))
        || (tag == "feColorMatrix" && key == "values")
        || (tag == "feConvolveMatrix" && matches!(key, "order" | "kernelMatrix"))
}
pub(crate) fn encode(tag: &str, k: &str, items: &[Value], at: usize) -> Result<String> {
    let err = |m: &str| attr_error(at, k, m);
    if items.is_empty() {
        return Err(err("Expected a nonempty array"));
    }
    if matches!(tag, "polyline" | "polygon") && k == "points" {
        let atom = |v: &Value| match v {
            Value::Num(n) if n.is_finite() => Ok(decimal(*n)),
            Value::Str(s) if !s.trim().is_empty() && !s.contains(';') => Ok(s.clone()),
            _ => Err(err("Expected a finite coordinate or a pair of coordinates")),
        };
        let mut text = String::new();
        for (i, v) in items.iter().enumerate() {
            if i > 0 {
                text.push(' ');
            }
            let item = match v {
                Value::Array(pair) if pair.borrow().len() == 2 => pair
                    .borrow()
                    .iter()
                    .map(atom)
                    .collect::<Result<Vec<_>>>()
                    .map(|p| p.join(" ")),
                _ => atom(v),
            }
            .map_err(|mut e| {
                e.details.insert("index".into(), i.into());
                e
            })?;
            text.push_str(&item);
        }
        return Ok(text);
    }
    let affine = matches!(k, "transform" | "gradientTransform" | "patternTransform");
    let lengths = k == "stroke-dasharray"
        || matches!(tag, "text" | "tspan") && matches!(k, "x" | "y" | "dx" | "dy");
    let color = tag == "feColorMatrix" && k == "values";
    if !(affine
        || lengths
        || color
        || k == "viewBox"
        || tag == "feConvolveMatrix" && matches!(k, "order" | "kernelMatrix")
        || matches!(tag, "text" | "tspan") && k == "rotate")
    {
        return Err(err("SVG values must be strings or finite numbers"));
    }
    if affine && items.len() != 6 {
        return Err(err("An affine matrix requires 6 numbers"));
    }
    if k == "viewBox" && items.len() != 4 {
        return Err(err("Expected 4 numbers"));
    }
    let nested = (color || k == "kernelMatrix") && matches!(items[0], Value::Array(_));
    let cols = if nested {
        items[0].items().unwrap().len()
    } else {
        items.len()
    };
    if nested && color && (items.len() != 4 || cols != 5) {
        return Err(err("A color matrix requires 4 rows and 5 columns"));
    }
    let mut data = Vec::new();
    for (i, v) in items.iter().enumerate() {
        let row = if nested {
            v.items().unwrap_or_default()
        } else {
            vec![v.clone()]
        };
        if nested && (row.len() != cols || row.is_empty()) {
            let mut e = err("Matrix rows must be nonempty and the same size");
            e.details.insert("row".into(), i.into());
            return Err(e);
        }
        for (j, x) in row.iter().enumerate() {
            let text = x.text();
            let num = if lengths {
                text.trim()
                    .trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%')
            } else {
                text.trim()
            };
            let n = num.parse::<f64>().unwrap_or(f64::NAN);
            if !matches!(x, Value::Num(_) | Value::Str(_))
                || !n.is_finite()
                || k == "stroke-dasharray" && n < 0.
            {
                let mut e = err(if n.is_finite() && n < 0. {
                    "Dash lengths cannot be negative"
                } else {
                    "Expected a finite number"
                });
                e.details.insert(
                    "index".into(),
                    (if nested { i * cols + j } else { i }).into(),
                );
                if nested {
                    e.details.insert("row".into(), i.into());
                    e.details.insert("column".into(), j.into());
                }
                return Err(e);
            }
            data.push(text)
        }
    }
    let text = data.join(" ");
    Ok(if affine {
        format!("matrix({text})")
    } else {
        text
    })
}
