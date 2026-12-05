// assertguard — AST-grade detector for AI-agent test cheating.
//
//	assertguard [flags]            # scan cwd
//	  --repo DIR                   repository (default: .)
//	  --staged                     scan staged changes (default: working tree)
//	  --base B --head H            scan a committed range
//	  --format text|json|sarif
//	  --quiet                      exit code only
//
// Exit codes: 0 clean · 1 findings · 2 assertguard itself failed.
// In --hook mode it reads a Claude Code PostToolUse event on stdin and
// exits 2 (block) when the just-written test file trips a rule.
use assertguard::{sarif, scan, summarize, Mode};
use std::io::Read;

fn main() {
    let mut repo = String::from(".");
    let mut format = String::from("text");
    let mut staged = false;
    let mut quiet = false;
    let mut hook = false;
    let mut base: Option<String> = None;
    let mut head: Option<String> = None;

    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--repo" => repo = args.next().unwrap_or_else(|| die("--repo needs a value")),
            "--format" => format = args.next().unwrap_or_else(|| die("--format needs a value")),
            "--staged" => staged = true,
            "--quiet" | "-q" => quiet = true,
            "--hook" => hook = true,
            "--base" => base = Some(args.next().unwrap_or_else(|| die("--base needs a value"))),
            "--head" => head = Some(args.next().unwrap_or_else(|| die("--head needs a value"))),
            "--help" | "-h" => {
                print_help();
                return;
            }
            other => die(&format!("unknown argument {other} (try --help)")),
        }
    }

    if hook {
        run_hook(&repo);
        return;
    }

    let mode = match (base, head) {
        (Some(b), Some(h)) => Mode::Range(b, h),
        (Some(_), None) | (None, Some(_)) => die("--base and --head go together"),
        _ if staged => Mode::Staged,
        _ => Mode::Worktree,
    };

    let findings = match scan(&repo, &mode) {
        Ok(f) => f,
        Err(e) => die(&e),
    };

    if quiet {
        std::process::exit(if findings.is_empty() { 0 } else { 1 });
    }

    match format.as_str() {
        "json" => println!(
            "{}",
            serde_json::to_string_pretty(&findings).unwrap_or_else(|_| "[]".into())
        ),
        "sarif" => println!("{}", sarif::render(&findings)),
        _ => render_text(&repo, &mode, &findings),
    }

    if !findings.is_empty() {
        std::process::exit(1);
    }
}

fn render_text(repo: &str, mode: &Mode, findings: &[assertguard::Finding]) {
    let mode_label = match mode {
        Mode::Staged => "staged".into(),
        Mode::Worktree => "working tree".into(),
        Mode::Range(b, h) => format!("{b}..{h}"),
    };
    if findings.is_empty() {
        println!("assertguard: clean ({repo}, {mode_label}) — no test cheating found");
        return;
    }
    println!(
        "assertguard: {} finding(s) in {repo} ({mode_label})",
        findings.len()
    );
    for f in findings {
        println!("  {} {}:{} — {}", f.rule, f.file, f.line, f.why);
        println!("    | {}", f.text);
    }
    let counts = summarize(findings);
    let total: Vec<String> = counts.iter().map(|(k, v)| format!("{k}×{v}")).collect();
    println!("  by rule: {}", total.join(", "));
}

/// Claude Code PostToolUse hook: read the event, scan the touched file if it
/// is a test file, exit 2 with guidance when a rule trips. The tool name is
/// Write or Edit; the file path sits in tool_input.file_path.
fn run_hook(repo: &str) {
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        std::process::exit(0); // unreadable event: never block on our own failure
    }
    let event: serde_json::Value = match serde_json::from_str(&input) {
        Ok(v) => v,
        Err(_) => std::process::exit(0),
    };
    let path = event
        .pointer("/tool_input/file_path")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if path.is_empty() {
        std::process::exit(0);
    }
    // Diff the file against HEAD in the repo; a brand-new file diffs whole.
    let out = std::process::Command::new("git")
        .args(["diff", "HEAD", "--", &path])
        .current_dir(repo)
        .output();
    let Ok(out) = out else { std::process::exit(0) };
    if !out.status.success() {
        std::process::exit(0);
    }
    let diffs = assertguard::parse_diff(&String::from_utf8_lossy(&out.stdout));
    let mut findings = Vec::new();
    for d in diffs {
        findings.extend(assertguard::rules::check_file(&d));
    }
    if findings.is_empty() {
        std::process::exit(0);
    }
    eprintln!("assertguard: this edit looks like test cheating — fix the code, not the test:");
    for f in &findings {
        eprintln!("  {} {}:{} — {}", f.rule, f.file, f.line, f.why);
    }
    eprintln!("  If this change is genuinely intended, rerun the tool call and justify it in the message; do not weaken tests to pass.");
    std::process::exit(2);
}

fn print_help() {
    println!(
        "assertguard — detect AI-agent test cheating in a diff\n\n\
		 usage: assertguard [--repo DIR] [--staged | --base B --head H]\n\
		                    [--format text|json|sarif] [--quiet] [--hook]\n\n\
		 exit: 0 clean · 1 findings · 2 internal error (or hook block)"
    );
}

fn die(msg: &str) -> ! {
    eprintln!("assertguard: {msg}");
    std::process::exit(2);
}
