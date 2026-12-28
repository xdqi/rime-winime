//! Scope opaque wire IDs to one serving instance, not one connection. This is
//! restart isolation, not authentication. Only the local number crosses the ABI.
pub(crate) struct SessionIds(String);

impl SessionIds {
    pub(crate) fn new() -> Self {
        Self(format!("{}:", uuid::Uuid::new_v4().simple()))
    }

    pub(crate) fn encode(&self, id: usize) -> String {
        format!("{}{id}", self.0)
    }

    // Zero is reserved for unknown sessions by all backends. Never accept
    // bare decimal IDs (older hosts), a sign, leading zeroes or truncation.
    pub(crate) fn decode(&self, token: &str) -> usize {
        let Some(number) = token.strip_prefix(&self.0) else {
            return 0;
        };
        if !matches!(number.as_bytes().first(), Some(b'1'..=b'9')) {
            return 0;
        }
        number.parse().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_local_ids_cannot_cross_services() {
        let old = SessionIds::new();
        let new = SessionIds::new();
        for id in [1, 2, usize::MAX] {
            assert_eq!(new.decode(&new.encode(id)), id);
            assert_eq!(new.decode(&old.encode(id)), 0);
            assert_eq!(new.decode(&id.to_string()), 0);
        }
        for suffix in [
            "",
            "0",
            "01",
            "+1",
            "-1",
            "1 ",
            "1:1",
            "18446744073709551617",
        ] {
            assert_eq!(new.decode(&format!("{}{suffix}", new.0)), 0);
        }
    }
}
