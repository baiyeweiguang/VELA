//! One-sided forward derivatives of the serialized transform chain.
//! Keep angles unwrapped when computing slopes, even on a 360° loop.
use super::*;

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
        let d = |j: usize| rate[j].clone();
        let axis = |j: usize| -> Check<Range> {
            match self.track.kind {
                Kind::Translate => speed[j].add(&d(j)),
                Kind::Scale => speed[j].mul(&args[j])?.add(&p[j].mul(&d(j))?),
                Kind::Matrix => args[j].mul(&speed[0])?.add(&args[j + 2].mul(&speed[1])?),
                Kind::SkewX | Kind::SkewY => {
                    let axis = usize::from(self.track.kind == Kind::SkewY);
                    if j != axis {
                        return Ok(speed[j].clone());
                    }
                    let k = tangent(&args[0])?;
                    // d tan(θ)/dt = θ′ (1 + tan²(θ)), with θ in radians.
                    let dk = d(0)
                        .mul(&trajectory::pi())?
                        .div(&scalar(180))?
                        .mul(&scalar(1).add(&k.square()?)?)?;
                    speed[j]
                        .add(&k.mul(&speed[1 - j])?)?
                        .add(&dk.mul(&p[1 - j])?)
                }
                Kind::Rotate => unreachable!(),
            }
        };
        if self.track.kind != Kind::Rotate {
            return Ok([axis(0)?, axis(1)?]);
        }
        let relative = [speed[0].sub(&d(1))?, speed[1].sub(&d(2))?];
        let v = self
            .track
            .apply_piece(&relative, &[args[0].clone(), scalar(0), scalar(0)])?;
        let w = d(0).mul(&trajectory::pi())?.div(&scalar(180))?;
        let turn = |j: usize| w.mul(&mapped[j].sub(&args[j + 1])?);
        Ok([
            v[0].add(&d(1))?.sub(&turn(1)?)?,
            v[1].add(&d(2))?.add(&turn(0)?)?,
        ])
    }
}
