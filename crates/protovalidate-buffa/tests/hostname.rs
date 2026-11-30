//! `is_hostname` length limits.

use protovalidate_buffa::rules::string::is_hostname;

fn name_of_len(n: usize) -> String {
    // Labels of nine digits plus a dot, then a letter label to finish.
    let mut s = "123456789.".repeat((n - 3) / 10);
    while s.len() < n - 3 {
        s.push('a');
    }
    s.push_str("abc");
    s
}

#[test]
fn a_253_character_name_is_valid_with_or_without_a_trailing_dot() {
    let name = name_of_len(253);
    assert_eq!(name.len(), 253);
    assert!(is_hostname(&name));
    assert!(is_hostname(&format!("{name}.")));
}

#[test]
fn a_254_character_name_is_invalid_with_or_without_a_trailing_dot() {
    let name = name_of_len(254);
    assert_eq!(name.len(), 254);
    assert!(!is_hostname(&name));
    assert!(!is_hostname(&format!("{name}.")));
}

#[test]
fn a_lone_dot_or_empty_string_is_invalid() {
    assert!(!is_hostname(""));
    assert!(!is_hostname("."));
}
