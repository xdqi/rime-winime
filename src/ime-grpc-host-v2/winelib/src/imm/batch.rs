//! One input transaction may deliver the same result via several IMM paths.
#[derive(Default)]
pub(super) struct Batch {
    pub(super) results: Vec<String>,
    pub(super) characters: Vec<u16>,
    pub(super) error: Option<String>,
}

impl Batch {
    // A single translation may notify synchronously, return the same notices
    // in its list, and post them. Match echoes only across delivery paths
    // at the same ordinal in this translation. Never collapse successive
    // notifications from one source or compare against previous batches.
    pub(super) fn merge_delivery(&mut self, other: Self) {
        let previous = self.results.len();
        for (index, text) in other.results.into_iter().enumerate() {
            if index >= previous {
                self.results.push(text);
            } else if self.results[index].is_empty() {
                self.results[index] = text;
            } else if !text.is_empty() && self.results[index] != text {
                self.results.push(text);
            }
        }
        if self.characters != other.characters {
            self.characters.extend(other.characters);
        }
        self.error = self.error.take().or(other.error);
    }

    pub(super) fn append(self, pending: &mut Option<String>) -> Result<(), String> {
        let mut text = self.results.concat();
        if text.is_empty() {
            text = String::from_utf16_lossy(&self.characters);
        }
        if !text.is_empty() {
            pending.get_or_insert_with(String::new).push_str(&text);
        }
        self.error.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(text: &str) -> Batch {
        Batch {
            results: vec![text.into()],
            ..Default::default()
        }
    }

    #[test]
    fn merge_only_echoes_within_one_translation() {
        let mut pending = None;
        let mut sync = result("你");
        sync.merge_delivery(result("你"));
        sync.merge_delivery(Batch {
            characters: vec![0x4f60],
            ..Default::default()
        });
        sync.append(&mut pending).unwrap();
        assert_eq!(pending.as_deref(), Some("你"));
        result("你").append(&mut pending).unwrap();
        assert_eq!(pending.as_deref(), Some("你你"));
    }

    #[test]
    fn preserve_order_and_partial_output_on_pump_error() {
        let mut batch = result("甲");
        batch.merge_delivery(Batch {
            results: vec!["乙".into(), "乙".into()],
            error: Some("failed read".into()),
            ..Default::default()
        });
        let mut pending = Some("先".into());
        assert_eq!(batch.append(&mut pending), Err("failed read".into()));
        assert_eq!(pending.as_deref(), Some("先甲乙乙"));
    }

    #[test]
    fn character_fallback_preserves_surrogate_pairs_and_repetition() {
        let mut batch = Batch {
            characters: "𠀀𠀀".encode_utf16().collect(),
            ..Default::default()
        };
        batch.merge_delivery(Batch {
            characters: batch.characters.clone(),
            ..Default::default()
        });
        let mut pending = None;
        batch.append(&mut pending).unwrap();
        assert_eq!(pending.as_deref(), Some("𠀀𠀀"));
    }
}
