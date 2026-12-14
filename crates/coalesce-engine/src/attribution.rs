use crate::ids::PullRequestId;
use crate::machine::{BatchFailureAction, BatchFailurePolicy, CiFailureKind};
use coalesce_attribution::{
    incorporate_log_odds, plan_from_belief, AttributionAction, AttributionConfig, CulpritBelief,
    CulpritSupport, LogOddsEvidence, PlanContext,
};

pub fn u64_to_pr(id: u64) -> PullRequestId {
    PullRequestId(id)
}

fn suspects_from_prs(pull_requests: &[PullRequestId]) -> Vec<u64> {
    pull_requests.iter().map(|p| p.0).collect()
}

pub fn belief_from_event(
    pull_requests: &[PullRequestId],
    prior: Option<CulpritBelief>,
    evidence: Option<&LogOddsEvidence>,
    default_support: CulpritSupport,
) -> CulpritBelief {
    let suspects = suspects_from_prs(pull_requests);
    let mut belief = prior.unwrap_or_else(|| CulpritBelief::uniform(&suspects, default_support));
    if belief.order != suspects {
        belief = CulpritBelief::uniform(&suspects, belief.support);
    }
    if let Some(ev) = evidence {
        belief = incorporate_log_odds(&belief, ev);
    }
    belief
}

pub fn plan_action_to_batch_failure(action: AttributionAction) -> BatchFailureAction {
    match action {
        AttributionAction::Evict(v) => {
            BatchFailureAction::Evict(v.into_iter().map(|(id, r)| (u64_to_pr(id), r)).collect())
        }
        AttributionAction::Probe { probe, defer } => BatchFailureAction::Bisect {
            probe: probe.into_iter().map(u64_to_pr).collect(),
            defer: defer
                .into_iter()
                .map(|seg| seg.into_iter().map(u64_to_pr).collect())
                .collect(),
        },
    }
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_batch_failure_with_attribution(
    pull_requests: &[PullRequestId],
    reason: &str,
    kind: CiFailureKind,
    policy: BatchFailurePolicy,
    belief: Option<CulpritBelief>,
    evidence: Option<&LogOddsEvidence>,
    config: &AttributionConfig,
    solo_unknown_tip_validation: bool,
) -> (BatchFailureAction, CulpritBelief) {
    if solo_unknown_tip_validation && !pull_requests.is_empty() {
        let mut belief = belief_from_event(pull_requests, belief, evidence, CulpritSupport::Solo);
        if pull_requests.len() == 1 {
            return (BatchFailureAction::ValidateTip, belief);
        }
        // Even strong interaction evidence must not authorize a group eviction.
        if belief.support == CulpritSupport::NWay {
            belief.support = CulpritSupport::Solo;
        }
        let action = plan_action_to_batch_failure(plan_from_belief(
            &belief,
            reason,
            config,
            PlanContext {
                support: belief.support,
            },
        ));
        return (action, belief);
    }
    let favor_interaction = matches!(
        policy,
        BatchFailurePolicy::Standard | BatchFailurePolicy::FavorQueueHeadOnInteraction
    );
    if favor_interaction && kind == CiFailureKind::Interaction && pull_requests.len() > 1 {
        let head = pull_requests[0];
        let eviction_reason =
            format!("interaction failure in batch; queue favors earlier PR ({head}); {reason}");
        let evictions = pull_requests[1..]
            .iter()
            .copied()
            .map(|pr| (pr, eviction_reason.clone()))
            .collect();
        let suspects = suspects_from_prs(pull_requests);
        let b = belief
            .unwrap_or_else(|| CulpritBelief::uniform(&suspects, CulpritSupport::Interaction));
        return (BatchFailureAction::FavorHead { head, evictions }, b);
    }

    let bisect_unknown = matches!(
        policy,
        BatchFailurePolicy::Standard | BatchFailurePolicy::BisectOnUnknown
    );
    if bisect_unknown && matches!(kind, CiFailureKind::Unknown) && pull_requests.len() > 1 {
        let b = belief_from_event(pull_requests, belief, evidence, CulpritSupport::Solo);
        let action = plan_action_to_batch_failure(plan_from_belief(
            &b,
            reason,
            config,
            PlanContext { support: b.support },
        ));
        return (action, b);
    }

    let b = belief_from_event(pull_requests, belief, evidence, CulpritSupport::Unknown);
    (
        BatchFailureAction::Evict(
            pull_requests
                .iter()
                .copied()
                .map(|pr| (pr, reason.to_owned()))
                .collect(),
        ),
        b,
    )
}

/// After a passing probe under an active session, replan on suspects still in play.
pub fn replan_after_probe_pass(
    session_belief: &CulpritBelief,
    reason: &str,
    config: &AttributionConfig,
) -> BatchFailureAction {
    let active: Vec<u64> = session_belief
        .order
        .iter()
        .copied()
        .filter(|id| session_belief.score(*id) > f64::EPSILON)
        .collect();
    if active.len() <= 1 {
        let action = plan_from_belief(
            &session_belief.retain_ids(&active),
            reason,
            config,
            PlanContext {
                support: session_belief.support,
            },
        );
        return plan_action_to_batch_failure(action);
    }
    let restricted = session_belief.retain_ids(&active);
    plan_action_to_batch_failure(plan_from_belief(
        &restricted,
        reason,
        config,
        PlanContext {
            support: session_belief.support,
        },
    ))
}
