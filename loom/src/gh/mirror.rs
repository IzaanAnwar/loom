//! Posts a loom comment the author asked to mirror to its issue or PR, through `gh` as the user running
//! `loom serve`. The caller never waits on it: the comment is in loom first, the copy follows.

use crate::domain::ops::comment::MirrorJob;

/// The comment's URL on GitHub, or why posting failed.
pub fn perform(job: &MirrorJob, deadline: std::time::Duration) -> Result<String, String> {
    let (what, url) = if let Some(url) = super::writeback::issue_url(&job.target) {
        ("issue", url)
    } else if super::parse_pr_url(&job.target).is_ok() {
        ("pr", job.target.clone())
    } else {
        return Err(format!("not an issue ref or PR URL: {}", job.target));
    };
    let out = super::cmd::run(&[what, "comment", &url, "--body-file", "-"], Some(job.body.as_bytes()), deadline)
        .map_err(|f| f.text(&format!("gh {what} comment")))?;
    if !out.success {
        return Err(out.stderr);
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(stdout.lines().map(str::trim).find(|l| l.starts_with("https://")).unwrap_or_default().to_string())
}
