use super::SourceId;

pub(crate) type Res<T> = Result<T, Failure>;
pub(crate) type Count = usize;

#[derive(Debug)]
pub(crate) struct Failure {
    pub code: &'static str,
    pub at: SourceId,
    pub message: String,
    pub metric: Option<(&'static str, Count)>,
}

impl Failure {
    pub fn internal(at: SourceId, message: impl Into<String>) -> Self {
        Self {
            code: "E_BACKEND",
            at,
            message: message.into(),
            metric: None,
        }
    }
    pub fn geometry(at: SourceId, message: impl Into<String>) -> Self {
        Self {
            code: "E_3D",
            ..Self::internal(at, message)
        }
    }
    pub fn budget(at: SourceId, message: impl Into<String>) -> Self {
        Self {
            code: "E_BUDGET",
            ..Self::internal(at, message)
        }
    }
    fn exceeded(at: SourceId, metric: &'static str, used: Count) -> Self {
        Self {
            metric: Some((metric, used)),
            ..Self::budget(at, format!("Budget exceeded for {metric}"))
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub steps: Count,
    pub allocation: Count,
    pub string: Count,
}

pub(crate) struct Budget<'a> {
    pub limits: Limits,
    pub steps: Count,
    pub allocated: Count,
    pub frame: usize,
    until_check: u32,
    cancelled: Box<dyn FnMut() -> bool + 'a>,
}

impl<'a> Budget<'a> {
    pub fn new(
        limits: Limits,
        steps: Count,
        allocated: Count,
        cancelled: impl FnMut() -> bool + 'a,
    ) -> Self {
        Self {
            limits,
            steps,
            allocated,
            frame: 0,
            until_check: 1,
            cancelled: Box::new(cancelled),
        }
    }

    pub fn check_cancelled(&mut self, at: SourceId) -> Res<()> {
        if (self.cancelled)() {
            return Err(Failure::budget(at, "Compilation canceled"));
        }
        Ok(())
    }

    // Long numerical loops must remain interruptible even when charged once.
    #[inline]
    pub fn poll(&mut self, at: SourceId) -> Res<()> {
        self.until_check -= 1;
        if self.until_check == 0 {
            self.until_check = 2048;
            self.check_cancelled(at)?;
        }
        Ok(())
    }

    pub fn charge(&mut self, at: SourceId, work: Count, bytes: Count) -> Res<()> {
        let overflow = || Failure::budget(at, "3D operation counter overflow");
        let steps = self.steps.checked_add(work).ok_or_else(overflow)?;
        self.allocated = self.allocated.checked_add(bytes).ok_or_else(overflow)?;
        self.steps = steps;
        if self.steps > self.limits.steps {
            return Err(Failure::exceeded(at, "steps", self.steps));
        }
        if self.allocated > self.limits.allocation {
            return Err(Failure::exceeded(at, "allocation", self.allocated));
        }
        self.poll(at)
    }

    pub fn check_length(&self, at: SourceId, length: Count) -> Res<()> {
        if length > self.limits.string {
            return Err(Failure::exceeded(at, "string", length));
        }
        Ok(())
    }

    pub fn string(&mut self, at: SourceId, length: Count) -> Res<()> {
        let bytes = length
            .checked_mul(4)
            .ok_or_else(|| Failure::exceeded(at, "string", length))?;
        self.charge(at, 1 + length / 64, bytes)?;
        self.check_length(at, length)
    }
}

impl From<Failure> for crate::Error {
    fn from(err: Failure) -> Self {
        crate::Error::new(err.at, err.code, err.message)
    }
}
