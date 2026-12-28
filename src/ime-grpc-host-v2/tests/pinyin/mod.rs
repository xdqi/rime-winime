// The direct IMM and RPC checks use the same Pinyin fixture. Do not assume a
// particular spelling separator in the preedit (e.g. nihao versus ni'hao).
pub fn check_nihao_step(key: u8, accepted: bool, commit: Option<&str>, preedit: &str) {
    assert!(accepted, "rejected key {:?}", key as char);
    if key == b' ' {
        assert_eq!(commit, Some("你好"), "Space must finish the conversion");
        assert!(preedit.is_empty(), "preedit left after Space: {preedit:?}");
    } else {
        assert_eq!(commit, None, "early commit after {:?}", key as char);
        assert!(!preedit.is_empty(), "no preedit after {:?}", key as char);
    }
}
