//! Unit tests for `src/stream.rs`: the parts that don't need a model.
use super::*;

fn seg(text: &str, end: f32) -> Segment {
    Segment {
        text: text.into(),
        start: 0.0,
        end,
    }
}

#[test]
fn settles_what_two_passes_agree_on_or_what_is_old() {
    let prev = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let segs = [seg("One.", 8.0), seg("Two.", 8.8), seg("Thr", 9.9)];
    assert_eq!(
        settled(&segs, &prev(&["one", "Two.", "Three"]), 10.0),
        2,
        "case and punctuation don't count"
    );
    assert_eq!(settled(&segs, &prev(&["One.", "To"]), 10.0), 1);
    assert_eq!(
        settled(&segs, &prev(&["One.", "Two."]), 9.5),
        1,
        "second one ended under 1 s ago"
    );
    assert_eq!(settled(&segs, &[], 10.0), 0, "first pass settles nothing recent");
    assert_eq!(
        settled(&segs, &prev(&["1"]), 10.6),
        1,
        "old enough to settle without agreement"
    );
}

#[test]
fn long_window_is_settled_anyway() {
    let segs = [seg("a", 24.0), seg("b", 25.0)];
    assert_eq!(settled(&segs, &[], 25.0), 1, "all but the sentence still being spoken");
    assert_eq!(settled(&segs[1..], &[], 25.0), 1, "a single run-on sentence too");
    assert_eq!(settled(&[], &[], 25.0), 0);
}

#[test]
fn finds_the_end_of_speech() {
    let mut a = vec![0.0f32; 16000];
    assert_eq!(last_voiced(&a), None);
    a[3200..6400].fill(0.1);
    assert_eq!(last_voiced(&a), Some(6400));
}

#[test]
fn cuts_in_the_pause_not_at_the_timestamp() {
    let mut a = vec![0.1f32; 48000];
    a[20000..21000].fill(0.0); // the pause is at 1.25–1.31 s; Whisper says the sentence ended at 1.2 s
    let cut = quietest_near(&a, 1.2);
    assert!((20000..21000).contains(&cut), "{cut}");
    assert_eq!(
        quietest_near(&a, 9.0),
        a.len(),
        "a timestamp past the end cuts everything"
    );
}

#[test]
fn drops_words_already_settled() {
    assert_eq!(
        without_echo("book a table tonight? ", "Tonight, somewhere near the office."),
        "somewhere near the office."
    );
    assert_eq!(
        without_echo("I might talk for a long time. ", "I might talk for a long time."),
        ""
    );
    assert_eq!(without_echo("我要去機場", "機場接我媽媽。"), "接我媽媽。");
    assert_eq!(without_echo("one two", "three four"), "three four");
    assert_eq!(without_echo("", "hello"), "hello");
}

#[test]
fn words_become_sentences() {
    let w = |t: &str, end: f32| crate::asr::Segment {
        text: t.into(),
        start: end - 0.2,
        end,
    };
    let s = crate::asr::sentences(
        [
            w(" Book", 0.2),
            w(" at", 0.4),
            w(" 7.30.", 0.6),
            w(" 好", 0.8),
            w("。", 1.0),
            w(" Ok", 1.2),
        ]
        .into_iter(),
    );
    let got: Vec<(&str, f32)> = s.iter().map(|s| (s.text.as_str(), s.end)).collect();
    assert_eq!(got, [(" Book at 7.30.", 0.6), (" 好。", 1.0), (" Ok", 1.2)]);
}
