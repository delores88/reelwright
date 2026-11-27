//! The one text regression the code review asked for: a line with a decimal, a negative
//! amount, an ordinal and an unpunctuated tail must reach the voice with no figure changed
//! and no text lost. The same line is voiced once and checked with Whisper (see RESULT.md).

use rw_voice::chunk::split_script;
use rw_voice::text::prepare_text;

#[test]
fn figures_signs_and_tails_survive_preparation() {
    let line = "Revenue grew 3.5 percent on the 21st. Margin was -5 points. Outlook stable";
    let (_, sentences) = split_script(line).unwrap();
    assert_eq!(sentences, ["Revenue grew 3.5 percent on the 21st.", "Margin was -5 points.", "Outlook stable"]);
    let prepared: Vec<String> = sentences.iter().map(|s| prepare_text(s)).collect();
    assert_eq!(prepared, ["Revenue grew three point five percent on the twenty first.", "Margin was minus five points.", "Outlook stable."]);

    // The reviewer's two examples, exactly as written in the review.
    assert_eq!(split_script("Revenue grew 3.5 percent. Outlook stable").unwrap().1, ["Revenue grew 3.5 percent.", "Outlook stable"]);
    assert_eq!(prepare_text("margin was -5"), "margin was minus five.");

    // The same rules at their edges: a range is not a subtraction, a unit letter is not a word,
    // and nothing in the narration goes missing at an abbreviation or a closing quote.
    assert_eq!(prepare_text("It takes 3-5 days, 5 a day."), "It takes three to five days, five a day.");
    let (clean, parts) = split_script("Dr. Lee said \"stop.\" The U.S. team agreed").unwrap();
    assert_eq!(parts, ["Dr. Lee said \"stop.\"", "The U.S. team agreed"]);
    assert_eq!(parts.join(" "), clean);
}
