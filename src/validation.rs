use chrono::{DateTime, Utc};
use url::Url;

pub(crate) fn parse_target_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

pub(crate) fn is_valid_alias(alias: &str) -> bool {
    !alias.is_empty()
        && alias.len() <= 32
        && alias
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        && !matches!(alias, "health" | "urls")
}

pub(crate) fn parse_expires_at(raw: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let expires_at = DateTime::parse_from_rfc3339(raw).ok()?.with_timezone(&Utc);

    (expires_at > now).then_some(expires_at)
}

#[cfg(test)]
mod tests {
    use crate::validation::{is_valid_alias, parse_expires_at, parse_target_url};
    use chrono::{Duration, Utc};

    #[test]
    fn accepts_http_and_https_urls() {
        assert!(parse_target_url("http://example.com").is_some());
        assert!(parse_target_url("https://example.com/a?b=1").is_some());
    }

    #[test]
    fn rejects_invalid_or_non_http_urls() {
        assert!(parse_target_url("bukan-url").is_none());
        assert!(parse_target_url("javascript:alert(1)").is_none());
        assert!(parse_target_url("ftp://example.com").is_none());
    }

    #[test]
    fn accepts_valid_aliases() {
        assert!(is_valid_alias("artikel-1_ok"));
        assert!(is_valid_alias(&"a".repeat(32)));
    }

    #[test]
    fn rejects_invalid_aliases() {
        assert!(!is_valid_alias(""));
        assert!(!is_valid_alias(&"a".repeat(33)));
        assert!(!is_valid_alias("ada spasi"));
        assert!(!is_valid_alias("a/b"));
        assert!(!is_valid_alias("health"));
        assert!(!is_valid_alias("urls"));
    }

    #[test]
    fn accepts_future_expiration() {
        let now = Utc::now();
        let future = (now + Duration::hours(1)).to_rfc3339();

        assert!(parse_expires_at(&future, now).is_some());
    }

    #[test]
    fn rejects_past_or_invalid_expiration() {
        let now = Utc::now();
        let past = (now - Duration::minutes(1)).to_rfc3339();

        assert!(parse_expires_at(&past, now).is_none());
        assert!(parse_expires_at("bukan-tanggal", now).is_none());
    }
}
