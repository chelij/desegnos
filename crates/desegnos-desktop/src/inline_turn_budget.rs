pub(super) const MAX_AGENT_STEPS: usize = 24;

const TURNS_BEFORE_STALL_NUDGE: u8 = 4;
const TURNS_AFTER_STALL_NUDGE: u8 = 2;

pub(super) const STALL_NUDGE: &str = "The last four tool turns did not change the draft. Make the requested edit now, or finish with a brief explanation. Do not repeat unchanged calls.";

pub(super) fn budget_nudge(step_idx: usize) -> Option<&'static str> {
    (step_idx == MAX_AGENT_STEPS - 2).then_some(
        "Two editing turns remain. Batch any remaining edits now, then use get_canvas if you changed code and finish.",
    )
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Stall {
    Continue,
    Nudge,
    Abort,
}

#[derive(Default)]
pub(super) struct TurnBudget {
    consecutive_idle: u8,
}

impl TurnBudget {
    pub(super) fn record_tool_turn(&mut self, changed: bool) -> Stall {
        if changed {
            self.consecutive_idle = 0;
        } else {
            self.consecutive_idle = self.consecutive_idle.saturating_add(1);
        }

        match self.consecutive_idle {
            TURNS_BEFORE_STALL_NUDGE => Stall::Nudge,
            turns if turns >= TURNS_BEFORE_STALL_NUDGE + TURNS_AFTER_STALL_NUDGE => Stall::Abort,
            _ => Stall::Continue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_nudges_only_with_two_editing_turns_remaining() {
        let nudges = (0..=MAX_AGENT_STEPS)
            .filter_map(|step| budget_nudge(step).map(|nudge| (step, nudge)))
            .collect::<Vec<_>>();
        assert_eq!(nudges.len(), 1);
        assert_eq!(MAX_AGENT_STEPS - nudges[0].0, 2);
        assert!(nudges[0].1.starts_with("Two editing turns remain."));
    }

    #[test]
    fn stalled_run_gets_one_nudge_then_stops() {
        let mut budget = TurnBudget::default();
        let decisions = (0..6)
            .map(|_| budget.record_tool_turn(false))
            .collect::<Vec<_>>();
        assert_eq!(
            decisions,
            [
                Stall::Continue,
                Stall::Continue,
                Stall::Continue,
                Stall::Nudge,
                Stall::Continue,
                Stall::Abort,
            ]
        );
    }

    #[test]
    fn real_progress_clears_idle_streak_and_restores_grace_period() {
        let mut budget = TurnBudget::default();
        for _ in 0..3 {
            assert_eq!(budget.record_tool_turn(false), Stall::Continue);
        }
        assert_eq!(budget.record_tool_turn(true), Stall::Continue);
        for _ in 0..3 {
            assert_eq!(budget.record_tool_turn(false), Stall::Continue);
        }
        assert_eq!(budget.record_tool_turn(false), Stall::Nudge);
        assert_eq!(budget.record_tool_turn(false), Stall::Continue);
        assert_eq!(budget.record_tool_turn(true), Stall::Continue);
        assert_eq!(budget.record_tool_turn(false), Stall::Continue);
    }
}
