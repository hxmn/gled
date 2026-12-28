//! GitLab version parsing and the support gate (ADR-0004).

use super::ApiError;

pub const MIN_SUPPORTED: (u32, u32) = (18, 0);

/// A parsed `major.minor.patch` GitLab version (suffixes like `-ee` are ignored).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct GitlabVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl GitlabVersion {
    pub fn parse(text: &str) -> Option<Self> {
        let core = text.trim().split(['-', '+', ' ']).next()?;
        let mut it = core.split('.').map(|p| p.parse::<u32>());
        let major = it.next()?.ok()?;
        let minor = it.next().unwrap_or(Ok(0)).ok()?;
        let patch = it.next().unwrap_or(Ok(0)).ok()?;
        Some(Self {
            major,
            minor,
            patch,
        })
    }

    /// `self >= major.minor`.
    pub fn at_least(&self, major: u32, minor: u32) -> bool {
        (self.major, self.minor) >= (major, minor)
    }
}

impl std::fmt::Display for GitlabVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Fail for GitLab older than 18.0 unless `allow_unsupported` (GLED_ALLOW_UNSUPPORTED=1).
pub fn check_supported(version: &str, allow_unsupported: bool) -> Result<GitlabVersion, ApiError> {
    let parsed = GitlabVersion::parse(version).ok_or_else(|| ApiError::UnsupportedVersion {
        found: version.to_string(),
    })?;
    if !parsed.at_least(MIN_SUPPORTED.0, MIN_SUPPORTED.1) {
        if allow_unsupported {
            tracing::warn!(
                "GitLab {version} is unsupported; continuing because GLED_ALLOW_UNSUPPORTED is set"
            );
        } else {
            return Err(ApiError::UnsupportedVersion {
                found: version.to_string(),
            });
        }
    }
    Ok(parsed)
}

/// Whether the environment allows unsupported versions.
pub fn allow_unsupported_from_env() -> bool {
    std::env::var("GLED_ALLOW_UNSUPPORTED").is_ok_and(|v| !v.is_empty() && v != "0")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_versions_are_rejected() {
        let v = GitlabVersion::parse("18.11.13-ee").unwrap();
        assert_eq!((v.major, v.minor, v.patch), (18, 11, 13));
        assert!(v.at_least(18, 0));
        assert!(!v.at_least(19, 2));
        assert_eq!(GitlabVersion::parse("19.2").unwrap().patch, 0);
        assert!(GitlabVersion::parse("abc").is_none());
        assert!(check_supported("18.0.0", false).is_ok());
        assert!(check_supported("17.11.3-ee", false).is_err());
        assert!(check_supported("17.11.3-ee", true).is_ok());
        assert!(check_supported("garbage", true).is_err());
    }
}
