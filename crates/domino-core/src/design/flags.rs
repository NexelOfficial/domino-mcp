//! Evaluation of `DFLAGPAT_*` design flag patterns (syntax documented in stdnames.h).
//!
//! `+` = ANY of the flags, `-` = NONE of the flags, `*` = ALL of the flags, and a leading `(`
//! introduces a combination such as `(+AB-C*DE` = (A OR B) AND (NOT C) AND (D AND E). An empty
//! ANY group is treated as satisfied (`(+-C*DE` = NOT C AND D AND E).

pub fn matches(flags: &str, pattern: &str) -> bool {
    let mut any: Vec<char> = Vec::new();
    let mut none: Vec<char> = Vec::new();
    let mut all: Vec<char> = Vec::new();
    let mut mode = None;
    for c in pattern.chars() {
        match c {
            '(' if mode.is_none() => {}
            '+' | '-' | '*' => mode = Some(c),
            _ => match mode {
                Some('+') => any.push(c),
                Some('-') => none.push(c),
                Some('*') => all.push(c),
                _ => return false,
            },
        }
    }
    (any.is_empty() || any.iter().any(|c| flags.contains(*c)))
        && !none.iter().any(|c| flags.contains(*c))
        && all.iter().all(|c| flags.contains(*c))
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn documented_examples() {
        // "(+AB-C*DE" = (A OR B) AND (NOT C) AND (D AND E)
        assert!(matches("ADE", "(+AB-C*DE"));
        assert!(!matches("ACDE", "(+AB-C*DE"));
        assert!(!matches("DE", "(+AB-C*DE"));
        // "(+-C*DE" = (NOT C) AND (D AND E)
        assert!(matches("DE", "(+-C*DE"));
        // "(+-Q*" is equivalent to "-Q"
        assert_eq!(matches("Q", "(+-Q*"), matches("Q", "-Q"));
        assert!(matches("x", "-Q"));
    }

    #[test]
    fn file_pattern() {
        // DFLAGPAT_FILE "+g-K[];`,"
        assert!(matches("g34", "+g-K[];`,"));
        assert!(!matches("gK", "+g-K[];`,"));
    }
}
