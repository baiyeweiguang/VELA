//! Sparse suggestions for the proof search, never proof evidence.
use super::*;
use std::collections::BTreeSet;
impl Scene {
    pub(in crate::verify) fn events(
        &self,
        ids: &[String],
        domain: &Range,
        fuel: &mut usize,
    ) -> Check<BTreeSet<Q>> {
        let mut events = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut stack = Vec::new();
        for id in ids {
            let Some(&i) = self.ids.get(id) else { continue };
            stack.push((i, true));
            let mut parent = self.elements[i].parent;
            while let Some(i) = parent {
                if stack.len() >= 256 {
                    break;
                }
                stack.push((i, false));
                parent = self.elements[i].parent;
            }
        }
        while let Some((i, descend)) = stack.pop() {
            if visited.len() >= 256 || events.len() >= 2048 {
                break;
            }
            if !visited.insert((i, descend)) {
                continue;
            }
            charge(fuel, 1)?;
            let e = &self.elements[i];
            if descend {
                stack.extend(e.children.iter().take(128).map(|&v| (v, true)));
            }
            if let Ok(id) = reference(get(&e.node, "clip-path")) {
                if let Some(&target) = self.ids.get(id) {
                    stack.push((target, true));
                }
            }
            for a in &e.node.children {
                charge(fuel, 1)?;
                let Ok(c) = Clock::repeating(a) else { continue };
                let values = if let Some(s) = a.attrs.get("values") {
                    s.split(';').take(2050).collect::<Vec<_>>()
                } else {
                    vec![get(a, "from"), get(a, "to")]
                };
                charge(fuel, values.len())?;
                let Ok(times) = super::super::artifact::key_times(a, values.len()) else {
                    continue;
                };
                let mut phases = times.clone();
                if matches!(get(a, "attributeName"), "points" | "d")
                    && matches!(get(a, "calcMode"), "" | "linear")
                {
                    if let Some(Ok(contours)) = e.contours.get() {
                        contours.collapse_phases(&mut phases, fuel)?;
                    }
                }
                // Quadrant crossings of a linear rotation are extrema of
                // projected axes. Endpoints already cover spline progress.
                if get(a, "type") == "rotate" && matches!(get(a, "calcMode"), "" | "linear") {
                    for (v, t) in values.windows(2).zip(times.windows(2)) {
                        let (Ok(x), Ok(y)) = (numbers(v[0]), numbers(v[1])) else {
                            continue;
                        };
                        let (a, b) = (&x[0], &y[0]);
                        let mut q = (a.min(b) / int(90)).ceil() * int(90);
                        while &q < a.max(b) && phases.len() < 2048 {
                            phases.push(&t[0] + (&q - a) * (&t[1] - &t[0]) / (b - a));
                            q += int(90);
                        }
                    }
                }
                let mut start = &c.begin
                    + ((&domain.lo - &c.begin) / &c.period).floor().max(int(0)) * &c.period;
                while start < domain.hi && events.len() < 2048 {
                    for u in &phases {
                        charge(fuel, 1)?;
                        let t = &start + u * &c.period;
                        if t > domain.lo && t < domain.hi {
                            events.insert(t);
                        }
                        if events.len() >= 2048 {
                            break;
                        }
                    }
                    start += &c.period;
                }
            }
        }
        Ok(events)
    }
}
