//! Encode compact polylines in integer coordinates on the original decimal
//! grid so relative moves cannot introduce drift.

pub(crate) struct Path {
    pub commands: Vec<u8>,
    pub points: Vec<[i128; 2]>,
}

fn coordinate(text: &str, digits: usize) -> Option<i128> {
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    let pad = digits.checked_sub(frac.len())?;
    let n = format!("{whole}{frac}")
        .parse::<i128>()
        .ok()?
        .checked_mul(10i128.pow(pad as u32))?;
    // Deltas between any two supported coordinates must also be representable.
    (n.unsigned_abs() < 1 << 126).then_some(n)
}

fn number(n: i128, digits: usize) -> String {
    if n == 0 || digits == 0 {
        return n.to_string();
    }
    let mut s = format!("{:0digits$}", n.unsigned_abs());
    s.insert(s.len() - digits, '.');
    let mut end = s.len();
    while s.as_bytes()[end - 1] == b'0' {
        end -= 1;
    }
    if s.as_bytes()[end - 1] == b'.' {
        end -= 1;
    }
    s.truncate(end);
    if n < 0 {
        s.insert(0, '-');
    }
    s
}

fn sep(decimal: bool, next: &str) -> &'static str {
    if next.starts_with('-') || decimal && next.starts_with('.') {
        ""
    } else {
        " "
    }
}

struct Link {
    parent: Option<usize>,
    part: String,
}

#[derive(Default)]
struct State {
    cost: usize,
    skip: u8,
    decimal: bool,
    link: Option<usize>,
}

// Each state records which command could be omitted next. Retain only the
// cheapest prefix for that state, with a backpointer for reconstruction.
pub(crate) fn encode(path: &Path, digits: usize) -> String {
    let mut prev = [0; 2];
    let mut start = prev;
    let mut states = vec![State::default()];
    let mut links = Vec::new();
    let mut pos = 0;
    for &op in &path.commands {
        let best = states.iter().min_by_key(|s| s.cost).unwrap();
        if op == b'Z' {
            let link = Some(links.len());
            links.push(Link {
                parent: best.link,
                part: "Z".into(),
            });
            states = vec![State {
                cost: best.cost + 1,
                link,
                ..State::default()
            }];
            prev = start;
            continue;
        }
        let p = path.points[pos];
        let mut next = Vec::with_capacity(6);
        for relative in [false, true] {
            if relative && pos == 0 {
                continue;
            }
            let value = |i: usize| number(if relative { p[i] - prev[i] } else { p[i] }, digits);
            let (x, y) = (value(0), value(1));
            for action in [op, b'H', b'V'] {
                let mut arg = match action {
                    b'H' if op == b'L' && p[1] == prev[1] => x.clone(),
                    b'V' if op == b'L' && p[0] == prev[0] => y.clone(),
                    b'H' | b'V' => continue,
                    _ => format!("{x}{}{y}", sep(x.contains('.'), &y)),
                };
                let cmd = if relative {
                    action.to_ascii_lowercase()
                } else {
                    action
                };
                let mut prefix = cmd as char;
                let mut parent = best;
                if let Some(state) = states.iter().find(|s| s.skip == cmd) {
                    let space = sep(state.decimal, &arg);
                    if state.cost + space.len() <= best.cost + 1 {
                        prefix = if space.is_empty() { '\0' } else { ' ' };
                        parent = state;
                    }
                }
                if prefix != '\0' {
                    arg.insert(0, prefix);
                }
                next.push(State {
                    cost: parent.cost + arg.len(),
                    skip: match cmd {
                        b'M' => b'L',
                        b'm' => b'l',
                        v => v,
                    },
                    decimal: if action == b'H' { &x } else { &y }.contains('.'),
                    link: Some(links.len()),
                });
                links.push(Link {
                    parent: parent.link,
                    part: arg,
                });
            }
        }
        states = next;
        prev = p;
        if op == b'M' {
            start = p;
        }
        pos += 1;
    }
    let best = states.iter().min_by_key(|s| s.cost).unwrap();
    let mut link = best.link;
    let mut chunks = Vec::with_capacity(path.commands.len());
    while let Some(i) = link {
        chunks.push(&links[i].part);
        link = links[i].parent;
    }
    let mut out = String::with_capacity(best.cost);
    for chunk in chunks.into_iter().rev() {
        out.push_str(chunk);
    }
    out
}

// Authored paths may omit a lineto command. Accept only bounded decimals and
// absolute M/L/Z paths. Any other grammar is preserved byte-for-byte.
fn authored_path(mut input: &str) -> Option<Path> {
    fn separator(s: &str) -> Option<&str> {
        if s.starts_with(' ') {
            Some(s.trim_start_matches(' '))
        } else if let Some(rest) = s.strip_prefix(',') {
            Some(rest.strip_prefix(' ').unwrap_or(rest))
        } else {
            s.starts_with('-').then_some(s)
        }
    }
    fn token(s: &str) -> Option<(i128, &str)> {
        let body = s.strip_prefix('-').unwrap_or(s);
        let whole = body.bytes().take_while(u8::is_ascii_digit).count();
        if whole > 12 {
            return None;
        }
        let mut rest = &body[whole..];
        if let Some(after) = rest.strip_prefix('.') {
            let frac = after.bytes().take_while(u8::is_ascii_digit).count();
            if !(1..=6).contains(&frac) {
                return None;
            }
            rest = &after[frac..];
        } else if whole == 0 {
            return None;
        }
        Some((coordinate(&s[..s.len() - rest.len()], 6)?, rest))
    }
    let mut commands = Vec::new();
    let mut points = Vec::new();
    while !input.is_empty() {
        let rest = input.trim_start_matches(' ');
        let cmd = match rest.as_bytes().first()? {
            &op @ (b'M' | b'L' | b'Z') => {
                input = &rest[1..];
                if op != b'Z' {
                    input = input.trim_start_matches(' ');
                }
                op
            }
            _ => {
                input = separator(input)?;
                b'L'
            }
        };
        if (commands.is_empty() || commands.last() == Some(&b'Z')) && cmd != b'M' {
            return None;
        }
        commands.push(cmd);
        if cmd == b'Z' {
            continue;
        }
        let (x, rest) = token(input)?;
        let (y, rest) = token(separator(rest)?)?;
        points.push([x, y]);
        input = rest;
    }
    (!commands.is_empty()).then_some(Path { commands, points })
}

pub fn authored_static(data: &str) -> Option<String> {
    authored_path(data).map(|p| encode(&p, 6))
}

pub fn compact<H: crate::host::Resources>(
    vm: &mut H,
    at: usize,
    data: &str,
) -> crate::Result<Option<String>> {
    let size = data.len();
    vm.budget().charge(at, 1 + size / 8, 96 + size * 4)?;
    if data.contains('A') {
        return Ok(None);
    }
    vm.budget().charge(at, size / 3 * 4, size / 3 * 384)?;
    Ok(authored_static(data))
}
