//! `loom search setup`: the one network use of search. Fetches the pinned model, vocab and ONNX Runtime once (with
//! `curl`, HTTPS only), checks each by SHA-256 and moves it into the models directory. `--from <dir>` takes files
//! already downloaded instead.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::{MODEL, Pinned, VOCAB, runtime, sha256_file};
use crate::error::{Error, Result};

#[derive(Debug, serde::Serialize)]
pub struct Installed {
    pub name: String,
    /// `kept` (already there and matching), `copied` (from --from) or `downloaded`.
    pub how: &'static str,
}

fn url_name(p: &Pinned) -> &str {
    p.url.rsplit('/').next().unwrap_or(p.name)
}

fn fetch(p: &Pinned, to: &Path) -> Result<()> {
    let status = Command::new("curl")
        .args(["-fsSL", "--proto", "=https", "--retry", "2", "-o"])
        .arg(to)
        .arg(p.url)
        .status()
        .map_err(|e| Error::internal(format!("cannot run curl: {e}")))?;
    if !status.success() {
        return Err(Error::internal(format!("curl could not fetch {}", p.url)));
    }
    Ok(())
}

fn check(path: &Path, want: &str) -> Result<()> {
    let got = sha256_file(path)?;
    if got != want {
        return Err(Error::refused(format!("{} has SHA-256 {got}, not the pinned {want}", path.display())));
    }
    Ok(())
}

/// The file the pinned entry names, ready to move into place, from `from` or the network.
fn obtain(p: &Pinned, from: Option<&Path>, tmp: &Path) -> Result<(PathBuf, &'static str)> {
    let local = from.and_then(|d| [d.join(p.name), d.join(url_name(p))].into_iter().find(|f| f.is_file()));
    let (got, how) = match &local {
        Some(f) => (f.clone(), "copied"),
        None if from.is_some() => {
            return Err(Error::usage(format!(
                "{} has neither {} nor {}",
                from.unwrap().display(),
                p.name,
                url_name(p)
            )));
        }
        None => {
            let f = tmp.join(url_name(p));
            fetch(p, &f)?;
            (f, "downloaded")
        }
    };
    let (Some(member), Some(archive_sha)) = (p.member, p.archive_sha256) else {
        check(&got, p.sha256)?;
        return Ok((got, how));
    };
    if sha256_file(&got)? == p.sha256 {
        return Ok((got, how));
    }
    check(&got, archive_sha)?;
    let status = Command::new("tar").arg("-xzf").arg(&got).arg("-C").arg(tmp).arg(member).status()?;
    if !status.success() {
        return Err(Error::internal(format!("tar could not extract {member}")));
    }
    let out = tmp.join(member);
    check(&out, p.sha256)?;
    Ok((out, how))
}

pub fn run(dir: &Path, from: Option<&Path>) -> Result<Vec<Installed>> {
    let rt = runtime().ok_or_else(|| {
        Error::refused("loom pins no ONNX Runtime for this platform yet; search stays lexical (exact words)")
    })?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".setup-{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    let result = (|| {
        let mut out = Vec::new();
        for p in [&MODEL, &VOCAB, &rt] {
            let dest = dir.join(p.name);
            if dest.is_file() && sha256_file(&dest)? == p.sha256 {
                out.push(Installed { name: p.name.into(), how: "kept" });
                continue;
            }
            let (file, how) = obtain(p, from, &tmp)?;
            let staged = tmp.join(format!("{}.staged", p.name));
            std::fs::copy(&file, &staged)?;
            check(&staged, p.sha256)?;
            std::fs::rename(&staged, &dest)?;
            out.push(Installed { name: p.name.into(), how });
        }
        Ok(out)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_does_not_match_its_pin_is_refused_and_nothing_is_installed() {
        let base = std::env::temp_dir().join(format!("loom-setup-{}", std::process::id()));
        let (from, dir) = (base.join("from"), base.join("models"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(from.join(MODEL.name), b"not the model").unwrap();
        let r = run(&dir, Some(&from));
        if runtime().is_some() {
            let e = r.unwrap_err();
            assert!(e.message.contains("pinned"), "{}", e.message);
            assert!(!dir.join(MODEL.name).exists());
        } else {
            assert!(r.is_err());
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
