//! 软件清单、发布列表的解析，以及为当前系统挑安装包。
use std::cmp::Ordering;
use tinyjson::JsonValue as J;

pub struct Def {
    pub name: &'static str,
    pub source: &'static str,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub kind: &'static str,
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub aliases: Vec<&'static str>,
    /// 插件的宿主：(进程名, 显示名)
    #[cfg_attr(not(windows), allow(dead_code))]
    pub host: Option<(&'static str, &'static str)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub date: String,
    pub size: u64,
    pub sha: String,
    pub url: String,
    pub pre: bool,
    pub notes: String,
}

pub fn defs() -> Vec<Def> {
    let line = |l: &'static str| {
        let f: Vec<_> = l.split('|').collect();
        Def { name: f[0], source: f[1], kind: f[2], aliases: f[3].split(',').collect(), host: f[4].split_once('=') }
    };
    include_str!("../apps.txt").lines().filter(|l| !l.starts_with('#') && !l.is_empty()).map(line).collect()
}

fn numbers(v: &str) -> Vec<u64> {
    let v = v.split(['-', '+']).next().unwrap_or("");
    let mut n: Vec<u64> = v.split('.').map(|p| p.trim_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(0)).collect();
    while n.last() == Some(&0) {
        n.pop();
    }
    n
}
pub fn compare(a: &str, b: &str) -> Ordering {
    numbers(a).cmp(&numbers(b)).then_with(|| b.contains('-').cmp(&a.contains('-')))
}

fn at<'a>(v: &'a J, key: &str) -> Option<&'a J> {
    v.get::<std::collections::HashMap<String, J>>()?.get(key)
}
fn text<'a>(v: &'a J, key: &str) -> Option<&'a str> {
    at(v, key)?.get::<String>().map(|s| s.as_str())
}
fn number(v: &J, key: &str) -> u64 {
    at(v, key).and_then(|n| n.get::<f64>()).map_or(0, |n| *n as u64)
}
fn sha(s: &str) -> Option<String> {
    let s = s.strip_prefix("sha256:").unwrap_or(s).to_lowercase();
    (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then_some(s)
}

/// 给每个文件名打分，挑最合适的。os/arch 用 std::env::consts 的写法。
fn fits(name: &str, os: &str, arch: &str) -> Option<u32> {
    let n = name.to_lowercase();
    let has = |list: &[&str]| list.iter().any(|w| n.contains(w));
    let arm = has(&["arm64", "aarch64"]);
    let want_arm = arch == "aarch64";
    if has(&["-cli", "symbols", "win7", "server"]) {
        return None;
    }
    let ok = match os {
        "windows" => n.ends_with(".exe") && !has(&["_x86", "-x86-", "i686", "ia32"]),
        "macos" => n.ends_with(".dmg") || (n.ends_with(".zip") && n.contains("mac")),
        _ => n.ends_with(".appimage") || n.ends_with("linux-x86_64") || n.ends_with("linux-aarch64"),
    };
    if !ok || (arm && !want_arm) {
        return None;
    }
    let mut cost = 0;
    if want_arm && !arm && !n.contains("universal") {
        // Windows 和 macOS 能转译 x64，Linux 不能。
        if os == "linux" {
            return None;
        }
        cost += if has(&["x64", "x86_64", "amd64"]) { 20 } else { 10 };
    }
    // Win11 菜单测试版不支持静默安装，用通用版。
    cost += if n.contains("win11") { 5 } else { 0 };
    cost += if n.ends_with(".zip") { 2 } else { 0 };
    Some(cost)
}
pub fn pick<'a>(names: impl Iterator<Item = &'a str>, os: &str, arch: &str) -> Option<usize> {
    names.enumerate().filter_map(|(i, n)| Some((fits(n, os, arch)?, i))).min().map(|b| b.1)
}

/// 只从这两个地方下载，清单被改了也不会跑到别处。
fn trusted(url: &str) -> bool {
    url.starts_with("https://github.com/Wonvy/") || url.starts_with("https://dl.shibappt.com/")
}
pub fn file_name(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or("")
}

pub fn parse(body: &str, os: &str, arch: &str) -> Option<Vec<Release>> {
    releases(&body.trim_start_matches('\u{feff}').parse().ok()?, os, arch)
}
/// 仓库里 index 分支上的汇总清单：(生成时间, 各仓库的版本)。
pub fn parse_index(body: &str, os: &str, arch: &str) -> Option<(u64, std::collections::HashMap<String, Vec<Release>>)> {
    let json: J = body.parse().ok()?;
    let repos = at(&json, "repos")?.get::<std::collections::HashMap<String, J>>()?;
    Some((number(&json, "time"), repos.iter().filter_map(|(k, v)| Some((k.clone(), releases(v, os, arch)?))).collect()))
}
fn releases(json: &J, os: &str, arch: &str) -> Option<Vec<Release>> {
    let mut out: Vec<Release> = if let Some(list) = json.get::<Vec<J>>() {
        list.iter().filter_map(|r| from_github(r, os, arch)).collect()
    } else {
        at(json, "versions")?.get::<Vec<J>>()?.iter().filter_map(|r| from_feed(r, os, arch)).collect()
    };
    out.retain(|r| trusted(&r.url) && !r.version.is_empty());
    out.sort_by(|a, b| compare(&b.version, &a.version));
    out.dedup_by(|a, b| a.version == b.version);
    Some(out)
}
fn day(v: &J, key: &str) -> String {
    text(v, key).and_then(|d| d.get(..10)).unwrap_or("").into()
}
fn from_github(r: &J, os: &str, arch: &str) -> Option<Release> {
    let flag = |k| at(r, k).and_then(|v| v.get::<bool>()) == Some(&true);
    if flag("draft") {
        return None;
    }
    let assets = at(r, "assets")?.get::<Vec<J>>()?;
    let a = &assets[pick(assets.iter().map(|a| text(a, "name").unwrap_or("")), os, arch)?];
    Some(Release {
        version: text(r, "tag_name")?.trim_start_matches('v').into(),
        date: day(r, "published_at"),
        size: number(a, "size"),
        sha: sha(text(a, "digest")?)?,
        url: text(a, "browser_download_url")?.into(),
        pre: flag("prerelease"),
        notes: plain(text(r, "body").unwrap_or("")),
    })
}
fn from_feed(r: &J, os: &str, arch: &str) -> Option<Release> {
    // 自家更新源的顶层字段是 Windows x64，其他系统在 platforms 里。
    let short = if arch == "aarch64" { "arm64" } else { "x64" };
    let own = at(r, "platforms").and_then(|p| {
        [short, "universal", "x64"].iter().filter(|a| os != "linux" || **a == short).find_map(|a| at(p, &format!("{os}-{a}")))
    });
    let file = own.or((os == "windows").then_some(r))?;
    Some(Release {
        version: text(r, "version")?.into(),
        date: day(r, "publishedAt"),
        size: number(file, "size"),
        sha: sha(text(file, "sha256")?)?,
        url: text(file, "downloadUrl")?.into(),
        pre: false,
        notes: plain(text(r, "notes").unwrap_or("")),
    })
}

/// 把更新说明里的 Markdown 变成干净的文字，最多留 40 行。
fn plain(md: &str) -> String {
    let mut out: Vec<String> = vec![];
    let mut code = false;
    for l in md.lines() {
        let l = l.trim();
        if l.starts_with("```") {
            code = !code;
        }
        // 代码块、表格、网页标签、图片、分隔线都不要
        if code || l.is_empty() || l.starts_with(['|', '<', '`']) || l.starts_with("![") || l.starts_with("---") || l.contains("Full Changelog") {
            continue;
        }
        let item = ["- ", "* ", "+ "].iter().find_map(|p| l.strip_prefix(p));
        let l = item.unwrap_or(l.trim_start_matches(['#', '>']).trim());
        let mut s = String::from(if item.is_some() { "• " } else { "" });
        let mut rest = l;
        // [文字](地址) 只留文字
        while let Some((a, b)) = rest.split_once('[') {
            s += a;
            match b.split_once("](").and_then(|(t, u)| Some((t, u.split_once(')')?.1))) {
                Some((t, after)) => {
                    s += t;
                    rest = after;
                }
                None => {
                    s.push('[');
                    rest = b;
                }
            }
        }
        s += rest;
        out.push(s.replace("**", "").replace('`', "").replace('\t', " "));
        if out.len() == 40 {
            break;
        }
    }
    out.join("\n")
}

/// 默认安装的版本：最高的正式版，没有正式版就用最高的。
pub fn latest(list: &[Release]) -> Option<&Release> {
    list.iter().find(|r| !r.pre).or(list.first())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn best(names: &[&'static str], os: &str, arch: &str) -> Option<&'static str> {
        pick(names.iter().copied(), os, arch).map(|i| names[i])
    }
    #[test]
    fn versions() {
        assert!(compare("0.10.3", "0.9.2").is_gt());
        assert!(compare("1.9.0.0", "1.9").is_eq());
        assert!(compare("1.0.0.139", "1.0.0.29").is_gt());
        assert!(compare("1.0.0", "1.0.0-beta").is_gt());
    }
    #[test]
    fn files() {
        let nc = ["ShibaNC_0.2.2_aarch64.dmg", "ShibaNC_0.2.2_amd64.AppImage", "ShibaNC_0.2.2_x64-win7-setup.exe", "ShibaNC_0.2.2_x64-setup.exe", "ShibaNC_0.2.2_x64.dmg", "ShibaNC_0.2.2_x86-win7-setup.exe"];
        assert_eq!(best(&nc, "windows", "x86_64"), Some("ShibaNC_0.2.2_x64-setup.exe"));
        assert_eq!(best(&nc, "macos", "aarch64"), Some("ShibaNC_0.2.2_aarch64.dmg"));
        assert_eq!(best(&nc, "macos", "x86_64"), Some("ShibaNC_0.2.2_x64.dmg"));
        assert_eq!(best(&nc, "linux", "x86_64"), Some("ShibaNC_0.2.2_amd64.AppImage"));
        assert_eq!(best(&nc, "linux", "aarch64"), None);
        let kit = ["ShibaKit-Setup-Win11-x64.exe", "ShibaKit-Setup-x64.exe", "ShibaKit-symbols-x64.zip"];
        assert_eq!(best(&kit, "windows", "x86_64"), Some("ShibaKit-Setup-x64.exe"));
        assert_eq!(best(&kit, "macos", "aarch64"), None);
        let flip = ["shibaflip-linux-x86_64", "shibaflip-linux-x86_64.sha256", "ShibaFlip-mac.zip", "ShibaFlip-mac.zip.sha256", "shibaflip.exe", "shibaflip.exe.sha256"];
        assert_eq!(best(&flip, "linux", "x86_64"), Some("shibaflip-linux-x86_64"));
        assert_eq!(best(&flip, "macos", "aarch64"), Some("ShibaFlip-mac.zip"));
        assert_eq!(best(&flip, "windows", "aarch64"), Some("shibaflip.exe"));
        let design = ["ShibaDesign-win-arm64.exe", "ShibaDesign-win-arm64.exe.blockmap", "ShibaDesign-win-x64.exe"];
        assert_eq!(best(&design, "windows", "aarch64"), Some(design[0]));
        assert_eq!(best(&design, "windows", "x86_64"), Some(design[2]));
        let v = ["Veilora-0.3.0-windows-setup.exe", "veilora-0.3.0-windows.server"];
        assert_eq!(best(&v, "windows", "x86_64"), Some(v[0]));
    }
    #[test]
    fn notes() {
        let md = "## New\r\n\r\n- **Fast** [docs](https://x.y) and [ ] box\n![p](a.png)\n| a | b |\n```\ncode\n```\n<br>\nplain `x`";
        assert_eq!(plain(md), "New\n• Fast docs and [ ] box\nplain x");
    }
    #[test]
    fn index() {
        let h = "b".repeat(64);
        let s = format!(r#"{{"time":7,"repos":{{"Wonvy/A":[{{"tag_name":"v2","prerelease":false,"published_at":"2026-12-01T","body":null,"assets":[{{"name":"a.exe","size":1,"digest":"sha256:{h}","browser_download_url":"https://github.com/Wonvy/A/a.exe"}}]}}],"Wonvy/B":[]}}}}"#);
        let (time, map) = parse_index(&s, "windows", "x86_64").unwrap();
        assert_eq!((time, map["Wonvy/A"][0].version.as_str(), map["Wonvy/B"].len()), (7, "2", 0));
        let me = ["ShibaWow.exe", "ShibaWow-mac.zip", "shibawow-linux-x86_64", "shibawow-linux-aarch64", "SHA256SUMS.txt"];
        for (os, arch, n) in [("windows", "x86_64", 0), ("macos", "aarch64", 1), ("linux", "x86_64", 2), ("linux", "aarch64", 3)] {
            assert_eq!(best(&me, os, arch), Some(me[n]));
        }
    }
    #[test]
    fn feeds() {
        let h = "a".repeat(64);
        let gh = format!(r#"[{{"tag_name":"v1.2.0","draft":false,"prerelease":true,"published_at":"2026-12-01T00:00:00Z","assets":[{{"name":"A_x64-setup.exe","size":5,"digest":"sha256:{h}","browser_download_url":"https://github.com/Wonvy/A/a.exe"}}]}},
          {{"tag_name":"v1.10.0","draft":false,"prerelease":false,"published_at":"2026-12-02T00:00:00Z","assets":[{{"name":"A_x64-setup.exe","size":5,"digest":"sha256:{h}","browser_download_url":"https://evil.example/a.exe"}}]}},
          {{"tag_name":"v1.1.0","draft":false,"prerelease":false,"published_at":"2026-11-02T00:00:00Z","assets":[{{"name":"A_x64-setup.exe","size":5,"digest":null,"browser_download_url":"https://github.com/Wonvy/A/a.exe"}}]}}]"#);
        let r = parse(&gh, "windows", "x86_64").unwrap();
        assert_eq!(r.len(), 1); // 外站地址、没有校验值的都不要
        assert_eq!((r[0].version.as_str(), r[0].date.as_str()), ("1.2.0", "2026-12-01"));
        let own = format!("\u{feff}{{\"versions\":[{{\"version\":\"1.0\",\"downloadUrl\":\"https://dl.shibappt.com/a.exe\",\"sha256\":\"{h}\",\"publishedAt\":\"2026-12-01\"}}]}}");
        assert_eq!(parse(&own, "windows", "x86_64").unwrap().len(), 1);
        assert_eq!(parse(&own, "macos", "aarch64").unwrap().len(), 0);
        assert!(parse("<html>", "windows", "x86_64").is_none());
    }
}
