//! SVG path-data lexer shared by Path2D, extrusion and static validation.
//! Read one command at a time so consumers can meter work as they go.
use crate::{Error, Result};

#[derive(Debug, Clone)]
pub(crate) struct Command {
    pub op: u8,
    pub relative: bool,
    pub args: [f64; 7],
    pub len: usize,
}

impl Command {
    pub(super) fn letter(&self) -> u8 {
        if self.relative {
            self.op.to_ascii_lowercase()
        } else {
            self.op
        }
    }
}

pub(super) fn coordinates(op: u8) -> &'static [&'static str] {
    match op {
        b'M' | b'L' | b'T' => &["x", "y"],
        b'H' => &["x"],
        b'V' => &["y"],
        b'C' => &["x1", "y1", "x2", "y2", "x", "y"],
        b'S' => &["x2", "y2", "x", "y"],
        b'Q' => &["x1", "y1", "x", "y"],
        b'A' => &[
            "rx",
            "ry",
            "angle",
            "large-arc-flag",
            "sweep-flag",
            "x",
            "y",
        ],
        b'Z' => &[],
        _ => unreachable!(),
    }
}

pub(crate) struct Commands<'a> {
    data: &'a str,
    at: usize,
    offset: usize,
    subpath: usize,
    segment: usize,
    op: u8,
    relative: bool,
}

impl<'a> Commands<'a> {
    pub fn new(data: &'a str, at: usize) -> Self {
        let mut reader = Self {
            data,
            at,
            offset: 0,
            subpath: 0,
            segment: 0,
            op: 0,
            relative: false,
        };
        reader.space();
        if data[reader.offset..].trim_end() == "none" {
            reader.offset = data.len();
        }
        reader
    }

    fn peek(&self) -> Option<u8> {
        self.data.as_bytes().get(self.offset).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.offset += 1;
        }
    }

    fn error(&self, reason: &str, name: &str) -> Error {
        let prefix = if name.is_empty() {
            String::new()
        } else {
            format!(", {name}")
        };
        let snippet: String = self.data[self.offset.saturating_sub(10)..]
            .chars()
            .take(self.offset.min(10) + 15)
            .collect();
        let snippet = snippet
            .replace('\\', "\\\\")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t");
        let quoted = if snippet.contains('\'') && !snippet.contains('"') {
            format!("\"{snippet}\"")
        } else {
            format!("'{}'", snippet.replace('\'', "\\'"))
        };
        let mut error = Error::new(
            self.at,
            "E_SVG_PATH",
            format!(
                "d: Subpath {}, segment {}{prefix}: {reason} at character {} near {quoted}",
                self.subpath,
                self.segment,
                self.offset + 1,
            ),
        );
        error.details.insert("attribute".into(), "d".into());
        error.details.insert("subpath".into(), self.subpath.into());
        error.details.insert("segment".into(), self.segment.into());
        error.details.insert(
            "coordinate".into(),
            if name.is_empty() {
                serde_json::Value::Null
            } else {
                name.into()
            },
        );
        error
            .details
            .insert("value_offset".into(), self.offset.into());
        error
    }

    fn number(&mut self, name: &str) -> Result<f64> {
        let bytes = self.data.as_bytes();
        let mut i = self.offset;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let start = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        let digits = i - start;
        if bytes.get(i) == Some(&b'.') {
            i += 1;
            let decimal = i;
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if digits == 0 && i == decimal {
                return Err(self.error("Expected a finite number", name));
            }
        } else if digits == 0 {
            return Err(self.error("Expected a finite number", name));
        }
        if matches!(bytes.get(i), Some(b'e' | b'E')) {
            let exp = i;
            i += 1;
            if matches!(bytes.get(i), Some(b'+' | b'-')) {
                i += 1;
            }
            let start = i;
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i == start {
                // The exponent is optional. Invalid trailing text belongs
                // to the following coordinate for diagnostic purposes.
                i = exp;
            }
        }
        let value = self.data[self.offset..i]
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite())
            .ok_or_else(|| self.error("Expected a finite number", name))?;
        self.offset = i;
        Ok(value)
    }

    pub fn next(&mut self) -> Result<Option<Command>> {
        self.next_with(|_| {})
    }

    // Verification consumes the original decimal slices, before f64 rounding.
    pub(crate) fn next_with(
        &mut self,
        mut coordinate: impl FnMut(&'a str),
    ) -> Result<Option<Command>> {
        let Some(byte) = self.peek() else {
            return Ok(None);
        };
        let mut fresh = b"MmLlHhVvCcSsQqTtAaZz".contains(&byte);
        if fresh {
            self.op = byte.to_ascii_uppercase();
            self.relative = byte.is_ascii_lowercase();
            self.offset += 1;
            self.space();
        }
        if self.op == 0 || (self.subpath == 0 && self.op != b'M') {
            return Err(self.error("Expected a moveto command (M or m)", ""));
        }
        if self.op == b'M' {
            self.subpath += 1;
            self.segment = 0;
        }
        self.segment += 1;
        let op = self.op;
        let names = coordinates(op);
        let mut args = [0.; 7];
        for (i, &name) in names.iter().enumerate() {
            if !fresh && self.peek() == Some(b',') {
                self.offset += 1;
                self.space();
            }
            fresh = false;
            let start = self.offset;
            if name.ends_with("flag") {
                // Arc flags consume a single digit, including packed forms.
                let Some(digit @ (b'0' | b'1')) = self.peek() else {
                    return Err(self.error("Expected 0 or 1", name));
                };
                args[i] = f64::from(digit - b'0');
                self.offset += 1;
            } else {
                args[i] = self.number(name)?;
            }
            coordinate(&self.data[start..self.offset]);
            self.space();
        }
        self.op = match op {
            b'M' => b'L',
            b'Z' => 0,
            _ => op,
        };
        Ok(Some(Command {
            op,
            relative: self.relative,
            args,
            len: names.len(),
        }))
    }
}

pub fn path_signature(data: &str, at: usize) -> Result<Vec<u8>> {
    let mut commands = Commands::new(data, at);
    let mut signature = Vec::new();
    while let Some(command) = commands.next()? {
        signature.push(command.op);
    }
    Ok(signature)
}
