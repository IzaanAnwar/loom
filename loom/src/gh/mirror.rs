//! Posts a loom comment the author asked to mirror to its issue or PR, through the GitHub host as the user
//! running `loom serve`. The caller never waits on it: the comment is in loom first, the copy follows.

use crate::domain::ops::comment::MirrorJob;

/// The comment's URL on GitHub, or why posting failed.
pub fn perform(job: &MirrorJob, deadline: std::time::Duration) -> Result<String, String> {
    let url = match super::writeback::issue_url(&job.target) {
        Some(url) => url,
        None if super::parse_pr_url(&job.target).is_ok() => job.target.clone(),
        None => return Err(format!("not an issue ref or PR URL: {}", job.target)),
    };
    let target = super::host::Target::from_url(&url).ok_or_else(|| format!("not an issue or PR URL: {url}"))?;
    super::host::current().comment(&target, &job.body, deadline)
}
