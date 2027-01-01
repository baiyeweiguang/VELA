//! Sampling never advances simulation. A history and its checkpoints belong to
//! a single transition function, initial state and step size.
use super::*;
use std::{collections::BTreeMap, sync::Mutex};
type Step<S, E> = dyn Fn(&S, &E, usize) -> Result<S> + Send + Sync;
/// Immutable event log with sparse checkpoints. Events[k] changes S[k+1].
pub struct History<S, E> {
    events: Arc<[E]>,
    step: Arc<Step<S, E>>,
    stride: usize,
    checkpoints: Mutex<BTreeMap<usize, Arc<S>>>,
}
impl<S, E> History<S, E> {
    pub fn new(
        state: S,
        events: Arc<[E]>,
        stride: usize,
        step: impl Fn(&S, &E, usize) -> Result<S> + Send + Sync + 'static,
    ) -> Self {
        Self {
            events,
            step: Arc::new(step),
            stride: stride.max(1),
            checkpoints: Mutex::new(BTreeMap::from([(0, Arc::new(state))])),
        }
    }
    pub fn revise(&self, events: Arc<[E]>) -> Self
    where
        E: Eq,
    {
        self.revise_by(events, E::eq)
    }
    /// The equivalence relation must preserve every input visible to the
    /// transition, including the sign of floating point zero.
    pub fn revise_by(&self, events: Arc<[E]>, same: impl Fn(&E, &E) -> bool) -> Self {
        let prefix = self
            .events
            .iter()
            .zip(events.iter())
            .take_while(|(a, b)| same(a, b))
            .count();
        let shared = self
            .checkpoints
            .lock()
            .unwrap()
            .range(..=prefix)
            .map(|(&k, s)| (k, s.clone()))
            .collect();
        Self {
            events,
            step: self.step.clone(),
            stride: self.stride,
            checkpoints: Mutex::new(shared),
        }
    }
    pub fn observe(&self, k: usize, cancel: &CancelToken, stats: &mut Stats) -> Result<Arc<S>> {
        if k > self.events.len() {
            return Err(Error::new("E_TIME", "State beyond input history", 0));
        }
        cancel.check()?;
        let (start, mut state) = {
            let c = self.checkpoints.lock().unwrap();
            let (&i, s) = c.range(..=k).next_back().unwrap();
            (i, s.clone())
        };
        for i in start..k {
            cancel.check()?;
            state = Arc::new((self.step)(&state, &self.events[i], i)?);
            stats.add("state_steps", 1);
            if (i + 1) % self.stride == 0 {
                self.checkpoints
                    .lock()
                    .unwrap()
                    .entry(i + 1)
                    .or_insert_with(|| state.clone());
            }
        }
        Ok(state)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edge_times() {
        assert_eq!(Time(i64::MIN, 1 << 63).normalized().unwrap(), Time(-1, 1));
        assert_eq!(Time(1, 3).offset(40, 60).unwrap(), Time(1, 1));
        assert_eq!(Time(1, 29).sample_index(44100).unwrap(), 1521);
    }
    #[test]
    fn signed_zero_changes_checkpoint() {
        let h = History::new(false, Arc::new([0.0_f64]), 1, |_, x, _| {
            Ok(x.is_sign_negative())
        });
        let c = CancelToken::default();
        let mut s = Stats::default();
        assert!(!*h.observe(1, &c, &mut s).unwrap());
        let h = h.revise_by(Arc::new([-0.0]), |a, b| a.to_bits() == b.to_bits());
        assert!(*h.observe(1, &c, &mut s).unwrap());
    }
    #[test]
    fn replay_after_edit() {
        let h = History::new(0, Arc::new([1, 2, 3, 4, 5]), 2, |a, b, _| Ok(a + b));
        let c = CancelToken::default();
        let mut s = Stats::default();
        assert_eq!(*h.observe(5, &c, &mut s).unwrap(), 15);
        let fork = h.revise(Arc::new([1, 2, 3, 5, 5]));
        assert!(Arc::ptr_eq(
            &fork.observe(2, &c, &mut s).unwrap(),
            &h.observe(2, &c, &mut s).unwrap()
        ));
        assert_eq!(*fork.observe(4, &c, &mut s).unwrap(), 11);
        assert_eq!(*h.observe(4, &c, &mut s).unwrap(), 10);
        assert_eq!(s.0["state_steps"], 7);
    }
}
