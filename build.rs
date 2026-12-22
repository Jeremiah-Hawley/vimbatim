// Bake the git short SHA in for crash/bug reports; "unknown" when built without .git.
fn main() {
    let sha = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());

    println!("cargo:rustc-env=VIMBATIM_GIT_SHA={sha}");
    // Unlike HEAD, which only names the branch, this changes with every commit.
    println!("cargo:rerun-if-changed=.git/logs/HEAD");
}
