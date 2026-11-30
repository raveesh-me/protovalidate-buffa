//! RE2 patterns on the Rust `regex` engine.
//!
//! protovalidate's `pattern` rules and CEL's `matches()` use RE2 syntax and
//! semantics. The `regex` crate is close, but not the same:
//!
//! - `\d`, `\w`, `\s`, `\b` and `\B` are Unicode-aware in `regex` and
//!   ASCII-only in RE2.
//! - RE2 accepts `\Q…\E` literal quoting; `regex` doesn't.
//! - Inside a class, `regex` reads `[`, `&&`, `--` and `~~` as nested classes
//!   and set operations; RE2 reads them as literal characters.
//! - RE2 rejects repetition counts over 1000, nested repetition operators
//!   (`x**`, `x{2}{3}`), the flags `x`, `u` and `R`, `\Q` inside a class,
//!   and `\C`; `regex` accepts all but the last.
//! - RE2 has octal escapes (`\0`, `\101`); `regex` doesn't.
//!
//! [`translate`] rewrites an RE2 pattern into an equivalent `regex` pattern,
//! or says why it can't. [`compile`] translates and compiles.

use std::fmt::Write as _;

/// RE2's largest repetition count.
const MAX_REPEAT: u32 = 1000;

/// RE2's `\d`, `\w` and `\s` as class items (no brackets).
const DIGIT: &str = "0-9";
const WORD: &str = "0-9A-Za-z_";
const SPACE: &str = "\\t\\n\\x0C\\r ";

/// Rewrites an RE2 pattern into a `regex` pattern with the same meaning.
///
/// # Errors
///
/// Returns why when the pattern isn't valid RE2, or uses RE2 syntax with no
/// `regex` equivalent.
pub fn translate(pattern: &str) -> Result<String, String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut i = 0;
    // What the previous token was, for RE2's nested-repetition rule.
    let mut after = After::Other;
    while i < chars.len() {
        let c = chars[i];
        let repeat = match c {
            '*' | '+' | '?' => Some(i + 1),
            '{' => repetition(&chars, i)?,
            _ => None,
        };
        if let Some(end) = repeat {
            after = match (after, c) {
                // One `?` after a repetition makes it non-greedy.
                (After::Repetition, '?') => After::Lazy,
                (After::Repetition | After::Lazy, _) => {
                    return Err("invalid nested repetition operator".into());
                }
                (After::Other, _) => After::Repetition,
            };
            out.extend(&chars[i..end]);
            i = end;
            continue;
        }
        after = After::Other;
        match c {
            '\\' => i = escape(&chars, i, &mut out)?,
            '[' => i = class(&chars, i, &mut out)?,
            // Not a repetition: RE2 reads `{` literally.
            '{' => {
                out.push_str("\\{");
                i += 1;
            }
            '(' if chars.get(i + 1) == Some(&'?') => i = group(&chars, i, &mut out)?,
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    Ok(out)
}

/// The previous token, for RE2's rule that a repetition operator can't
/// follow another (except one `?`, which makes it non-greedy).
#[derive(Clone, Copy)]
enum After {
    Repetition,
    Lazy,
    Other,
}

/// Translates and compiles an RE2 pattern.
///
/// # Errors
///
/// Returns why when the pattern isn't valid RE2 or doesn't compile.
pub fn compile(pattern: &str) -> Result<regex::Regex, String> {
    let translated = translate(pattern)?;
    regex::Regex::new(&translated).map_err(|e| e.to_string())
}

/// An escape outside a class, starting at `chars[i] == '\\'`. Returns the
/// index after it.
fn escape(chars: &[char], i: usize, out: &mut String) -> Result<usize, String> {
    let Some(&c) = chars.get(i + 1) else {
        return Err("trailing backslash".into());
    };
    match c {
        'd' => write_class(out, DIGIT, false),
        'D' => write_class(out, DIGIT, true),
        'w' => write_class(out, WORD, false),
        'W' => write_class(out, WORD, true),
        's' => write_class(out, SPACE, false),
        'S' => write_class(out, SPACE, true),
        'b' => out.push_str("(?-u:\\b)"),
        'B' => out.push_str("(?-u:\\B)"),
        'C' => return Err("`\\C` (any byte) isn't supported".into()),
        'Q' => {
            let (literal, end) = quoted(chars, i + 2);
            out.push_str(&regex::escape(&literal));
            return Ok(end);
        }
        '0'..='9' => return octal(chars, i, out),
        'p' | 'P' | 'x' => return Ok(copy_escape_arg(chars, i, out)),
        _ => {
            out.push('\\');
            out.push(c);
        }
    }
    Ok(i + 2)
}

/// `\p{…}`, `\pL`, `\x{…}` or `\xHH`, copied as is.
fn copy_escape_arg(chars: &[char], i: usize, out: &mut String) -> usize {
    out.push('\\');
    out.push(chars[i + 1]);
    let mut j = i + 2;
    if chars.get(j) == Some(&'{') {
        while j < chars.len() {
            out.push(chars[j]);
            j += 1;
            if chars[j - 1] == '}' {
                break;
            }
        }
    } else {
        let take = if chars[i + 1] == 'x' { 2 } else { 1 };
        for _ in 0..take {
            if let Some(&c) = chars.get(j) {
                out.push(c);
                j += 1;
            }
        }
    }
    j
}

/// The text of `\Q…\E` from `start` (after `\Q`) to `\E` or the end, and
/// the index after it.
fn quoted(chars: &[char], start: usize) -> (String, usize) {
    let mut j = start;
    let mut literal = String::new();
    while j < chars.len() {
        if chars[j] == '\\' && chars.get(j + 1) == Some(&'E') {
            return (literal, j + 2);
        }
        literal.push(chars[j]);
        j += 1;
    }
    (literal, j)
}

fn write_class(out: &mut String, items: &str, negated: bool) {
    out.push('[');
    if negated {
        out.push('^');
    }
    out.push_str(items);
    out.push(']');
}

/// A bracketed class starting at `chars[i] == '['`. Returns the index after
/// its closing `]`.
fn class(chars: &[char], i: usize, out: &mut String) -> Result<usize, String> {
    let mut j = i + 1;
    out.push('[');
    if chars.get(j) == Some(&'^') {
        out.push('^');
        j += 1;
    }
    // A leading `]` is a literal.
    if chars.get(j) == Some(&']') {
        out.push_str("\\]");
        j += 1;
    }
    while j < chars.len() {
        match chars[j] {
            ']' => {
                out.push(']');
                return Ok(j + 1);
            }
            '[' => {
                if chars.get(j + 1) == Some(&':') {
                    // A POSIX class, `[:alpha:]` or `[:^alpha:]`.
                    let rest: String = chars[j..].iter().collect();
                    let Some(len) = rest.find(":]") else {
                        return Err("unterminated POSIX class".into());
                    };
                    out.push_str(&rest[..len + 2]);
                    j += rest[..len + 2].chars().count();
                } else {
                    out.push_str("\\[");
                    j += 1;
                }
            }
            '\\' => {
                let Some(&c) = chars.get(j + 1) else {
                    return Err("trailing backslash".into());
                };
                match c {
                    'd' => out.push_str(DIGIT),
                    'w' => out.push_str(WORD),
                    's' => out.push_str(SPACE),
                    'D' => write_class(out, DIGIT, true),
                    'W' => write_class(out, WORD, true),
                    'S' => write_class(out, SPACE, true),
                    'C' => return Err("`\\C` (any byte) isn't supported".into()),
                    'Q' => return Err("`\\Q` isn't allowed inside a class".into()),
                    '0'..='9' => {
                        j = octal(chars, j, out)?;
                        continue;
                    }
                    'p' | 'P' | 'x' => {
                        j = copy_escape_arg(chars, j, out);
                        continue;
                    }
                    _ => {
                        out.push('\\');
                        out.push(c);
                    }
                }
                j += 2;
            }
            // Set operators in `regex`, literals in RE2.
            '&' | '~' => {
                let _ = write!(out, "\\{}", chars[j]);
                j += 1;
            }
            '-' if chars.get(j + 1) == Some(&'-') => {
                out.push_str("\\-");
                j += 1;
            }
            c => {
                out.push(c);
                j += 1;
            }
        }
    }
    Err("missing `]`".into())
}

/// An octal escape at `chars[i] == '\\'`, as RE2 reads it: `\0` plus up
/// to two more octal digits, or `\1`–`\7` followed by at least one more
/// (up to three digits in all). A lone `\1`–`\9` is a backreference, which
/// RE2 rejects. Written out as `\x{…}`.
fn octal(chars: &[char], i: usize, out: &mut String) -> Result<usize, String> {
    let is_octal = |c: Option<&char>| c.is_some_and(|c| ('0'..='7').contains(c));
    let first = chars[i + 1];
    if first == '8' || first == '9' || (first != '0' && !is_octal(chars.get(i + 2))) {
        return Err(format!("backreference `\\{first}` isn't supported"));
    }
    let mut j = i + 2;
    while j < i + 4 && is_octal(chars.get(j)) {
        j += 1;
    }
    let digits: String = chars[i + 1..j].iter().collect();
    let code = u32::from_str_radix(&digits, 8).map_err(|e| e.to_string())?;
    let _ = write!(out, "\\x{{{code:x}}}");
    Ok(j)
}

/// `{n}`, `{n,}` or `{n,m}` at `chars[i] == '{'`: the index after it, or
/// `None` when it isn't a repetition (RE2 then reads `{` literally).
fn repetition(chars: &[char], i: usize) -> Result<Option<usize>, String> {
    let mut j = i + 1;
    let number = |j: &mut usize| -> Option<u32> {
        let start = *j;
        while chars.get(*j).is_some_and(char::is_ascii_digit) {
            *j += 1;
        }
        (*j > start).then(|| {
            chars[start..*j]
                .iter()
                .collect::<String>()
                .parse::<u32>()
                .unwrap_or(u32::MAX)
        })
    };
    let Some(min) = number(&mut j) else {
        return Ok(None);
    };
    let max = if chars.get(j) == Some(&',') {
        j += 1;
        number(&mut j)
    } else {
        Some(min)
    };
    if chars.get(j) != Some(&'}') {
        return Ok(None);
    }
    if min > MAX_REPEAT || max.is_some_and(|m| m > MAX_REPEAT) {
        return Err(format!("repetition count over {MAX_REPEAT} (RE2's limit)"));
    }
    Ok(Some(j + 1))
}

/// `(?…` at `chars[i] == '('`: flags, a named group or a non-capturing
/// group. RE2 allows only the flags `i`, `m`, `s` and `U`.
fn group(chars: &[char], i: usize, out: &mut String) -> Result<usize, String> {
    let mut j = i + 2;
    // Named groups, `(?P<name>` and `(?<name>`; lookarounds fail to
    // compile in `regex`, as in RE2.
    if matches!(chars.get(j), Some('P' | '<' | '=' | '!')) {
        out.push_str("(?");
        return Ok(j);
    }
    while let Some(&c) = chars.get(j) {
        match c {
            ':' | ')' => {
                out.extend(&chars[i..=j]);
                return Ok(j + 1);
            }
            'i' | 'm' | 's' | 'U' | '-' => j += 1,
            other => return Err(format!("flag `{other}` isn't RE2")),
        }
    }
    Err("missing `)`".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_match(pattern: &str, text: &str) -> bool {
        compile(pattern).is_ok_and(|re| re.is_match(text))
    }

    #[test]
    fn perl_classes_are_ascii() {
        assert!(!is_match(r"^\d$", "\u{0663}"));
        assert!(is_match(r"^\d$", "7"));
        assert!(!is_match(r"^\w$", "\u{00e9}"));
        assert!(!is_match(r"^\s$", "\u{2003}"));
        assert!(is_match(r"^\s$", " "));
        assert!(!is_match("\\b\u{00e9}\\b", "\u{00e9}"));
        assert!(is_match(r"^\D$", "\u{0663}"));
        assert!(is_match(r"^[\d]$", "7"));
        assert!(!is_match(r"^[\w]$", "\u{00e9}"));
        assert!(is_match(r"^[^\d]$", "\u{0663}"));
    }

    #[test]
    fn quoting_class_literals_and_limits() {
        assert!(is_match(r"^\Qa.b\E$", "a.b"));
        assert!(compile(r"[\Qa]\E]").is_err());
        assert!(is_match(r"^\101$", "A"));
        assert!(compile(r"x**").is_err());
        assert!(compile(r"x*?").is_ok());
        assert!(!is_match(r"^\Qa.b\E$", "axb"));
        assert!(is_match(r"^[a&&b]+$", "a&&b"));
        assert!(is_match(r"^[[a]+$", "[a"));
        assert!(is_match(r"^a{,2}$", "a{,2}"));
        assert!(compile(r"^a{1001}$").is_err());
        assert!(compile(r"^a{2,1001}$").is_err());
        assert!(compile(r"^a{1000}$").is_ok());
        assert!(compile(r"^\C$").is_err());
        assert!(compile(r"(?x) a").is_err());
        assert!(compile(r"(?i)a").is_ok());
        assert!(compile(r"(?P<n>a)").is_ok());
        assert!(compile(r"[a").is_err());
    }
}
