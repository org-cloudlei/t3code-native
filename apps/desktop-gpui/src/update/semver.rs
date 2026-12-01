//! Version order: node-semver's strict `parse`, `eq`, `gt` and `lt` as electron-updater compares a
//! feed with the running build, and `compareSemverVersions` (`packages/shared/src/semver.ts`) for
//! the lenient comparisons the desktop's own logic makes.

use std::cmp::Ordering;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<String>,
}

fn numeric(part: &str) -> Option<u64> {
    let valid = !part.is_empty()
        && part.chars().all(|c| c.is_ascii_digit())
        && (part == "0" || !part.starts_with('0'));
    valid.then(|| part.parse().ok()).flatten()
}

/// `semver.parse`: `[v]MAJOR.MINOR.PATCH[-pre][+build]`, without leading zeros.
pub fn parse(version: &str) -> Option<Version> {
    let version = version.trim();
    let version = version.strip_prefix(['v', '=']).unwrap_or(version);
    let (version, build) = version.split_once('+').map_or((version, None), |(v, b)| (v, Some(b)));
    if build.is_some_and(|b| b.split('.').any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))) {
        return None;
    }
    let (core, prerelease) = version.split_once('-').map_or((version, None), |(c, p)| (c, Some(p)));
    let mut parts = core.split('.');
    let (major, minor, patch) = (numeric(parts.next()?)?, numeric(parts.next()?)?, numeric(parts.next()?)?);
    if parts.next().is_some() {
        return None;
    }
    let prerelease: Vec<String> = match prerelease {
        None => Vec::new(),
        Some(pre) => {
            let ids: Vec<&str> = pre.split('.').collect();
            let valid = ids.iter().all(|id| {
                !id.is_empty()
                    && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                    && (!id.chars().all(|c| c.is_ascii_digit()) || numeric(id).is_some())
            });
            if !valid {
                return None;
            }
            ids.into_iter().map(str::to_owned).collect()
        }
    };
    Some(Version { major, minor, patch, prerelease })
}

fn compare_identifier(left: &str, right: &str) -> Ordering {
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    match (digits(left), digits(right)) {
        (true, true) => {
            let (l, r) = (left.trim_start_matches('0'), right.trim_start_matches('0'));
            l.len().cmp(&r.len()).then_with(|| l.cmp(r))
        }
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => left.cmp(right),
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (l, r) in self.prerelease.iter().zip(&other.prerelease) {
                        let order = compare_identifier(l, r);
                        if order != Ordering::Equal {
                            return order;
                        }
                    }
                    self.prerelease.len().cmp(&other.prerelease.len())
                }
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// `compareSemverVersions`: missing minor and patch parts count as zero, build metadata is
/// ignored, and versions it cannot read compare as text.
pub fn compare(left: &str, right: &str) -> Ordering {
    let lenient = |value: &str| {
        let value = value.trim().split('+').next().unwrap_or_default();
        let (main, pre) = value.split_once('-').map_or((value, None), |(m, p)| (m, Some(p)));
        let mut segments: Vec<&str> = main.split('.').map(str::trim).filter(|s| !s.is_empty()).collect();
        while !segments.is_empty() && segments.len() < 3 {
            segments.push("0");
        }
        let main = segments.join(".");
        let main = main.strip_prefix('v').unwrap_or(&main).to_owned();
        let mut numbers = main.split('.');
        let (major, minor, patch) = (
            numbers.next()?.parse::<u64>().ok()?,
            numbers.next()?.parse::<u64>().ok()?,
            numbers.next()?.parse::<u64>().ok()?,
        );
        if numbers.next().is_some() {
            return None;
        }
        let prerelease = pre
            .map(|p| p.split('.').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect())
            .unwrap_or_default();
        Some(Version { major, minor, patch, prerelease })
    };
    match (lenient(left), lenient(right)) {
        (Some(l), Some(r)) => l.cmp(&r),
        _ => left.cmp(right),
    }
}

/// `cliReleaseChannelOf`: `x.y.z-nightly.YYYYMMDD.n` and `-preview.` builds; anything else is
/// stable.
pub fn release_channel_of(version: &str) -> &'static str {
    let Some((base, rest)) = version.split_once('-') else {
        return "stable";
    };
    if base.is_empty() || base.contains('+') {
        return "stable";
    }
    let mut parts = rest.split('.');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(kind @ ("nightly" | "preview")), Some(date), Some(n), None)
            if date.len() == 8
                && date.chars().all(|c| c.is_ascii_digit())
                && !n.is_empty()
                && n.chars().all(|c| c.is_ascii_digit()) =>
        {
            if kind == "nightly" { "nightly" } else { "preview" }
        }
        _ => "stable",
    }
}

/// `desktopUpdateChannelOf`.
pub fn channel_of(version: &str) -> &'static str {
    if release_channel_of(version) == "nightly" { "nightly" } else { "latest" }
}

/// `acceptsTrackSwitchRelease`: a build on the switch's track at least as new as the checked one.
pub fn accepts_track_switch_release(found: &str, channel: &str, checked: &str) -> bool {
    release_channel_of(found) == if channel == "nightly" { "nightly" } else { "stable" }
        && compare(found, checked) != Ordering::Less
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_versions_as_node_semver() {
        let v = |s: &str| parse(s).unwrap();
        assert!(v("0.1.14") > v("0.1.13"));
        assert!(v("0.1.14") > v("0.1.14-nightly.20261130.3"));
        assert!(v("0.1.14-nightly.20261130.10") > v("0.1.14-nightly.20261130.9"));
        assert!(v("0.1.14-nightly.20261201.1") > v("0.1.14-nightly.20261130.9"));
        assert!(v("1.0.0-alpha.beta") > v("1.0.0-alpha.1"));
        assert!(v("1.0.0-alpha") < v("1.0.0-alpha.1"));
        assert_eq!(v("v1.2.3+build.5"), v("1.2.3"));
        for bad in ["1.2", "1.2.3.4", "01.2.3", "1.2.3-", "1.2.3-01", "x.y.z", ""] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn compares_leniently_like_the_shared_helper() {
        assert_eq!(compare("1.2", "1.2.0"), Ordering::Equal);
        assert_eq!(compare("0.1.14-nightly.20261130.3", "0.1.13"), Ordering::Greater);
        assert_eq!(compare("1.0.0", "1.0.0-preview.20261130.1"), Ordering::Greater);
        assert_eq!(compare("garbage", "1.0.0"), "garbage".cmp("1.0.0"));
    }

    #[test]
    fn names_release_tracks() {
        assert_eq!(channel_of("0.1.13"), "latest");
        assert_eq!(channel_of("0.1.14-nightly.20261130.3"), "nightly");
        assert_eq!(channel_of("0.1.14-preview.20261130.3"), "latest");
        assert_eq!(release_channel_of("0.1.14-preview.20261130.3"), "preview");
        assert_eq!(channel_of("0.1.14-nightly.2026113.3"), "latest");
        assert!(accepts_track_switch_release("0.1.15", "latest", "0.1.14"));
        assert!(!accepts_track_switch_release("0.1.13", "latest", "0.1.14"));
        assert!(!accepts_track_switch_release("0.1.15-nightly.20261201.1", "latest", "0.1.14"));
    }
}
