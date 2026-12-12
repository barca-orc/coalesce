//! What side effects `coalesce run` may perform (checklist C14).

use coalesce_engine::EngineCommand;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub enum RunWriteMode {
    /// Journal only; no host commands.
    #[default]
    DryRun,
    /// Sync host + engine ticks; read batch CI from configured refs; no GitHub/Depot writes.
    ShadowObserve,
    /// Dispatch `StartBatch` + `RunCi` on coalesce refs; skip merge, notify, disarm.
    ShadowSimulate,
    /// Full queue operator.
    Live,
}

impl RunWriteMode {
    pub fn from_flags(dry_run: bool, shadow: bool, shadow_simulate: bool) -> Self {
        // Shadow flags must win over `dry_run` defaulting to true (otherwise `--shadow` never observes).
        if shadow_simulate {
            return Self::ShadowSimulate;
        }
        if shadow {
            return Self::ShadowObserve;
        }
        if dry_run {
            return Self::DryRun;
        }
        Self::Live
    }

    pub fn dispatches_commands(self) -> bool {
        !matches!(self, Self::DryRun | Self::ShadowObserve)
    }

    pub fn dispatches_ci(self) -> bool {
        matches!(self, Self::Live | Self::ShadowSimulate)
    }

    pub fn writes_github_outcomes(self) -> bool {
        self == Self::Live
    }

    pub fn may_dispatch(self, cmd: &EngineCommand) -> bool {
        match self {
            Self::DryRun | Self::ShadowObserve => false,
            Self::Live => true,
            Self::ShadowSimulate => matches!(
                cmd,
                EngineCommand::StartBatch { .. }
                    | EngineCommand::RunCi { .. }
                    | EngineCommand::RunTipChecks { .. }
            ),
        }
    }
}
