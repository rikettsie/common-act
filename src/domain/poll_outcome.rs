//! The voting rule (decisions.md): majority of the tantièmes cast.
//! Abstentions are not counted, a tie rejects, and a poll with no yes or no
//! vote is "rejected, no votes". The database enforces the same rule
//! (`polls_outcome_matches_rule`).

use crate::domain::enums::PollOutcome;
use crate::domain::tantiemes::TantiemesTotal;

/// The tantièmes behind each answer of a closed poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    /// Tantièmes of households that voted yes.
    pub yes: TantiemesTotal,
    /// Tantièmes of households that voted no.
    pub no: TantiemesTotal,
    /// Tantièmes of households that abstained; recorded, never decisive.
    pub abstain: TantiemesTotal,
}

impl Tally {
    /// The poll's outcome under the voting rule.
    pub fn outcome(&self) -> PollOutcome {
        if self.yes == TantiemesTotal::ZERO && self.no == TantiemesTotal::ZERO {
            PollOutcome::RejectedNoVotes
        } else if self.yes > self.no {
            PollOutcome::Adopted
        } else {
            PollOutcome::Rejected
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn total(value: i64) -> TantiemesTotal {
        TantiemesTotal::new(value).unwrap()
    }

    fn tally(yes: i64, no: i64, abstain: i64) -> Tally {
        Tally {
            yes: total(yes),
            no: total(no),
            abstain: total(abstain),
        }
    }

    #[test]
    fn more_yes_than_no_adopts() {
        assert_eq!(tally(501, 500, 0).outcome(), PollOutcome::Adopted);
    }

    #[test]
    fn tie_rejects() {
        assert_eq!(tally(500, 500, 0).outcome(), PollOutcome::Rejected);
    }

    #[test]
    fn only_abstentions_is_rejected_with_no_votes() {
        assert_eq!(tally(0, 0, 300).outcome(), PollOutcome::RejectedNoVotes);
    }

    fn weight() -> impl Strategy<Value = i64> {
        0..=1_000_000_000_i64
    }

    proptest! {
        #[test]
        fn adopted_exactly_when_yes_exceeds_no(yes in weight(), no in weight(), abstain in weight()) {
            let adopted = tally(yes, no, abstain).outcome() == PollOutcome::Adopted;
            prop_assert_eq!(adopted, yes > no);
        }

        #[test]
        fn no_votes_exactly_when_nobody_voted_yes_or_no(yes in weight(), no in weight(), abstain in weight()) {
            let no_votes = tally(yes, no, abstain).outcome() == PollOutcome::RejectedNoVotes;
            prop_assert_eq!(no_votes, yes == 0 && no == 0);
        }

        #[test]
        fn tie_is_never_adopted(weight in weight(), abstain in weight()) {
            prop_assert_ne!(tally(weight, weight, abstain).outcome(), PollOutcome::Adopted);
        }

        #[test]
        fn abstentions_never_change_the_outcome(yes in weight(), no in weight(), a in weight(), b in weight()) {
            prop_assert_eq!(tally(yes, no, a).outcome(), tally(yes, no, b).outcome());
        }
    }
}
