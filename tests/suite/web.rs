use std::fs;

use why_mcp::graph::Graph;
use why_mcp::web::{escape, feedback_page};

// @verifies REQ-0014
#[test]
fn usage_and_feedback_are_summed_up_per_repository_and_listed_escaped_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let usage = [
        r#"{"ts":"1","session":"s1","repo":"a","tool":"search"}"#,
        r#"{"ts":"2","session":"s1","repo":"a","tool":"get"}"#,
        r#"{"ts":"3","session":"s2","repo":"a","tool":"search"}"#,
        r#"{"ts":"4","session":"s3","repo":"b","tool":"search"}"#,
    ];
    let entries = [
        r##"{"ts":"1","repo":"a","issue":"#1","helpful":"yes","comment":"<b>first</b>"}"##,
        r##"{"ts":"2","repo":"b","issue":"#2","helpful":"no","comment":"second"}"##,
    ];
    fs::write(dir.path().join("usage.jsonl"), usage.join("\n") + "\n").unwrap();
    fs::write(dir.path().join("feedback.jsonl"), entries.join("\n") + "\n").unwrap();
    let html = feedback_page(&Graph::empty().unwrap(), dir.path());
    assert!(html.contains("4 calls and 2 feedback entries"));
    assert!(html.contains(
        "<td>a</td><td>3</td><td>2</td><td>get 1, search 2</td><td>1 yes, 0 partly, 0 no</td>"
    ));
    assert!(
        html.contains(
            "<td>b</td><td>1</td><td>1</td><td>search 1</td><td>0 yes, 0 partly, 1 no</td>"
        )
    );
    assert!(html.find("second").unwrap() < html.find("first").unwrap());
    assert!(html.contains("&lt;b&gt;first&lt;/b&gt;") && !html.contains("<b>first</b>"));
}

// @verifies REQ-0014
#[test]
fn a_data_directory_without_records_shows_an_empty_page() {
    let dir = tempfile::tempdir().unwrap();
    let html = feedback_page(&Graph::empty().unwrap(), dir.path());
    assert!(
        html.contains("0 calls and 0 feedback entries") && html.contains("Nothing recorded yet")
    );
}

#[test]
fn every_special_character_is_escaped() {
    assert_eq!(
        escape("<a href=\"x\">'&'</a>"),
        "&lt;a href=&quot;x&quot;&gt;&#x27;&amp;&#x27;&lt;/a&gt;"
    );
}
