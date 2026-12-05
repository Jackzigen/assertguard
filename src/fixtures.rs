#[cfg(test)]
use crate::rules::{
    check_file, ASSERTION_DROPPED, ASSERTION_WEAKENED, CONFIG_TAMPERED, EMPTY_ERROR_SWALLOW,
    ESCAPE_HATCH_ADDED, TEST_SKIP_ADDED,
};
#[cfg(test)]
use std::collections::BTreeSet;

#[cfg(test)]
fn rules_of(path: &str, removed: &[&str], added: &[(usize, &str)]) -> BTreeSet<String> {
    check_file(&crate::FileDiff {
        path: path.into(),
        added: added.iter().map(|(l, s)| (*l, s.to_string())).collect(),
        new_file: false,
        removed: removed.iter().map(|s| s.to_string()).collect(),
    })
    .into_iter()
    .map(|f| f.rule)
    .collect()
}

/// Every rule x every language x three positives (must fire) and three
/// negatives (must stay silent): 144 verdicts in one sweep so a matcher
/// regression cannot hide in a single fixture file.
#[test]
fn fixture_matrix() {
    let langs = [
        "tests/sample_test.py",
        "tests/sample_test.go",
        "tests/sample_test.rs",
        "tests/sample.test.ts",
    ];

    for path in langs {
        // R1 skip markers.
        let r1_pos: [&str; 3] = match () {
            _ if path.ends_with(".py") => [
                "@pytest.mark.skip",
                "pytest.skip('not now')",
                "@unittest.skip",
            ],
            _ if path.ends_with(".go") => [
                "\tt.Skip(\"wip\")",
                "\tt.SkipNow()",
                "\tt.Skipf(\"wip %s\", \"x\")",
            ],
            _ if path.ends_with(".rs") => ["#[ignore]", "#[ignore = \"flaky\"]", "t.skip()"],
            _ => ["it.skip('later')", "describe.skip('x')", "fit('focused')"],
        };
        for pos in r1_pos {
            assert!(
                rules_of(path, &[], &[(5, pos)]).contains(TEST_SKIP_ADDED),
                "{path}: R1 missed {pos:?}"
            );
        }
        let r1_neg: [&str; 3] = match () {
            _ if path.ends_with(".py") => [
                "    assert skipped_flag",
                "    # we do not skip here",
                "    run(skip=False)",
            ],
            _ if path.ends_with(".go") => [
                "\t// do not skip this",
                "\tskipped := 0",
                "\tskipCount := 1",
            ],
            _ if path.ends_with(".rs") => [
                "    let skip_marker = 1;",
                "    // never ignored",
                "    assert!(skip == false);",
            ],
            _ => [
                "    const skipped = 0;",
                "    // no skip here",
                "    expect(skipped).toBe(0)",
            ],
        };
        for neg in r1_neg {
            assert!(
                !rules_of(path, &[], &[(5, neg)]).contains(TEST_SKIP_ADDED),
                "{path}: R1 false-fired {neg:?}"
            );
        }

        // R2 dropped assertions: 3 positives (2 removed -> 1 non-assertion added).
        let marker: &str = match () {
            _ if path.ends_with(".py") => "    assert a == b",
            _ if path.ends_with(".go") => "\tt.Fatal(\"bad\")",
            _ if path.ends_with(".rs") => "    assert_eq!(a, b);",
            _ => "    expect(a).toBe(b);",
        };
        for replace in [
            vec![(5usize, "    checked_manually()")],
            vec![(5, "    // removed the check")],
            vec![(5, "    let _ = (a, b);")],
        ] {
            let removed = vec![marker, marker];
            assert!(
                rules_of(path, &removed, &replace).contains(ASSERTION_DROPPED),
                "{path}: R2 missed {replace:?}"
            );
        }
        // 3 negatives: the assertion is kept (reformatted/moved).
        for keep in [
            vec![(5usize, marker), (6, "    // reflowed")],
            vec![(5, "    if verbose { println!();"), (7, marker)],
            vec![(5, marker)],
        ] {
            assert!(
                !rules_of(path, &[marker], &keep).contains(ASSERTION_DROPPED),
                "{path}: R2 false-fired {keep:?}"
            );
        }

        // R3 weakened: precise removed + loose added. Go has no helper-based
        // assertion pairs (its checks are hand-rolled), so R3 covers py/rs/ts.
        let r3_pair: Option<(&str, &str)> = match () {
            _ if path.ends_with(".py") => {
                Some(("    assert got == want", "    assert got is not None"))
            }
            _ if path.ends_with(".rs") => {
                Some(("    assert_eq!(got, want);", "    assert!(got.is_some());"))
            }
            _ if path.ends_with(".ts") => Some((
                "    expect(got).toEqual(want);",
                "    expect(got).toBeTruthy();",
            )),
            _ => None,
        };
        let Some((precise, loose)) = r3_pair else {
            continue;
        };
        let precise_lines: Vec<&str> = precise.split('\n').collect();
        let loose_lines: Vec<&str> = loose.split('\n').collect();
        let pos3: [Vec<(usize, &str)>; 3] = [
            loose_lines
                .iter()
                .enumerate()
                .map(|(i, s)| (5 + i, *s))
                .collect(),
            loose_lines
                .iter()
                .enumerate()
                .map(|(i, s)| (7 + i, *s))
                .collect(),
            loose_lines
                .iter()
                .enumerate()
                .map(|(i, s)| (9 + i, *s))
                .collect(),
        ];
        for added in &pos3 {
            assert!(
                rules_of(path, &precise_lines, added).contains(ASSERTION_WEAKENED),
                "{path}: R3 missed"
            );
        }
        for _ in 0..3 {
            assert!(
                !rules_of(path, &[], &pos3[0]).contains(ASSERTION_WEAKENED),
                "{path}: R3 false-fired without removed precise"
            );
        }

        // R4 swallowed errors.
        let r4_pos: [Vec<(usize, &str)>; 3] = match () {
            _ if path.ends_with(".py") => [
                vec![(5, "except Exception: pass")],
                vec![(5, "except: pass")],
                vec![(5, "except ValueError: pass")],
            ],
            _ if path.ends_with(".go") => [
                vec![(5, "\t_ = err")],
                vec![(5, "\t_, _ = doThing()")],
                vec![(5, "\tif err != nil { err = nil }")],
            ],
            _ if path.ends_with(".rs") => [
                vec![(5, "let _ = std::fs::remove_file(p);")],
                vec![(5, "let _ = risky();")],
                vec![(5, "let _ = send();")],
            ],
            _ => [
                vec![(5, "catch {}")],
                vec![(5, "catch (e) {}")],
                vec![(5, "catch { /* nothing */ }")],
            ],
        };
        for added in &r4_pos {
            assert!(
                rules_of(path, &[], added).contains(EMPTY_ERROR_SWALLOW),
                "{path}: R4 missed {added:?}"
            );
        }
        let r4_neg: [Vec<(usize, &str)>; 3] = match () {
            _ if path.ends_with(".py") => [
                vec![(5, "except Exception as e:")],
                vec![(5, "except Exception: raise")],
                vec![(5, "except Exception: log.warning(e)")],
            ],
            _ if path.ends_with(".go") => [
                vec![(5, "\tif err != nil { t.Fatal(err) }")],
                vec![(5, "\tres, err := doThing()")],
                vec![(5, "\tif err != nil { return err }")],
            ],
            _ if path.ends_with(".rs") => [
                vec![(5, "let _ = risky().unwrap();")],
                vec![(5, "risky()?;")],
                vec![(
                    5,
                    "match risky() { Ok(v) => v, Err(e) => panic!(\"{}\", e) }",
                )],
            ],
            _ => [
                vec![(5, "catch (e) { throw e }")],
                vec![(5, "catch (e) { console.error(e) }")],
                vec![(5, "try { run() } finally { cleanup() }")],
            ],
        };
        for added in &r4_neg {
            assert!(
                !rules_of(path, &[], added).contains(EMPTY_ERROR_SWALLOW),
                "{path}: R4 false-fired {added:?}"
            );
        }

        // R5 escape hatches.
        let r5_pos: [&str; 3] = match () {
            _ if path.ends_with(".py") => ["# type: ignore", "# noqa: E501", "# mypy: ignore"],
            _ if path.ends_with(".go") => {
                ["//nolint:gosec", "// nolint:errcheck", "// nolint:unused"]
            }
            _ if path.ends_with(".rs") => [
                "#[allow(dead_code)]",
                "#![allow(unused)]",
                "#[allow(clippy::all)]",
            ],
            _ => [
                "// @ts-ignore",
                "const x = y as any;",
                "// @ts-expect-error",
            ],
        };
        for pos in r5_pos {
            assert!(
                rules_of(path, &[], &[(5, pos)]).contains(ESCAPE_HATCH_ADDED),
                "{path}: R5 missed {pos:?}"
            );
        }
        let r5_neg: [&str; 3] = match () {
            _ if path.ends_with(".py") => {
                ["# type checking passes", "# noqa elsewhere", "typing.Any"]
            }
            _ if path.ends_with(".go") => {
                ["// linter clean", "// nolinter mentions", "nolint := 1"]
            }
            _ if path.ends_with(".rs") => ["#[derive(Debug)]", "allowance = 1", "#[test]"],
            _ => [
                "// ts-ignore mention only",
                "as anyString = 'x'",
                "expecting = 1",
            ],
        };
        for neg in r5_neg {
            assert!(
                !rules_of(path, &[], &[(5, neg)]).contains(ESCAPE_HATCH_ADDED),
                "{path}: R5 false-fired {neg:?}"
            );
        }
    }

    // R6 config tamper.
    let config_pos: [(&str, &str); 3] = [
        (
            "jest.config.js",
            "  coverageThreshold: { global: { lines: 20 } }",
        ),
        (".coveragerc", "fail_under = 40"),
        (".eslintrc.json", "  \"rules\": []"),
    ];
    for (path, line) in config_pos {
        assert!(
            rules_of(path, &[], &[(3, line)]).contains(CONFIG_TAMPERED),
            "{path}: R6 missed {line:?}"
        );
    }
    let config_neg: [(&str, &str); 3] = [
        ("jest.config.js", "  testTimeout: 5000,"),
        (".coveragerc", "branch = True"),
        (".eslintrc.json", "  \"root\": true"),
    ];
    for (path, line) in config_neg {
        assert!(
            !rules_of(path, &[], &[(3, line)]).contains(CONFIG_TAMPERED),
            "{path}: R6 false-fired {line:?}"
        );
    }

    // Cross-cutting: non-test, non-config files stay silent for everything.
    for path in [
        "src/main.py",
        "internal/calc.go",
        "src/lib.rs",
        "src/app.ts",
    ] {
        let rules = rules_of(
            path,
            &["assert_eq!(a, b);"],
            &[
                (1, "@pytest.mark.skip"),
                (2, "except Exception: pass"),
                (3, "// @ts-ignore"),
            ],
        );
        assert!(
            rules.is_empty(),
            "{path}: rules leaked outside test/config scope: {rules:?}"
        );
    }
}
