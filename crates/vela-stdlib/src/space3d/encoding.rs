use crate::path::Verb;
pub use crate::svg::encoding::authored_static;
use crate::svg::encoding::{encode, Path};
pub fn projected(line: &super::paths::Polyline, digits: i32, vertices: usize) -> String {
    let mut path = Path {
        commands: Vec::with_capacity(line.verbs.len()),
        points: Vec::with_capacity(vertices),
    };
    for &v in line.verbs.iter() {
        match v {
            Verb::Close => path.commands.push(b'Z'),
            Verb::Line(x, y) | Verb::Move(x, y) => {
                let [Some(x), Some(y)] = [x, y].map(|v| super::paths::grid(v, digits)) else {
                    return line.svg(digits);
                };
                path.commands.push(if matches!(v, Verb::Line(..)) {
                    b'L'
                } else {
                    b'M'
                });
                path.points.push([x, y]);
            }
            _ => unreachable!("projection emitted a non-linear path"),
        }
    }
    encode(&path, digits as usize)
}
