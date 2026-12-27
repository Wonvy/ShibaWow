//! 界面文字。加一种语言：放一个 lang/xx.txt，再在这里加一行。
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

pub const LANGS: [(&str, &str); 8] = [
    ("en", include_str!("../lang/en.txt")),
    ("zh-Hans", include_str!("../lang/zh-Hans.txt")),
    ("zh-Hant", include_str!("../lang/zh-Hant.txt")),
    ("ja", include_str!("../lang/ja.txt")),
    ("ko", include_str!("../lang/ko.txt")),
    ("es", include_str!("../lang/es.txt")),
    ("fr", include_str!("../lang/fr.txt")),
    ("de", include_str!("../lang/de.txt")),
];
static NOW: AtomicUsize = AtomicUsize::new(0);

pub fn set(i: usize) {
    NOW.store(i, Relaxed)
}
pub fn now() -> usize {
    NOW.load(Relaxed)
}

pub fn find(lang: usize, key: &str) -> Option<&'static str> {
    LANGS[lang].1.lines().filter_map(|l| l.split_once('=')).find(|l| l.0 == key).map(|l| l.1)
}
/// 找不到时退回英文，再退回键名本身。
pub fn t(key: &'static str) -> &'static str {
    find(now(), key).or_else(|| find(0, key)).unwrap_or(key)
}

/// 把系统给的语言代码（zh-CN、zh_TW.UTF-8、ja-JP…）对应到我们有的语言。
pub fn pick(code: &str) -> Option<usize> {
    let code = code.split(['.', '@']).next()?.replace('_', "-").to_lowercase();
    let mut parts = code.split('-');
    let main = parts.next()?;
    let want = if main == "zh" {
        let hant = !code.contains("hans") && parts.any(|p| matches!(p, "hant" | "tw" | "hk" | "mo"));
        if hant { "zh-Hant" } else { "zh-Hans" }
    } else {
        main
    };
    LANGS.iter().position(|l| l.0 == want)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picks() {
        let id = |c| pick(c).map(|i| LANGS[i].0);
        assert_eq!(id("zh-CN"), Some("zh-Hans"));
        assert_eq!(id("zh_TW.UTF-8"), Some("zh-Hant"));
        assert_eq!(id("zh-Hant-HK"), Some("zh-Hant"));
        assert_eq!(id("zh-Hans-HK"), Some("zh-Hans"));
        assert_eq!(id("de_DE@euro"), Some("de"));
        assert_eq!(id("C"), None);
        assert_eq!(id("xx-YY"), None);
    }
    #[test]
    fn same_keys_everywhere() {
        let keys = |i: usize| LANGS[i].1.lines().map(|l| l.split_once('=').unwrap().0).collect::<Vec<_>>();
        for i in 1..LANGS.len() {
            assert_eq!(keys(0), keys(i), "{}", LANGS[i].0);
            assert!(find(i, "err_close").unwrap().contains("{}") && find(i, "err_run").unwrap().contains("{}"));
            assert!(find(i, "self_update").unwrap().contains("{}") && find(i, "self_ready").unwrap().contains("{}"));
        }
        for d in crate::catalog::defs() {
            assert!(find(0, d.name).is_some(), "{}", d.name);
        }
    }
}
