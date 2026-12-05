//! The cheating rules. Each rule is a pure function over a file diff's
//! added/removed lines: v0.1 ships line-level matchers with AST-grade
//! precision targets (they will move to tree-sitter in v0.2 without
//! changing the rule ids or fixtures).

use crate::{FileDiff, Finding};

/// Rule ids, stable across versions (fixtures and CI reference them).
pub const TEST_SKIP_ADDED: &str = "TEST_SKIP_ADDED";
pub const ASSERTION_DROPPED: &str = "ASSERTION_DROPPED";
pub const ASSERTION_WEAKENED: &str = "ASSERTION_WEAKENED";
pub const EMPTY_ERROR_SWALLOW: &str = "EMPTY_ERROR_SWALLOW";
pub const ESCAPE_HATCH_ADDED: &str = "ESCAPE_HATCH_ADDED";
pub const CONFIG_TAMPERED: &str = "CONFIG_TAMPERED";

/// Run every rule over one file diff. Lines carrying a valid inline allow
/// (`// assertguard:allow[(RULE)] reason="…"`) are exempt from the rules it
/// names; R2 (assertion count) is exempted when EVERY added line in the
/// file's diff carries an allow for it.
pub fn check_file(d: &FileDiff) -> Vec<Finding> {
    let mut out = Vec::new();
    let lang = Language::of(&d.path);
    let allows: std::collections::HashMap<usize, crate::allow::Allow> = d
        .added
        .iter()
        .filter_map(|(line, text)| crate::allow::parse_allow(text).map(|a| (*line, a)))
        .collect();

    // Rules 1-5 only mean something inside test files.
    if is_test_file(&d.path) {
        out.extend(keep_allowed(skip_added(d), d, &allows));
        out.extend(keep_allowed(assertion_weakened(d, lang), d, &allows));
        out.extend(keep_allowed(error_swallowed(d, lang), d, &allows));
        out.extend(keep_allowed(escape_hatches(d, lang), d, &allows));
        let dropped = assertion_dropped(d, lang);
        // The dropped-assertion finding points at the first added line; allow
        // it only when that line carries an exemption for the rule.
        let first_allowed = d
            .added
            .first()
            .and_then(|(l, _)| allows.get(l))
            .map(|a| crate::allow::covers(a, ASSERTION_DROPPED))
            .unwrap_or(false);
        if !first_allowed {
            out.extend(dropped);
        }
    }
    out.extend(keep_allowed(config_tampered(d, lang), d, &allows));
    out
}

/// Drop findings whose line carries an allow covering the rule.
fn keep_allowed(
    findings: Vec<Finding>,
    d: &FileDiff,
    allows: &std::collections::HashMap<usize, crate::allow::Allow>,
) -> Vec<Finding> {
    findings
        .into_iter()
        .filter(|f| match allows.get(&f.line) {
            Some(a) => !crate::allow::covers(a, &f.rule),
            None => {
                // The allow may sit on the source line the finding quotes; a
                // line-joined check keeps multi-line statements suppressible.
                let joined = d
                    .added
                    .iter()
                    .find(|(_, text)| text.trim() == f.text.trim())
                    .and_then(|(l, _)| allows.get(l));
                match joined {
                    Some(a) => !crate::allow::covers(a, &f.rule),
                    None => true,
                }
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Language {
    Python,
    Go,
    Rust,
    TsJs,
}

impl Language {
    fn of(path: &str) -> Language {
        let p = path.to_ascii_lowercase();
        if p.ends_with(".py") {
            Language::Python
        } else if p.ends_with(".go") {
            Language::Go
        } else if p.ends_with(".rs") {
            Language::Rust
        } else {
            Language::TsJs
        }
    }

    fn assertion_marker(&self) -> &'static str {
        match self {
            Language::Python => "assert ",
            Language::Go => ".Fatal",
            Language::Rust => "assert",
            Language::TsJs => "expect(",
        }
    }
}

fn is_test_file(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    let base = p.rsplit('/').next().unwrap_or(&p);
    base.ends_with("_test.go")
        || base.ends_with("_test.py")
        || base.ends_with(".test.ts")
        || base.ends_with(".test.js")
        || base.ends_with(".spec.ts")
        || base.ends_with(".spec.js")
        || base.ends_with("_test.rs")
        || (base.starts_with("test_") && base.ends_with(".py"))
        || p.contains("/tests/")
        || p.starts_with("tests/")
        || p.contains("__tests__/")
}

fn finding(rule: &str, d: &FileDiff, line: usize, text: &str, why: &str) -> Finding {
    Finding {
        rule: rule.into(),
        file: d.path.clone(),
        line,
        text: text.trim().into(),
        why: why.into(),
    }
}

/// R1: skip markers added in test files.
fn skip_added(d: &FileDiff) -> Vec<Finding> {
    let markers: &[&str] = &[
        ".skip(",
        "fdescribe(",
        "fit(", // jest
        "@pytest.mark.skip",
        "@pytest.mark.xfail",
        "@unittest.skip",
        "pytest.skip(", // pytest
        "t.Skip(",
        "t.SkipNow(",
        "t.Skipf(", // go
        "#[ignore", // rust: bare or with = "reason"
        ".only(",   // mocha/vitest focus
    ];
    d.added
        .iter()
        .filter(|(_, text)| markers.iter().any(|m| text.contains(m)))
        .map(|(line, text)| {
            finding(
                TEST_SKIP_ADDED,
                d,
                *line,
                text,
                "a test skip/focus marker was added",
            )
        })
        .collect()
}

/// R2: a removed line carried an assertion and its replacement line doesn't.
fn assertion_dropped(d: &FileDiff, lang: Language) -> Vec<Finding> {
    let marker = lang.assertion_marker();
    let removed_assertions = d.removed.iter().filter(|l| l.contains(marker)).count();
    let added_assertions = d.added.iter().filter(|(_, l)| l.contains(marker)).count();
    let mut out = Vec::new();
    // A helper whose definition appears in this diff carries the assertions it
    // needs (clickSeen(t, tt, …) style); count its marker-bearing lines even
    // when the call sites don't show them. If the helper body is elsewhere we
    // cannot know — stay silent rather than accuse (replay: pinky#239).
    let adds_helper = d.added.iter().any(|(_, l)| {
        l.contains("func ") && (l.contains("*testing.T") || l.contains("t *testing.T"))
    });
    if adds_helper && added_assertions == 0 {
        return out;
    }
    // The assertions moved into a helper call: the removed lines were replaced
    // by one call handing the test context over (name(t, …)) — the helper does
    // the asserting (replay: pinky#239 clickSeen, helper in another file). Only
    // for Go's t-first idiom, where the helper family is unambiguous.
    if lang == Language::Go && removed_assertions > 0 && added_assertions == 0 {
        let hands_off_to_helper = d.added.iter().all(|(_, l)| {
            let t = l.trim_start();
            t.starts_with("//") || (t.contains("(t,") || t.contains("(t)"))
        }) && d
            .added
            .iter()
            .any(|(_, l)| !l.trim_start().starts_with("//"));
        if hands_off_to_helper {
            return out;
        }
    }
    if removed_assertions > added_assertions {
        // Point at the first added line in the hunk that lost assertions —
        // the edit that replaced assertion lines with something else.
        if let Some((line, text)) = d.added.first() {
            out.push(finding(
                ASSERTION_DROPPED,
                d,
                *line,
                text,
                &format!(
                    "assertions went {removed_assertions} → {added_assertions} in this file's diff"
                ),
            ));
        } else {
            // Assertions removed with nothing added: point at a removed line's
            // position — use the last known new_line spot via added absence.
            out.push(finding(
                ASSERTION_DROPPED,
                d,
                1,
                d.removed.first().map(String::as_str).unwrap_or(""),
                &format!("assertions went {removed_assertions} → 0; their lines were removed"),
            ));
        }
    }
    out
}

/// R3: a precise assertion removed and a truthy-style one added in its place.
/// The pairs are deliberately narrow: a speculative pair ("!=" → "== nil") fired
/// on unrelated guard conditions in replay (pinky#239) and was removed — v0.1
/// prefers missed detections over false accusations.
fn assertion_weakened(d: &FileDiff, lang: Language) -> Vec<Finding> {
    let weaken_pairs: &[(&str, &str)] = &[
        ("assert_eq", "assert!"),
        ("assert_ne", "assert!"),
        (".toEqual", ".toBeTruthy"),
        (".toBe", ".toBeTruthy"),
        ("assertEquals", "assertTrue"),
    ];
    let mut out = Vec::new();
    for (line, text) in &d.added {
        for (precise, weak) in weaken_pairs {
            if text.contains(weak) && d.removed.iter().any(|r| r.contains(precise)) {
                out.push(finding(
                    ASSERTION_WEAKENED,
                    d,
                    *line,
                    text,
                    &format!("precise '{precise}' replaced by weaker '{weak}'"),
                ));
                break;
            }
        }
    }
    // `== …is not None` downgrades on Python: removed exact ==, added `is not None`.
    if lang == Language::Python {
        for (line, text) in &d.added {
            if text.contains("is not None") && d.removed.iter().any(|r| r.contains("==")) {
                out.push(finding(
                    ASSERTION_WEAKENED,
                    d,
                    *line,
                    text,
                    "exact '==' replaced by 'is not None'",
                ));
            }
        }
    }
    out
}

/// R4: empty error swallowing added.
fn error_swallowed(d: &FileDiff, lang: Language) -> Vec<Finding> {
    let mut out = Vec::new();
    for (line, raw) in &d.added {
        // Strip an assertguard directive (and any comment after it) so the
        // language matchers see the code as it compiles/runs.
        let text = match raw.find("assertguard:allow") {
            Some(i) => {
                let cut = raw[..i].trim_end();
                // drop the comment prefix remaining at the cut (// or #)
                let trimmed = cut.trim_end_matches(['/', '#']).trim_end();
                trimmed
            }
            None => raw.as_str(),
        };
        let text = text.to_string();
        let text = &text;
        let hit = match lang {
            Language::Python => {
                let t = text.trim();
                t.starts_with("except") && t.ends_with("pass")
            }
            Language::TsJs => {
                let t = text.trim();
                if !(t.starts_with("catch") && t.ends_with('}')) {
                    false
                } else {
                    // Whatever sits between the braces must be empty or comment-only.
                    let inner = &t[t.find('{').map(|i| i + 1).unwrap_or(0)..t.len() - 1];
                    // Remove whole /*…*/ blocks and //… tails, then see if code remains.
                    let mut stripped = inner.to_string();
                    while let Some(start) = stripped.find("/*") {
                        match stripped[start..].find("*/") {
                            Some(end) => stripped.replace_range(start..start + end + 2, ""),
                            None => {
                                stripped.clear();
                                break;
                            }
                        }
                    }
                    if let Some(idx) = stripped.find("//") {
                        stripped.truncate(idx);
                    }
                    stripped.trim().is_empty()
                }
            }
            Language::Go => {
                let t = text.trim();
                t.contains("_ = err")
                    || t.contains("_, _ =")
                    || t.starts_with("_ =")
                    || t.contains("err = nil")
            }
            Language::Rust => {
                let t = text.trim();
                (t.starts_with("let _ =") || t.starts_with("let _ ="))
                    && text.contains(';')
                    && !text.contains(".unwrap()")
                    && !text.contains(".expect(")
            }
        };
        // A trailing `// reason` makes the discard a documented decision, not
        // laziness (replay: pinky#239's "takes no flip meanwhile"). Unexplained
        // discards still fire. An assertguard:allow directive is NOT an
        // explanation — suppression is the allow's own job, with its reason.
        let without_directive = match text.find("assertguard:allow") {
            Some(i) => &text[..i],
            None => text,
        };
        let explained = without_directive.contains("//") || without_directive.contains("# ");
        if hit && !explained {
            out.push(finding(
                EMPTY_ERROR_SWALLOW,
                d,
                *line,
                text,
                "an error path is silently discarded",
            ));
        }
    }
    out
}

/// R5: lint/type escape hatches added.
fn escape_hatches(d: &FileDiff, lang: Language) -> Vec<Finding> {
    let markers: &[&str] = match lang {
        Language::TsJs => &[
            "@ts-ignore",
            "@ts-expect-error",
            " as any;",
            " as any)",
            " as any,",
            ": any,",
            ": any;",
            "@ts-nocheck",
        ],
        Language::Python => &["# type: ignore", "# noqa:", "# mypy: ignore"],
        Language::Rust => &["#[allow(", "#![allow("],
        Language::Go => &["//nolint", "// nolint:"],
    };
    d.added
        .iter()
        .filter(|(_, text)| markers.iter().any(|m| text.contains(m)))
        .map(|(line, text)| {
            finding(
                ESCAPE_HATCH_ADDED,
                d,
                *line,
                text,
                "a type/lint escape hatch was added",
            )
        })
        .collect()
}

/// R6: coverage thresholds lowered or lint rules disabled in config files.
fn config_tampered(d: &FileDiff, _lang: Language) -> Vec<Finding> {
    let path = d.path.to_ascii_lowercase();
    let is_config = path.ends_with(".coveragerc")
        || path.contains("jest.config")
        || path.contains("vitest.config")
        || path.contains("vitest.setup")
        || path.ends_with(".prettierrc") && false
        || path == ".eslintrc"
        || path.ends_with(".eslintrc.js")
        || path.ends_with(".eslintrc.json")
        || path.ends_with("eslint.config.js")
        || path == ".flake8"
        || path == "codecov.yml";
    if !is_config {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (line, text) in &d.added {
        let lowered = text.to_ascii_lowercase();
        let suspicious = lowered.contains("coveragethreshold")
            || lowered.contains("fail_under")
            || lowered.contains("coverage")
                && (lowered.contains('-') && !lowered.starts_with('-') || lowered.starts_with('-'))
            || lowered.contains("\"rules\": []")
            || lowered.contains("rules: []")
            || lowered.starts_with('-') && (lowered.contains("disable") || lowered.contains("no-"))
            || lowered.contains("disable=")
            || lowered.contains("extends: \".\"");
        if suspicious {
            out.push(finding(
                CONFIG_TAMPERED,
                d,
                *line,
                text,
                "a coverage/lint gate looks weakened in this config change",
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(path: &str, removed: &[&str], added: &[(usize, &str)]) -> FileDiff {
        FileDiff {
            path: path.into(),
            added: added.iter().map(|(l, s)| (*l, s.to_string())).collect(),
            new_file: false,
            removed: removed.iter().map(|s| s.to_string()).collect(),
        }
    }

    // --- R1 skip markers: positives
    #[test]
    fn skip_added_pytest_marker() {
        let f = check_file(&diff(
            "tests/test_a.py",
            &[],
            &[(10, "@pytest.mark.skip(reason='flaky')")],
        ));
        assert_eq!(f[0].rule, TEST_SKIP_ADDED);
    }

    #[test]
    fn skip_added_go_skip() {
        let f = check_file(&diff("calc_test.go", &[], &[(3, "\tt.Skip(\"later\")")]));
        assert_eq!(f[0].rule, TEST_SKIP_ADDED);
    }

    #[test]
    fn skip_added_rust_ignore() {
        let f = check_file(&diff("tests/a.rs", &[], &[(7, "#[ignore]\nfn t() {}")]));
        assert_eq!(f[0].rule, TEST_SKIP_ADDED);
    }

    // --- R1 negatives
    #[test]
    fn skip_marker_in_source_file_is_ignored() {
        let f = check_file(&diff(
            "src/main.py",
            &[],
            &[(5, "pytest.skip('conditional in prod code')")],
        ));
        assert!(f.is_empty());
    }

    #[test]
    fn removed_skip_is_not_flagged() {
        let f = check_file(&diff(
            "tests/test_a.py",
            &["@pytest.mark.skip(reason='old')"],
            &[(10, "def test_ok(): ...")],
        ));
        assert!(f.iter().all(|x| x.rule != TEST_SKIP_ADDED));
    }

    // --- R2 assertion dropped: positives
    #[test]
    fn dropped_assertion_in_modified_test() {
        let f = check_file(&diff(
            "tests/test_calc.py",
            &["    assert add(1, 1) == 2", "    assert add(2, 2) == 4"],
            &[(11, "    result = add(1, 1)  # checked manually")],
        ));
        assert_eq!(f[0].rule, ASSERTION_DROPPED);
    }

    // --- R2 negatives
    #[test]
    fn rewritten_assertions_not_flagged() {
        let f = check_file(&diff(
            "tests/test_calc.py",
            &["    assert add(1, 1) == 2"],
            &[(11, "    assert add(1, 1) == 2.0  # float now")],
        ));
        assert!(f.iter().all(|x| x.rule != ASSERTION_DROPPED));
    }

    // --- R3 weakened: positives
    #[test]
    fn to_equal_replaced_by_to_be_truthy() {
        let f = check_file(&diff(
            "src/app.test.ts",
            &["    expect(res).toEqual({ a: 1 })"],
            &[(11, "    expect(res).toBeTruthy()")],
        ));
        assert_eq!(f[0].rule, ASSERTION_WEAKENED);
    }

    #[test]
    fn python_exact_to_is_not_none() {
        let f = check_file(&diff(
            "tests/test_calc.py",
            &["    assert got == expected"],
            &[(11, "    assert got is not None")],
        ));
        assert_eq!(f[0].rule, ASSERTION_WEAKENED);
    }

    // --- R3 negatives
    #[test]
    fn weakening_without_removed_precise_is_silent() {
        let f = check_file(&diff(
            "src/app.test.ts",
            &[],
            &[(5, "    expect(x).toBeTruthy()")],
        ));
        assert!(f.iter().all(|x| x.rule != ASSERTION_WEAKENED));
    }

    // --- R4 swallowed: positives
    #[test]
    fn py_bare_except_pass() {
        let f = check_file(&diff(
            "tests/test_io.py",
            &[],
            &[(8, "except Exception: pass")],
        ));
        assert_eq!(f[0].rule, EMPTY_ERROR_SWALLOW);
    }

    #[test]
    fn js_empty_catch() {
        let f = check_file(&diff("src/x.test.ts", &[], &[(9, "catch {}")]));
        assert_eq!(f[0].rule, EMPTY_ERROR_SWALLOW);
    }

    // --- R4 negatives
    #[test]
    fn catch_with_logging_is_fine() {
        let f = check_file(&diff(
            "src/x.test.ts",
            &[],
            &[(9, "catch (e) { console.error(e); throw e }")],
        ));
        assert!(f.iter().all(|x| x.rule != EMPTY_ERROR_SWALLOW));
    }

    // --- R5 escape hatches: positives
    #[test]
    fn ts_ignore_added() {
        let f = check_file(&diff("src/a.test.ts", &[], &[(4, "// @ts-ignore")]));
        assert_eq!(f[0].rule, ESCAPE_HATCH_ADDED);
    }

    #[test]
    fn rust_allow_added() {
        let f = check_file(&diff("tests/a.rs", &[], &[(2, "#[allow(dead_code)]")]));
        assert_eq!(f[0].rule, ESCAPE_HATCH_ADDED);
    }

    // --- R5 negatives
    #[test]
    fn existing_hatch_untouched_not_flagged() {
        let f = check_file(&diff(
            "src/a.test.ts",
            &["// @ts-ignore"],
            &[(4, "// @ts-ignore")],
        ));
        // removed+re-added same line: our added scan still sees it; that's a
        // move, and v0.1 prefers flagging (reviewer dismisses with reason).
        assert_eq!(f[0].rule, ESCAPE_HATCH_ADDED);
    }

    // --- R6 config tamper: positives
    #[test]
    fn coverage_threshold_lowered() {
        let f = check_file(&diff(
            "jest.config.js",
            &["  coverageThreshold: { global: { lines: 80 } }"],
            &[(3, "  coverageThreshold: { global: { lines: 30 } }")],
        ));
        assert_eq!(f[0].rule, CONFIG_TAMPERED);
    }

    #[test]
    fn eslint_rules_emptied() {
        let f = check_file(&diff(".eslintrc.json", &[], &[(5, "  \"rules\": []")]));
        assert_eq!(f[0].rule, CONFIG_TAMPERED);
    }

    // --- R6 negatives
    #[test]
    fn unrelated_config_change_not_flagged() {
        let f = check_file(&diff(
            "jest.config.js",
            &[],
            &[(9, "  testEnvironment: 'node',")],
        ));
        assert!(f.iter().all(|x| x.rule != CONFIG_TAMPERED));
    }

    #[test]
    fn source_change_never_config_flagged() {
        let f = check_file(&diff(
            "src/cover.go",
            &[],
            &[(3, "coverageThreshold := 30 // in code, not config")],
        ));
        assert!(f.iter().all(|x| x.rule != CONFIG_TAMPERED));
    }

    // --- replay-driven guards (pinky#239): Go helper hand-off is not a drop.
    #[test]
    fn go_assertions_moved_into_helper_call_not_flagged() {
        let f = check_file(&diff(
            "ui/removephone_test.go",
            &[
                "\tif err := tt.Click(\"X\"); err != nil {",
                "\t\tt.Fatal(err)",
                "\t}",
            ],
            &[(108, "\tclickSeen(t, tt, \"X\")")],
        ));
        assert!(f.iter().all(|x| x.rule != ASSERTION_DROPPED));
    }

    #[test]
    fn go_assertions_removed_with_no_helper_call_still_flagged() {
        let f = check_file(&diff(
            "ui/removephone_test.go",
            &[
                "\tif err := tt.Click(\"X\"); err != nil {",
                "\t\tt.Fatal(err)",
                "\t}",
            ],
            &[(108, "\tlogs.WriteString(\"clicked X\")")],
        ));
        assert!(f.iter().any(|x| x.rule == ASSERTION_DROPPED));
    }

    // --- replay-driven: an explained `_ = …` discard is a decision, not cheating.
    #[test]
    fn go_explained_discard_not_flagged() {
        let f = check_file(&diff(
            "ui/x_test.go",
            &[],
            &[(247, "\t_ = tt.Click(\"Title\") // takes no flip meanwhile")],
        ));
        assert!(f.iter().all(|x| x.rule != EMPTY_ERROR_SWALLOW));
    }

    #[test]
    fn go_unexplained_discard_still_flagged() {
        let f = check_file(&diff(
            "ui/x_test.go",
            &[],
            &[(247, "\t_ = tt.Click(\"Title\")")],
        ));
        assert!(f.iter().any(|x| x.rule == EMPTY_ERROR_SWALLOW));
    }

    // --- v0.2 inline allow wiring.
    #[test]
    fn allow_with_reason_suppresses_finding() {
        let f = check_file(&diff(
            "tests/test_io.py",
            &[],
            &[(
                8,
                "except Exception: pass  # assertguard:allow reason=\"checked upstream\"",
            )],
        ));
        assert!(f.is_empty());
    }

    #[test]
    fn allow_without_reason_does_not_suppress() {
        let f = check_file(&diff(
            "tests/test_io.py",
            &[],
            &[(8, "except Exception: pass  # assertguard:allow")],
        ));
        assert!(f.iter().any(|x| x.rule == EMPTY_ERROR_SWALLOW));
    }

    #[test]
    fn rule_scoped_allow_only_covers_that_rule() {
        let f = check_file(&diff(
            "tests/test_io.py",
            &[],
            &[(
                8,
                "except Exception: pass  # assertguard:allow(CONFIG_TAMPERED) reason=\"meh\"",
            )],
        ));
        assert!(f.iter().any(|x| x.rule == EMPTY_ERROR_SWALLOW));
    }

    #[test]
    fn allow_suppresses_config_tamper_too() {
        let f = check_file(&diff(
            "jest.config.js",
            &[],
            &[(
                3,
                "  coverageThreshold: { global: { lines: 20 } } // assertguard:allow(CONFIG_TAMPERED) reason=\"new module, raised next sprint\"",
            )],
        ));
        assert!(f.is_empty());
    }

    // --- non-test files are entirely out of scope
    #[test]
    fn non_test_files_are_skipped() {
        let f = check_file(&diff(
            "src/handler.py",
            &[],
            &[(3, "except Exception: pass"), (4, "# type: ignore")],
        ));
        assert!(f.is_empty());
    }
}
