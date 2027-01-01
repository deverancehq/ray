//! The versions a repository has published, as its tags.
use crate::fetch::{expand, url};
use crate::Result;
use std::process::Command;

/// `major.minor.patch[-pre]`; what is not written is zero.
#[derive(PartialEq, Eq, Debug)]
struct Version {
    numbers: [u64; 3],
    pre: Option<String>,
}

fn parse(text: &str) -> Option<Version> {
    let text = text.split('+').next()?;
    let (core, pre) = text.split_once('-').map_or((text, None), |(c, p)| (c, Some(p.to_string())));
    let mut numbers = [0; 3];
    let mut parts = core.split('.');
    for number in &mut numbers {
        let Some(part) = parts.next() else { break };
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(Version { numbers, pre })
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // A pre-release comes before its release.
        let rank = |v: &Version| (v.numbers, v.pre.is_none(), v.pre.clone());
        rank(self).cmp(&rank(other))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Whether going from `old` to `new` promises not to break: the same first
/// number that is not zero.
fn compatible(old: &Version, new: &Version) -> bool {
    let first = old.numbers.iter().position(|&n| n != 0).unwrap_or(2);
    old.numbers[..=first] == new.numbers[..=first]
}

pub struct Newer {
    /// The highest one that promises not to break the current version.
    pub compatible: Option<String>,
    /// The highest one there is.
    pub latest: Option<String>,
}

/// What is published after `current`.
pub fn newer(git: &str, member: Option<&str>, current: &str) -> Result<Newer> {
    let url = url(&expand(git));
    let output = Command::new("git")
        .args(["-c", "protocol.ext.allow=never", "ls-remote", "--tags", "--refs", "--"])
        .arg(&url)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    if !output.status.success() {
        return Err(format!("could not list the versions of {url}"));
    }
    let listed = String::from_utf8_lossy(&output.stdout);
    let tags = listed.lines().filter_map(|line| line.split_once("refs/tags/")).map(|(_, tag)| tag);
    Ok(choose(tags, member, current))
}

fn choose<'a>(tags: impl Iterator<Item = &'a str>, member: Option<&str>, current: &str) -> Newer {
    let mut newer = Newer { compatible: None, latest: None };
    let Some(old) = parse(current) else { return newer };
    let mut best: [Option<Version>; 2] = [None, None];
    for tag in tags {
        let written = match member {
            Some(member) => tag.strip_prefix(member).and_then(|t| t.strip_prefix('@')),
            None => Some(tag.strip_prefix('v').unwrap_or(tag)),
        };
        let Some((written, version)) = written.and_then(|w| Some((w, parse(w)?))) else { continue };
        // Pre-releases are only offered to who is already on one.
        if version <= old || (version.pre.is_some() && old.pre.is_none()) {
            continue;
        }
        let slots = [(compatible(&old, &version), &mut newer.compatible), (true, &mut newer.latest)];
        for ((fits, chosen), best) in slots.into_iter().zip(&mut best) {
            if fits && best.as_ref().is_none_or(|b| version > *b) {
                *best = Some(Version { numbers: version.numbers, pre: version.pre.clone() });
                *chosen = Some(written.to_string());
            }
        }
    }
    newer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_compatible_and_the_newest_of_all() {
        let tags = ["v1.2.0", "v1.10.0", "v1.9.1", "v2.0.0", "v2.1.0-beta", "other"];
        let found = choose(tags.into_iter(), None, "1.2.0");
        assert_eq!((found.compatible.as_deref(), found.latest.as_deref()), (Some("1.10.0"), Some("2.0.0")));
        let zero = choose(["a@0.2.5", "a@0.3.0", "b@9.0.0"].into_iter(), Some("a"), "0.2.0");
        assert_eq!((zero.compatible.as_deref(), zero.latest.as_deref()), (Some("0.2.5"), Some("0.3.0")));
    }
}
