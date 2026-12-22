//! One-sided forward derivatives of the serialized transform chain.
//! Keep angles unwrapped when computing slopes, even on a 360° loop.
use super::*;

impl Track {
    pub(super) fn slope(&self, phase: &Q, left: bool) -> Vec<Q> {
        let Some(period) = &self.period else {
            return vec![Q::zero(); self.keys[0].1.len()];
        };
        let i = self
            .keys
            .partition_point(|(t, _)| t < phase || (!left && t == phase))
            .clamp(1, self.keys.len() - 1);
        let (a, x) = &self.keys[i - 1];
        let (b, y) = &self.keys[i];
        let dt = (b - a) * period;
        x.iter().zip(y).map(|(l, r)| (r - l) / &dt).collect()
    }
}

impl Step {
    // Differentiate A(t)p(t)+b(t), propagating the child's velocity through
    // A and adding the motion of the parent frame, including a moving pivot.
    pub(super) fn derivative(
        &self,
        i: usize,
        p: &Point,
        speed: &Point,
        mapped: &Point,
        args: &[Range],
    ) -> Check<Point> {
        let rate = &self.rates[i];
        let d = |j: usize| Range::point(rate[j].clone());
        let axis = |j: usize| -> Check<Range> {
            match self.track.kind {
                Kind::Translate => speed[j].op("+", &d(j)),
                Kind::Scale => speed[j].op("*", &args[j])?.op("+", &p[j].op("*", &d(j))?),
                Kind::Matrix => args[j]
                    .op("*", &speed[0])?
                    .op("+", &args[j + 2].op("*", &speed[1])?),
                Kind::SkewX | Kind::SkewY => {
                    let axis = usize::from(self.track.kind == Kind::SkewY);
                    if j != axis {
                        return Ok(speed[j].clone());
                    }
                    let k = tangent(&args[0])?;
                    // d tan(θ)/dt = θ′ (1 + tan²(θ)), with θ in radians.
                    let dk = d(0)
                        .op("*", &trajectory::pi())?
                        .op("/", &scalar(180))?
                        .op("*", &scalar(1).op("+", &k.op("^", &scalar(2))?)?)?;
                    speed[j]
                        .op("+", &k.op("*", &speed[1 - j])?)?
                        .op("+", &dk.op("*", &p[1 - j])?)
                }
                Kind::Rotate => unreachable!(),
            }
        };
        if self.track.kind != Kind::Rotate {
            return Ok([axis(0)?, axis(1)?]);
        }
        let relative = [speed[0].op("-", &d(1))?, speed[1].op("-", &d(2))?];
        let v = self
            .track
            .apply_piece(&relative, &[args[0].clone(), scalar(0), scalar(0)])?;
        let w = d(0).op("*", &trajectory::pi())?.op("/", &scalar(180))?;
        let turn = |j: usize| w.op("*", &mapped[j].op("-", &args[j + 1])?);
        Ok([
            v[0].op("+", &d(1))?.op("-", &turn(1)?)?,
            v[1].op("+", &d(2))?.op("+", &turn(0)?)?,
        ])
    }
}
