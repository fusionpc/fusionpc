//! "Report a problem" on the About page, as in the WinUI app (`fusionpc_core::report`): a dialog
//! with a box for what happened, a check box for adding the recent changes FusionPC made, and the
//! whole report as it will go. Open in browser opens a prefilled GitHub issue the person sends
//! with their own account; Save as file keeps the same text in a file. FusionPC sends nothing.

use fusionpc_core::report;

use crate::widgets::{Answer, Question};

const EXPLAIN: &str = "This is everything the report holds. Open in browser opens it on GitHub, where you read it again and press Submit with your own account. Save as file keeps the same words in a file you can attach.";

/// The dialog, empty.
pub fn question(page: &str) -> Question {
    let mut question = Question {
        input: Some((
            "What happened, and what did you expect? Name the page or the button, and what you saw"
                .to_string(),
            String::new(),
        )),
        option: Some((
            "Add the last changes FusionPC made on this PC".to_string(),
            false,
        )),
        also: Some("Save as file".to_string()),
        ..Question::new("Report a problem", Vec::new(), "Open in browser")
    };
    refresh(&mut question, page);
    question
}

fn build(question: &Question, page: &str) -> report::Report {
    let what = question.input.as_ref().map_or("", |(_, v)| v.as_str());
    let with_audit = question.option.as_ref().is_some_and(|(_, on)| *on);
    report::build(
        what,
        with_audit,
        page,
        &fusionpc_core::system::read_here().summary(),
    )
}

/// Puts the report as it stands under the box, after each change to it.
pub fn refresh(question: &mut Question, page: &str) {
    let shown = report::full_text(&build(question, page));
    question.lines = vec![EXPLAIN.to_string(), shown];
}

/// Opens the issue or saves the file, as answered. Returns what to say on the page.
pub fn answered(question: &Question, answer: Answer, page: &str) -> Option<String> {
    match answer {
        Answer::Yes => report::open_in_browser(&build(question, page)),
        Answer::Also => Some(report::save_in_data(&build(question, page))),
        Answer::Cancel => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialog_needs_words_and_shows_what_will_go() {
        let mut q = question("cleanup");
        assert!(!q.ready(), "nothing written yet");
        if let Some((_, value)) = &mut q.input {
            *value = "It stopped".into();
        }
        refresh(&mut q, "cleanup");
        assert!(q.ready());
        assert!(q.lines.iter().any(|l| l.contains("It stopped")));
        assert!(q.lines.iter().any(|l| l.contains("Page: cleanup")));
    }
}
