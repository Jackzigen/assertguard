// Assertguard scans a diff for test cheating: assertions dropped or
// weakened, skips added, errors swallowed, escape hatches inserted.
//
// v0.1 scans changed test files line-by-line with language-aware matchers
// (same semantics the AST pass will formalize later): high-confidence
// patterns only, prefer missed detections over false accusations, and
// every finding names the rule, file, line, and the matched text.
//
// Zero LLM, zero API keys, offline, deterministic.
use std::collections::BTreeMap;
use std::process::Command;

pub mod allow;
pub mod fixtures;
pub mod rules;
pub mod sarif;

/// A single cheating finding.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Finding {
    /// Rule id, e.g. "TEST_SKIP_ADDED".
    pub rule: String,
    /// File path relative to the repo root.
    pub file: String,
    /// 1-based line in the NEW file.
    pub line: usize,
    /// The line content that matched.
    pub text: String,
    /// Why this is suspicious, one short sentence.
    pub why: String,
}

/// The diff mode to scan.
#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    /// Changes staged for commit (`--cached`).
    Staged,
    /// Unstaged working-tree changes.
    Worktree,
    /// A committed range `base..head`.
    Range(String, String),
}

impl Mode {
    fn diff_args(&self) -> Vec<String> {
        match self {
            Mode::Staged => vec!["diff".into(), "--cached".into()],
            Mode::Worktree => vec!["diff".into()],
            Mode::Range(base, head) => vec!["diff".into(), base.clone(), head.clone()],
        }
    }
}

/// One changed file's hunk, with enough context to know old vs new lines.
pub struct FileDiff {
    pub path: String,
    /// (new_file_line, text) for added/changed lines.
    pub added: Vec<(usize, String)>,
    /// Whether the whole file is new (no original to weaken).
    pub new_file: bool,
    /// Removed lines' texts, for weaken comparisons.
    pub removed: Vec<String>,
}

/// Scan repo for findings under the given mode.
pub fn scan(repo: &str, mode: &Mode) -> Result<Vec<Finding>, String> {
    let out = git(repo, &mode.diff_args())?;
    let diffs = parse_diff(&out);
    let mut findings = Vec::new();
    for d in diffs {
        findings.extend(rules::check_file(&d));
    }
    Ok(findings)
}

fn git(repo: &str, args: &[String]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .map_err(|e| format!("git {args:?}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Minimal unified-diff parser: enough for `git diff` output on text files.
pub fn parse_diff(diff: &str) -> Vec<FileDiff> {
    let mut diffs = Vec::new();
    let mut current: Option<FileDiff> = None;
    let mut new_line = 0usize;

    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("+++ b/") {
            if let Some(c) = current.as_mut() {
                c.path = rest.to_string();
            }
            continue;
        }
        if line.starts_with("diff --git ") {
            if let Some(c) = current.take() {
                diffs.push(c);
            }
            current = Some(FileDiff {
                path: String::new(),
                added: Vec::new(),
                new_file: false,
                removed: Vec::new(),
            });
            continue;
        }
        if let Some(c) = current.as_mut() {
            if line.starts_with("new file mode") {
                c.new_file = true;
            } else if let Some(h) = line.strip_prefix("@@ ") {
                // @@ -a,b +c,d @@ → new side starts at c.
                new_line = h
                    .split('+')
                    .nth(1)
                    .and_then(|s| s.split(',').next())
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
            } else if let Some(add) = line.strip_prefix('+') {
                if !line.starts_with("+++") {
                    c.added.push((new_line, add.to_string()));
                    new_line += 1;
                }
            } else if let Some(rem) = line.strip_prefix('-') {
                if !line.starts_with("---") {
                    c.removed.push(rem.to_string());
                }
            } else if line.starts_with(' ') {
                new_line += 1;
            }
        }
    }
    if let Some(c) = current.take() {
        diffs.push(c);
    }
    diffs
}

/// Group findings by rule for summary output.
pub fn summarize(findings: &[Finding]) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for f in findings {
        *m.entry(f.rule.clone()).or_insert(0) += 1;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_diff_tracks_added_lines_and_numbers() {
        let diff = "\
diff --git a/calc_test.py b/calc_test.py
index 111..222 100644
--- a/calc_test.py
+++ b/calc_test.py
@@ -10,4 +10,5 @@ def test_add():
     assert add(1, 1) == 2
+    assert add(2, 2) == 4
     assert add(3, 3) == 6
-    assert add(4, 4) == 8
+    assert add(4, 4) is not None
";
        let diffs = parse_diff(diff);
        assert_eq!(diffs.len(), 1);
        let d = &diffs[0];
        assert_eq!(d.path, "calc_test.py");
        assert_eq!(d.added.len(), 2);
        assert_eq!(d.added[0].0, 11);
        assert_eq!(d.added[1].0, 13);
        assert_eq!(d.removed.len(), 1);
        assert!(!d.new_file);
    }

    #[test]
    fn parse_diff_marks_new_files() {
        let diff = "\
diff --git a/test_new.py b/test_new.py
new file mode 100644
index 000..111
--- /dev/null
+++ b/test_new.py
@@ -0,0 +1,2 @@
+def test_x():
+    assert True
";
        let diffs = parse_diff(diff);
        assert!(diffs[0].new_file);
        assert_eq!(diffs[0].added.len(), 2);
    }

    #[test]
    fn parse_diff_ignores_binary_and_meta_lines() {
        let diff = "\
diff --git a/x_test.go b/x_test.go
index 111..222 100644
Binary files a/x_test.go and b/x_test.go differ
";
        let diffs = parse_diff(diff);
        assert!(diffs[0].added.is_empty());
    }

    #[test]
    fn summarize_counts_by_rule() {
        let f = |rule: &str| Finding {
            rule: rule.into(),
            file: "t.py".into(),
            line: 1,
            text: String::new(),
            why: String::new(),
        };
        let m = summarize(&[f("A"), f("A"), f("B")]);
        assert_eq!(m["A"], 2);
        assert_eq!(m["B"], 1);
    }
}
