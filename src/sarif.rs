//! SARIF 2.1.0 output so GitHub renders findings inline on the PR.

use crate::Finding;
use serde_json::{json, Value};

/// Render findings as a SARIF log with one result each.
pub fn render(findings: &[Finding]) -> String {
    let results: Vec<Value> = findings
        .iter()
        .map(|f| {
            json!({
                "ruleId": f.rule,
                "level": "warning",
                "message": {"text": f.why},
                "locations": [{
                    "physicalLocation": {
                        "artifactLocation": {"uri": f.file},
                        "region": {
                            "startLine": f.line,
                            "snippet": {"text": f.text}
                        }
                    }
                }]
            })
        })
        .collect();

    let log = json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "assertguard",
                    "informationUri": "https://github.com/Jackzigen/assertguard",
                    "rules": rule_descriptors(findings)
                }
            },
            "results": results
        }]
    });
    serde_json::to_string_pretty(&log).unwrap_or_else(|_| "{\"runs\":[]}".into())
}

fn rule_descriptors(findings: &[Finding]) -> Vec<Value> {
    let mut seen = std::collections::BTreeSet::new();
    findings
        .iter()
        .filter(|f| seen.insert(f.rule.clone()))
        .map(|f| {
            json!({
                "id": f.rule,
                "shortDescription": {"text": rule_blurb(&f.rule)}
            })
        })
        .collect()
}

fn rule_blurb(rule: &str) -> &'static str {
    match rule {
        crate::rules::TEST_SKIP_ADDED => "A test skip or focus marker was added.",
        crate::rules::ASSERTION_DROPPED => "Assertions were removed without a replacement.",
        crate::rules::ASSERTION_WEAKENED => "A precise assertion was downgraded to a loose one.",
        crate::rules::EMPTY_ERROR_SWALLOW => "An error path is silently discarded.",
        crate::rules::ESCAPE_HATCH_ADDED => "A type or lint escape hatch was added.",
        crate::rules::CONFIG_TAMPERED => "A coverage or lint gate looks weakened.",
        _ => "Suspicious test change.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Finding;

    fn f(rule: &str, file: &str, line: usize) -> Finding {
        Finding {
            rule: rule.into(),
            file: file.into(),
            line,
            text: "    assert x is not None".into(),
            why: "exact '==' replaced by 'is not None'".into(),
        }
    }

    #[test]
    fn sarif_has_results_and_rules() {
        let out = render(&[
            f("ASSERTION_WEAKENED", "tests/t.py", 11),
            f("TEST_SKIP_ADDED", "tests/t.py", 20),
        ]);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["version"], "2.1.0");
        assert_eq!(v["runs"][0]["results"].as_array().unwrap().len(), 2);
        assert_eq!(
            v["runs"][0]["tool"]["driver"]["rules"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let loc = &v["runs"][0]["results"][0]["locations"][0]["physicalLocation"];
        assert_eq!(loc["artifactLocation"]["uri"], "tests/t.py");
        assert_eq!(loc["region"]["startLine"], 11);
    }

    #[test]
    fn sarif_empty_is_valid() {
        let v: Value = serde_json::from_str(&render(&[])).unwrap();
        assert_eq!(v["runs"][0]["results"].as_array().unwrap().len(), 0);
    }
}
