//! Classify a failed CI job as base / flake / real before blame rejects anyone.
//!
//! **Base** and **flake** mean *reject nobody*; only **real** failures should evict.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailureClass {
    /// Target branch / tip already red for this signal (`develop_red`).
    Base,
    /// Retry cleared the failure or the run is marked non-deterministic.
    Flake,
    /// Actionable batch failure; blame may identify culprits.
    Real,
}

impl FailureClass {
    pub const fn rejects_nobody(self) -> bool {
        matches!(self, Self::Base | Self::Flake)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CiJobObservation {
    pub failed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassifyFailureInput {
    pub batch_failed: bool,
    pub tip_failed: bool,
    pub retry: Option<CiJobObservation>,
    pub deterministic: bool,
}

pub fn classify_failure(input: &ClassifyFailureInput) -> FailureClass {
    if input.tip_failed {
        return FailureClass::Base;
    }
    if !input.deterministic {
        return FailureClass::Flake;
    }
    if let Some(retry) = &input.retry {
        if input.batch_failed && !retry.failed {
            return FailureClass::Flake;
        }
    }
    if input.batch_failed {
        return FailureClass::Real;
    }
    FailureClass::Real
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tip_red_is_base() {
        let c = classify_failure(&ClassifyFailureInput {
            batch_failed: true,
            tip_failed: true,
            retry: None,
            deterministic: true,
        });
        assert_eq!(c, FailureClass::Base);
        assert!(c.rejects_nobody());
    }

    #[test]
    fn non_deterministic_is_flake() {
        let c = classify_failure(&ClassifyFailureInput {
            batch_failed: true,
            tip_failed: false,
            retry: None,
            deterministic: false,
        });
        assert_eq!(c, FailureClass::Flake);
    }

    #[test]
    fn retry_pass_is_flake() {
        let c = classify_failure(&ClassifyFailureInput {
            batch_failed: true,
            tip_failed: false,
            retry: Some(CiJobObservation { failed: false }),
            deterministic: true,
        });
        assert_eq!(c, FailureClass::Flake);
    }

    #[test]
    fn batch_only_failure_is_real() {
        let c = classify_failure(&ClassifyFailureInput {
            batch_failed: true,
            tip_failed: false,
            retry: None,
            deterministic: true,
        });
        assert_eq!(c, FailureClass::Real);
        assert!(!c.rejects_nobody());
    }
}
