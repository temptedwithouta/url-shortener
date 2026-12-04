use chrono::{DateTime, Utc};

#[derive(Clone)]
pub(crate) struct CacheEntry {
    pub(crate) url: String,
    pub(crate) expires_at: Option<DateTime<Utc>>,
}

impl CacheEntry {
    pub(crate) fn is_valid(&self, now: DateTime<Utc>) -> bool {
        self.expires_at.map_or(true, |expires_at| expires_at > now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn entry(expires_at: Option<DateTime<Utc>>) -> CacheEntry {
        CacheEntry {
            url: String::from("https://example.com"),
            expires_at,
        }
    }

    #[test]
    fn entry_without_expiration_is_valid() {
        assert!(entry(None).is_valid(Utc::now()));
    }

    #[test]
    fn entry_with_future_expiration_is_valid() {
        let now = Utc::now();

        assert!(entry(Some(now + Duration::minutes(1))).is_valid(now));
    }

    #[test]
    fn entry_expiring_now_or_earlier_is_invalid() {
        let now = Utc::now();

        assert!(!entry(Some(now)).is_valid(now));
        assert!(!entry(Some(now - Duration::minutes(1))).is_valid(now));
    }
}
