//! Startup only. Never probe an IME by loading it to decide whether to route.
use clap::ValueEnum;

#[derive(Clone, Copy, Debug, PartialEq, ValueEnum)]
pub enum Policy {
    Auto,
    Off,
    #[value(name = "16")]
    Bytes16,
    #[value(name = "40")]
    Bytes40,
    #[value(name = "64")]
    Bytes64,
    #[value(name = "128")]
    Bytes128,
    #[value(name = "256")]
    Bytes256,
}

impl Policy {
    pub fn prepare(self, prepare: impl FnOnce(u32) -> Option<i32>) -> Result<(), String> {
        let cutoff = match self {
            // Empty qualification list. In particular --tip-dll need not be the
            // server selected by COM. Do not change policy after the first Open.
            Self::Auto => {
                eprintln!("ime-heap: auto -> native (no qualified combinations)");
                return Ok(());
            }
            Self::Off => {
                eprintln!("ime-heap: off -> native");
                return Ok(());
            }
            Self::Bytes16 => 16,
            Self::Bytes40 => 40,
            Self::Bytes64 => 64,
            Self::Bytes128 => 128,
            Self::Bytes256 => 256,
        };
        let status = prepare(cutoff)
            .ok_or_else(|| format!("ime-heap: {cutoff} requires a routing-enabled companion"))?;
        if status != 1 {
            return Err(format!("ime-heap: {cutoff} preparation failed: {status}"));
        }
        eprintln!("ime-heap: {cutoff} -> mimalloc (experimental, cutoff {cutoff} B)");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_needs_no_export_and_explicit_never_silently_falls_back() {
        assert!(Policy::Off.prepare(|_| unreachable!()).is_ok());
        assert!(Policy::Auto.prepare(|_| unreachable!()).is_ok());
        for v in ["16", "40", "64", "128", "256"] {
            let policy = Policy::from_str(v, false).unwrap();
            assert!(policy.prepare(|_| None).is_err());
            let expected = v.parse().unwrap();
            assert!(crate::abi::valid_heap_cutoff(expected));
            policy
                .prepare(|n| {
                    assert_eq!(n, expected);
                    Some(1)
                })
                .unwrap();
            assert!(policy.prepare(|_| Some(-1)).is_err());
        }
        for v in ["", "0", "all", "pass", "41", "512"] {
            assert!(Policy::from_str(v, false).is_err());
        }
    }
}
