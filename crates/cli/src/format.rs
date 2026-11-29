//! Text for the terminal. Shared wording lives in `fusionpc_core::describe`; this adds the
//! command-line flag hints.

use fusionpc_core::clean::Refusal;
use fusionpc_core::commands::CommandRefusal;
use fusionpc_core::describe;

pub use fusionpc_core::describe::{
    failure_text, group_counts, human, plural, skip_detail, skip_kind,
};

/// Why the cleaner held an item back, with the flag that fixes it where there is one.
pub fn refusal_text(refusal: &Refusal) -> String {
    match refusal {
        Refusal::HighRiskNotConfirmed => "high risk; needs --confirm-high-risk".to_string(),
        Refusal::UserExcluded => {
            "excluded by you (--exclude or `fusionpc-cli exclude`)".to_string()
        }
        other => describe::refusal_text(other),
    }
}

pub fn command_refusal_text(refusal: &CommandRefusal) -> String {
    match refusal {
        CommandRefusal::Rule(inner) => refusal_text(inner),
        CommandRefusal::NeedsElevation => {
            "needs administrator rights; run from an administrator terminal".to_string()
        }
        other => describe::command_refusal_text(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_name_the_flag_that_fixes_them() {
        assert!(refusal_text(&Refusal::HighRiskNotConfirmed).contains("--confirm-high-risk"));
        assert!(refusal_text(&Refusal::UserExcluded).contains("fusionpc-cli exclude"));
        assert!(
            command_refusal_text(&CommandRefusal::Rule(Refusal::HighRiskNotConfirmed))
                .contains("--confirm-high-risk")
        );
    }

    #[test]
    fn other_refusals_use_the_shared_wording() {
        assert_eq!(
            refusal_text(&Refusal::Protected),
            describe::refusal_text(&Refusal::Protected)
        );
    }
}
