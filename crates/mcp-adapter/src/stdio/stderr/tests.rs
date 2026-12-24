use super::*;

#[test]
fn keeps_the_last_lines_without_control_sequences() {
    let mut output = String::new();
    for index in 0..2_000 {
        output.push_str(&format!("line {index}\n"));
    }
    output.push_str("\u{1b}[31mError:\u{1b}[0m cannot start\r\u{7}\n");
    let tail = StderrTail::drain(std::io::Cursor::new(output.into_bytes()), false);

    let text = tail.read(Duration::from_secs(5));

    assert_eq!(text.lines().count(), KEPT_LINES);
    assert!(text.ends_with("line 1999\nError: cannot start"));
}
