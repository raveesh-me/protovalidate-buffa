//! RE2 semantics on the `regex` engine: every case where plain `regex`
//! differs from RE2, asserting RE2's answer. The RE2 column was checked
//! against an RE2-semantics engine (Go's `regexp`) on the same inputs.

use protovalidate_buffa::re2::compile;

/// (pattern, input, RE2 matches). Inputs use `\u` escapes so no editor or
/// shell can normalise them.
const MATCHES: &[(&str, &str, bool)] = &[
    // Perl classes are ASCII in RE2, Unicode in plain `regex`.
    (r"^\d$", "\u{0663}", false), // ARABIC-INDIC DIGIT THREE
    (r"^\w$", "\u{00e9}", false), // e acute
    (r"^\s$", "\u{2003}", false), // EM SPACE
    ("\\b\u{00e9}\\b", "\u{00e9}", false),
    (r"^\B$", "", true),
    (r"^\D$", "\u{0663}", true),
    (r"^\W$", "\u{00e9}", true),
    (r"^\S$", "\u{2003}", true),
    (r"^[\d]$", "\u{0663}", false),
    (r"^[^\d]$", "\u{0663}", true),
    // Controls: same answer in both.
    (r"^\s$", " ", true),
    (r"^\d$", "7", true),
    ("^(?i)\u{03c3}$", "\u{03a3}", true),
    ("^(?i)\u{01c5}$", "\u{01c6}", true),
    (r"^\pN$", "\u{0663}", true),
    (r"^[[:alpha:]]$", "\u{00e9}", false),
    (r"^\x{10FFFF}$", "\u{10FFFF}", true),
    // `\Q…\E` quotes literally in RE2; plain `regex` rejects it.
    (r"^\Qa.b\E$", "a.b", true),
    (r"^\Qa.b\E$", "axb", false),
    (r"^\Qa.b", "a.b", true),
    // In a class, RE2 reads `[`, `&&`, `--` and `~~` literally.
    (r"^[a&&b]+$", "&", true),
    (r"^[[]$", "[", true),
    (r"^[a--]+$", "-", true),
    (r"^[~~]$", "~", true),
    // A `{` that isn't a repetition is a literal in RE2.
    (r"^a{,2}$", "a{,2}", true),
    // Octal escapes: up to three digits, `\0` alone included.
    (r"^\101$", "A", true),
    (r"^\0$", "\u{0}", true),
    (r"^\01$", "\u{1}", true),
    (r"^\1011$", "A1", true),
    (r"^[\101-\103]+$", "ABC", true),
    (r"^[\101-\103]+$", "D", false),
    // One `?` after a repetition makes it non-greedy.
    (r"^x*?$", "xx", true),
    (r"^x{2}?$", "xx", true),
];

/// Patterns RE2 rejects (plain `regex` accepts all but the last three).
const REJECTED: &[&str] = &[
    r"^a{1001}$",
    r"^a{2,1001}$",
    r"(?x) a",
    r"(?u)a",
    r"(?R)a",
    // `\Q` inside a class.
    r"[\Qa]\E]",
    r"[a-\Qz\E]",
    // Nested repetition operators.
    r"x**",
    r"x{2}{3}",
    r"x+*",
    r"x*??",
    r"x{2}*",
    // A lone `\1`–`\9` is a backreference.
    r"(a)\1",
    r"\8",
    r"^\C$",
    r"[a",
];

#[test]
fn matches_follow_re2() {
    for &(pattern, input, re2) in MATCHES {
        let re = compile(pattern).unwrap_or_else(|e| panic!("{pattern}: {e}"));
        assert_eq!(re.is_match(input), re2, "{pattern} on {input:?}");
    }
}

#[test]
fn patterns_re2_rejects_are_rejected() {
    for pattern in REJECTED {
        assert!(compile(pattern).is_err(), "{pattern} should be rejected");
    }
    assert!(compile(r"^a{1000}$").is_ok());
}
