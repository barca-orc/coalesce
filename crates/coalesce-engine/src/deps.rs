use crate::ids::PullRequestId;
use crate::queue::{QueueItem, QueueItemStatus};
use std::collections::{HashMap, HashSet};

/// PRs in `queue` that list `evicted` as a direct `depends_on` target.
pub fn direct_dependents(queue: &[QueueItem], evicted: PullRequestId) -> Vec<PullRequestId> {
    queue
        .iter()
        .filter(|item| item.depends_on.contains(&evicted))
        .map(|item| item.pr)
        .collect()
}

/// All queued PRs that depend on `root`, directly or transitively.
pub fn transitive_dependents(queue: &[QueueItem], root: PullRequestId) -> Vec<PullRequestId> {
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    let mut out = Vec::new();
    while let Some(pr) = stack.pop() {
        for child in direct_dependents(queue, pr) {
            if seen.insert(child) {
                out.push(child);
                stack.push(child);
            }
        }
    }
    out
}

/// Adding `new_pr` with `new_deps` would create a depends-on cycle in the combined graph.
pub fn would_create_cycle(
    queue: &[QueueItem],
    new_pr: PullRequestId,
    new_deps: &[PullRequestId],
) -> bool {
    let mut graph: HashMap<PullRequestId, Vec<PullRequestId>> = HashMap::new();
    for item in queue {
        graph.insert(item.pr, item.depends_on.clone());
    }
    graph.insert(new_pr, new_deps.to_vec());

    fn reaches(
        from: PullRequestId,
        target: PullRequestId,
        graph: &HashMap<PullRequestId, Vec<PullRequestId>>,
        visiting: &mut HashSet<PullRequestId>,
    ) -> bool {
        if from == target {
            return true;
        }
        if !visiting.insert(from) {
            return false;
        }
        let Some(deps) = graph.get(&from) else {
            visiting.remove(&from);
            return false;
        };
        for dep in deps {
            if *dep == target || reaches(*dep, target, graph, visiting) {
                visiting.remove(&from);
                return true;
            }
        }
        visiting.remove(&from);
        false
    }

    for dep in new_deps {
        if *dep == new_pr {
            return true;
        }
        let mut visiting = HashSet::new();
        if reaches(*dep, new_pr, &graph, &mut visiting) {
            return true;
        }
    }
    false
}

/// First rejected prerequisite anywhere in the unmerged dependency chain.
pub fn evicted_dependency(item: &QueueItem, queue: &[QueueItem]) -> Option<PullRequestId> {
    let mut stack: Vec<_> = item.depends_on.iter().rev().copied().collect();
    let mut seen = HashSet::new();
    while let Some(pr) = stack.pop() {
        if !seen.insert(pr) {
            continue;
        }
        let Some(dependency) = queue.iter().find(|queued| queued.pr == pr) else {
            continue;
        };
        match dependency.status {
            QueueItemStatus::Evicted { .. } => return Some(pr),
            QueueItemStatus::Merged => {}
            _ => stack.extend(dependency.depends_on.iter().rev().copied()),
        }
    }
    None
}

/// Whether `item` may sit in `Pending` (dependencies enqueued and ordered, or merged).
pub fn dependencies_ready_for_pending(item: &QueueItem, queue: &[QueueItem]) -> bool {
    if evicted_dependency(item, queue).is_some() {
        return false;
    }
    let item_index = queue.iter().position(|q| q.pr == item.pr);
    let Some(item_index) = item_index else {
        return false;
    };

    for dep in &item.depends_on {
        let Some(dep_item) = queue.iter().find(|q| q.pr == *dep) else {
            return false;
        };
        match &dep_item.status {
            QueueItemStatus::Merged => continue,
            QueueItemStatus::Evicted { .. } => return false,
            _ => {
                let dep_index = queue.iter().position(|q| q.pr == *dep).unwrap();
                if dep_index > item_index {
                    return false;
                }
            }
        }
    }
    true
}

/// Whether a `Pending` PR may be added to the forming batch `batch_prs`.
pub fn batch_dependencies_satisfied(
    pr: PullRequestId,
    batch_prs: &[PullRequestId],
    queue: &[QueueItem],
) -> bool {
    let Some(item) = queue.iter().find(|q| q.pr == pr) else {
        return false;
    };
    if item.status != QueueItemStatus::Pending {
        return false;
    }
    stack_dependencies_satisfied(item, batch_prs, queue)
}

/// Dependencies that are on the target or included ahead of this PR in the tested tree.
pub fn stack_dependencies_satisfied(
    item: &QueueItem,
    predecessors: &[PullRequestId],
    queue: &[QueueItem],
) -> bool {
    for dep in &item.depends_on {
        if queue
            .iter()
            .find(|q| q.pr == *dep)
            .is_some_and(|d| matches!(d.status, QueueItemStatus::Merged))
        {
            continue;
        }
        if predecessors.contains(dep) {
            continue;
        }
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(pr: u64, deps: &[u64]) -> QueueItem {
        QueueItem {
            pr: PullRequestId(pr),
            status: QueueItemStatus::Pending,
            priority: 0,
            integration_deferred: false,
            depends_on: deps.iter().map(|d| PullRequestId(*d)).collect(),
            lane: String::new(),
            max_batch_size_override: None,
            arm_generation: 0,
        }
    }

    #[test]
    fn detects_cycle() {
        let queue = vec![item(2, &[1])];
        assert!(would_create_cycle(
            &queue,
            PullRequestId(1),
            &[PullRequestId(2)]
        ));
        assert!(!would_create_cycle(
            &queue,
            PullRequestId(3),
            &[PullRequestId(1)]
        ));
    }

    #[test]
    fn evicted_dependency_detected() {
        let mut one = item(1, &[]);
        one.status = QueueItemStatus::Evicted {
            reason: "red".into(),
        };
        let mut two = item(2, &[1]);
        two.status = QueueItemStatus::WaitingForDependencies;
        let queue = vec![two, one];
        let waiter = &queue[0];
        assert_eq!(evicted_dependency(waiter, &queue), Some(PullRequestId(1)));
    }

    #[test]
    fn transitive_dependents_order() {
        let queue = vec![item(1, &[]), item(2, &[1]), item(3, &[2])];
        assert_eq!(
            transitive_dependents(&queue, PullRequestId(1)),
            vec![PullRequestId(2), PullRequestId(3)]
        );
    }
}
