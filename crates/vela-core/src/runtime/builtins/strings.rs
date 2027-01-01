//! UTF-16 code-unit methods, including callbacks whose offsets are in units.
use super::*;

pub(super) struct Output {
    data: Vec<u16>,
    at: usize,
}

impl Output {
    pub(super) fn new(at: usize) -> Self {
        Self { data: vec![], at }
    }
    pub(super) fn append(&mut self, vm: &mut Execution, piece: &[u16]) -> Result<()> {
        let size = self.data.len() + piece.len();
        if size > vm.budget.limits.string {
            return Err(vm.budget.exceeded(self.at, "string", size));
        }
        vm.budget
            .charge(self.at, 1 + piece.len() / 64, 4 * piece.len())?;
        self.data.extend_from_slice(piece);
        Ok(())
    }
    pub(super) fn finish(self, vm: &mut Execution) -> Result<Value> {
        vm.unit_string(self.data, self.at)
    }
}

/// Iterate non-overlapping matches in linear time, even for repeated
/// prefixes. The empty pattern matches every boundary, including the end.
fn matches<'a>(text: &'a [u16], needle: &'a [u16]) -> impl Iterator<Item = usize> + 'a {
    let mut shifts = vec![0; needle.len()];
    let mut hit = 0;
    for i in 1..needle.len() {
        while hit > 0 && needle[i] != needle[hit] {
            hit = shifts[hit - 1];
        }
        if needle[i] == needle[hit] {
            hit += 1;
        }
        shifts[i] = hit;
    }
    let mut pos = 0;
    std::iter::from_fn(move || {
        if needle.is_empty() {
            if pos > text.len() {
                return None;
            }
            pos += 1;
            return Some(pos - 1);
        }
        let mut count = 0;
        while pos < text.len() {
            let c = text[pos];
            pos += 1;
            while count > 0 && c != needle[count] {
                count = shifts[count - 1];
            }
            if c == needle[count] {
                count += 1;
            }
            if count == needle.len() {
                return Some(pos - count);
            }
        }
        None
    })
}

impl Execution {
    pub(super) fn string_units(&mut self, v: &Value, at: usize) -> Result<Vec<u16>> {
        let s = match v {
            Str(_) | Units(_) => v.units(),
            _ => self.text(v, at)?.encode_utf16().collect(),
        };
        self.budget.charge(
            at,
            1 + char::decode_utf16(s.iter().copied()).count() / 64,
            0,
        )?;
        if s.iter().any(|&c| c > 127) {
            self.budget.charge(at, 1, s.len() * 4)?;
        }
        Ok(s)
    }

    pub(super) fn string_method(
        &mut self,
        name: &str,
        text: &Value,
        v: &Value,
        second: &Value,
        at: usize,
    ) -> Result<Value> {
        let units = self.string_units(text, at)?;
        let n = units.len();
        match name {
            "trim" => {
                let trim = |u: &u16| char::from_u32(*u as u32).is_some_and(whitespace);
                let start = units.iter().position(|u| !trim(u)).unwrap_or(n);
                let end = units.iter().rposition(|u| !trim(u)).map_or(n, |i| i + 1);
                self.unit_string(units[start..end].to_vec(), at)
            }
            "repeat" => {
                let times = self.numeric(v, at)?;
                if times.is_infinite() || times <= -1. {
                    return Err(type_error(
                        at,
                        "The repeat count must be a finite nonnegative integer",
                    ));
                }
                let count = times as usize;
                if n == 0 || count == 0 {
                    return Ok(Str(String::new()));
                }
                let size = n.saturating_mul(count);
                if size > self.budget.limits.string {
                    return Err(self.budget.exceeded(at, "string", size));
                }
                self.budget.charge(at, 1, size.saturating_mul(4))?;
                self.unit_string(units.repeat(count), at)
            }
            "startsWith" | "endsWith" | "includes" => {
                let needle = self.string_units(v, at)?;
                let pos = if name == "endsWith" && matches!(second, Undefined) {
                    n
                } else {
                    self.length_value(second, at)?.min(n)
                };
                Ok(Bool(match name {
                    "startsWith" => units[pos..].starts_with(&needle),
                    "endsWith" => units[..pos].ends_with(&needle),
                    _ => matches(&units[pos..], &needle).next().is_some(),
                }))
            }
            "slice" => {
                let start = self.bound(n, v, 0, at)?;
                let end = self.bound(n, second, n, at)?.max(start);
                self.unit_string(units[start..end].to_vec(), at)
            }
            "padStart" | "padEnd" => {
                let total = self.length_value(v, at)?;
                if total <= n {
                    return Ok(text.clone());
                }
                let pad = if matches!(second, Undefined) {
                    vec![32]
                } else {
                    self.string_units(second, at)?
                };
                if pad.is_empty() {
                    return Ok(text.clone());
                }
                if total > self.budget.limits.string {
                    return Err(self.budget.exceeded(at, "string", total));
                }
                self.budget.charge(at, 1, 4 * (total - n))?;
                let mut result = Vec::with_capacity(total);
                if name == "padEnd" {
                    result.extend_from_slice(&units);
                }
                result.extend(pad.into_iter().cycle().take(total - n));
                if name == "padStart" {
                    result.extend_from_slice(&units);
                }
                self.unit_string(result, at)
            }
            "split" => {
                let limit = if matches!(second, Undefined) {
                    u32::MAX as usize
                } else {
                    uint32(self.numeric(second, at)?) as usize
                };
                if limit == 0 {
                    return Ok(Value::array(vec![]));
                }
                if matches!(v, Undefined) {
                    self.budget.capacity(1, at, 1)?;
                    return Ok(Value::array(vec![text.clone()]));
                }
                let sep = self.string_units(v, at)?;
                if sep.is_empty() {
                    let count = n.min(limit);
                    self.budget.capacity(count, at, count)?;
                    return Ok(Value::array(
                        units
                            .into_iter()
                            .take(count)
                            .map(|u| Value::from_units(vec![u]))
                            .collect(),
                    ));
                }
                let count = matches(&units, &sep).take(limit - 1).count() + 1;
                self.budget.capacity(count, at, count)?;
                let mut out = Vec::with_capacity(count);
                let mut start = 0;
                for end in matches(&units, &sep).chain(std::iter::once(n)).take(count) {
                    out.push(self.unit_string(units[start..end].to_vec(), at)?);
                    start = end + sep.len();
                }
                Ok(Value::array(out))
            }
            _ => {
                let needle = self.string_units(v, at)?;
                let callback = callable(second);
                let template = if callback {
                    vec![]
                } else {
                    self.string_units(second, at)?
                };
                let mut positions = matches(&units, &needle).peekable();
                if positions.peek().is_none() {
                    return Ok(text.clone());
                }
                let mut out = Output::new(at);
                let mut cursor = 0;
                for start in positions {
                    self.budget.charge(at, 1, 0)?;
                    let end = start + needle.len();
                    out.append(self, &units[cursor..start])?;
                    if callback {
                        let matched = self.unit_string(needle.clone(), at)?;
                        let value = self.call(
                            second.clone(),
                            vec![matched, Num(start as f64), text.clone()],
                            at,
                        )?;
                        let item = match value {
                            Units(_) => value.units(),
                            _ => self.text(&value, at)?.encode_utf16().collect(),
                        };
                        out.append(self, &item)?;
                    } else {
                        self.budget.charge(at, 1 + template.len() / 64, 0)?;
                        let (mut pos, mut i) = (0, 0);
                        while i + 1 < template.len() {
                            if template[i] != 36 {
                                i += 1;
                                continue;
                            }
                            let expansion = &match template[i + 1] {
                                36 => &[36u16][..],
                                38 => &needle[..],
                                96 => &units[..start],
                                39 => &units[end..],
                                _ => {
                                    i += 1;
                                    continue;
                                }
                            };
                            out.append(self, &template[pos..i])?;
                            out.append(self, expansion)?;
                            i += 2;
                            pos = i;
                        }
                        out.append(self, &template[pos..])?;
                    }
                    cursor = end;
                    if name != "replaceAll" {
                        break;
                    }
                }
                out.append(self, &units[cursor..])?;
                out.finish(self)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn non_overlapping() {
        assert_eq!(
            super::matches(&[1, 1, 1, 2, 1, 1, 2], &[1, 1, 2]).collect::<Vec<_>>(),
            vec![1, 4]
        );
        assert_eq!(
            super::matches(&[1, 1, 1], &[1, 1]).collect::<Vec<_>>(),
            vec![0]
        );
        assert_eq!(
            super::matches(&[1, 2], &[]).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
    }
}
