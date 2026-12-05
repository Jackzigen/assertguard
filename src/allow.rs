//! Inline suppression: `// assertguard:allow[(<RULE>…)] reason="…"` on the
//! same line as the flagged code. An allow without a reason is ignored —
//! the whole point is forcing the decision to be written down.

#[cfg(test)]
use crate::rules::*;

/// One parsed allow directive.
#[derive(Debug, PartialEq)]
pub struct Allow {
    /// Rules it covers; empty = all rules.
    pub rules: Vec<String>,
    /// The quoted reason; empty when missing (which invalidates the allow).
    pub reason: String,
}

/// Extract an allow directive from a line, if any. Accepts each language's
/// comment prefix before the marker.
pub fn parse_allow(line: &str) -> Option<Allow> {
    let idx = line.find("assertguard:allow")?;
    let rest = &line[idx + "assertguard:allow".len()..];

    // Optional rule list in parentheses: assertguard:allow(RULE_A,RULE_B)
    let (rest, rules) = if let Some(after) = rest.strip_prefix('(') {
        let end = after.find(')')?; // unclosed paren: not a directive
        let names = &after[..end];
        (
            &after[end + 1..],
            names
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>(),
        )
    } else {
        (rest, Vec::new())
    };

    // reason="…"
    let reason = rest
        .find("reason=")
        .and_then(|i| {
            let tail = &rest[i + "reason=".len()..];
            let quote = tail.chars().next()?;
            if quote == '"' || quote == '\'' {
                let end = tail[1..].find(quote)?;
                Some(tail[1..1 + end].to_string())
            } else {
                // unquoted single token
                Some(tail.split_whitespace().next().unwrap_or("").to_string())
            }
        })
        .unwrap_or_default();

    Some(Allow { rules, reason })
}

/// Whether an allow covers `rule` and is valid (has a reason).
pub fn covers(allow: &Allow, rule: &str) -> bool {
    !allow.reason.trim().is_empty()
        && (allow.rules.is_empty() || allow.rules.iter().any(|r| r == rule))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_allow_with_reason() {
        let a =
            parse_allow("except Exception: pass // assertguard:allow reason=\"checked upstream\"")
                .unwrap();
        assert_eq!(a.reason, "checked upstream");
        assert!(a.rules.is_empty());
        assert!(covers(&a, EMPTY_ERROR_SWALLOW));
        assert!(covers(&a, TEST_SKIP_ADDED));
    }

    #[test]
    fn parses_rule_scoped_allow() {
        let a = parse_allow("t.Skip(\"flaky\") // assertguard:allow(TEST_SKIP_ADDED) reason=\"repro flake on CI only\"").unwrap();
        assert_eq!(a.rules, vec!["TEST_SKIP_ADDED"]);
        assert!(covers(&a, TEST_SKIP_ADDED));
        assert!(!covers(&a, EMPTY_ERROR_SWALLOW));
    }

    #[test]
    fn missing_reason_invalidates() {
        let a = parse_allow("t.Skip(\"x\") // assertguard:allow").unwrap();
        assert!(!covers(&a, TEST_SKIP_ADDED), "no reason = no suppression");
        let a = parse_allow("t.Skip(\"x\") // assertguard:allow reason=\"\"").unwrap();
        assert!(
            !covers(&a, TEST_SKIP_ADDED),
            "empty reason = no suppression"
        );
    }

    #[test]
    fn wrong_rule_name_does_not_cover() {
        let a = parse_allow("x as any; // assertguard:allow(CONFIG_TAMPERED) reason=\"legacy\"")
            .unwrap();
        assert!(covers(&a, CONFIG_TAMPERED));
        assert!(!covers(&a, ESCAPE_HATCH_ADDED));
    }

    #[test]
    fn unclosed_paren_is_not_a_directive() {
        assert!(parse_allow("x // assertguard:allow(RULE reason=\"y\"").is_none());
    }

    #[test]
    fn python_hash_comments_parse() {
        let a = parse_allow(
            "# noqa-ish  # assertguard:allow(ASSERTION_WEAKENED) reason=\"shape check only\"",
        )
        .unwrap();
        assert!(covers(&a, ASSERTION_WEAKENED));
    }
}
