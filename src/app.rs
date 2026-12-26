//! 状态和后台任务：检查版本、下载、安装、卸载。界面只读这里的状态。
use crate::catalog::{compare, defs, file_name, latest, parse, Def, Release};
use crate::{i18n::t, net, sys};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq)]
pub enum E {
    Net,
    Limit,
    Cancel,
    Hash,
    None,
    /// 要先关闭的程序
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Busy(String),
    Fail(String),
}
impl E {
    pub fn text(&self) -> String {
        match self {
            E::Net => t("err_net").into(),
            E::Limit => t("err_limit").into(),
            E::Cancel => t("err_cancel").into(),
            E::Hash => t("err_hash").into(),
            E::None => t("err_none").into(),
            E::Busy(n) => t("err_close").replace("{}", n),
            E::Fail(w) => t("err_run").replace("{}", w),
        }
    }
}
impl From<std::io::Error> for E {
    fn from(e: std::io::Error) -> E {
        E::Fail(e.to_string())
    }
}

/// 系统里已经装好的一份。
#[derive(Clone, Debug, Default)]
pub struct Installed {
    pub version: String,
    /// 可以打开的程序；插件没有
    pub open: Option<PathBuf>,
    /// 卸载命令（Windows 注册表里的原文）
    #[cfg(windows)]
    pub remove: String,
    /// 由我们直接放置的单文件程序
    #[cfg(windows)]
    pub portable: bool,
    /// 文件自己更新过，要按校验值重新认版本
    pub sha: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Stage {
    Waiting,
    Download,
    Install,
    Remove,
}
pub struct Job {
    pub stage: Stage,
    pub done: u64,
    pub total: u64,
    pub cancel: Arc<AtomicBool>,
}
pub struct App {
    pub def: Arc<Def>,
    pub releases: Vec<Release>,
    pub loading: bool,
    pub known: bool,
    pub installed: Option<Installed>,
    pub job: Option<Job>,
    pub error: Option<E>,
}
impl App {
    pub fn update(&self) -> Option<&Release> {
        let now = self.installed.as_ref()?;
        latest(&self.releases).filter(|r| compare(&r.version, &now.version).is_gt())
    }
    /// 确认这个系统用不了的，不显示。
    pub fn visible(&self) -> bool {
        self.installed.is_some() || !self.known || !self.releases.is_empty()
    }
}
#[derive(Default)]
pub struct State {
    pub apps: Vec<App>,
    pub error: Option<E>,
}

pub fn state() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn target() -> (&'static str, &'static str) {
    (std::env::consts::OS, sys::arch())
}

// ---- 本地缓存：每行一个版本 ----

fn cache_file() -> PathBuf {
    sys::data_dir().join("cache.txt")
}
fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
fn save_cache() {
    let mut out = format!("{}\n", seconds());
    for a in &state().apps {
        if a.known {
            out += a.def.name; // 单独一行名字：查过，哪怕没有适合这个系统的版本
            out.push('\n');
        }
        for r in &a.releases {
            out += &[a.def.name, &r.version, &r.date, &r.size.to_string(), &r.sha, &r.url, if r.pre { "1" } else { "0" }].join("\t");
            out.push('\n');
        }
    }
    let _ = std::fs::create_dir_all(sys::data_dir()).and_then(|_| std::fs::write(cache_file(), out));
}
fn load_cache() -> Option<(u64, HashMap<String, Vec<Release>>)> {
    let text = std::fs::read_to_string(cache_file()).ok()?;
    let mut lines = text.lines();
    let time = lines.next()?.parse().ok()?;
    let mut map: HashMap<String, Vec<Release>> = HashMap::new();
    for l in lines {
        if !l.contains('\t') {
            map.entry(l.into()).or_default();
        } else if let [name, version, date, size, sha, url, pre] = l.split('\t').collect::<Vec<_>>()[..] {
            let r = Release { version: version.into(), date: date.into(), size: size.parse().unwrap_or(0), sha: sha.into(), url: url.into(), pre: pre == "1" };
            map.entry(name.into()).or_default().push(r);
        }
    }
    Some((time, map))
}

/// 启动：先用缓存和本机检测填满界面，再决定要不要联网。
pub fn start() {
    if stale() {
        refresh();
    }
}
/// 返回缓存是否过期。GitHub 对匿名访问每小时限 60 次，刚查过就不再查。
fn stale() -> bool {
    let list: Vec<_> = defs().into_iter().map(Arc::new).collect();
    let (time, mut cache) = load_cache().unwrap_or_default();
    state().apps = list
        .into_iter()
        .map(|def| {
            let old = cache.remove(def.name);
            App { known: old.is_some(), def, releases: old.unwrap_or_default(), loading: false, installed: None, job: None, error: None }
        })
        .collect();
    detect();
    seconds().abs_diff(time) > 600 || state().apps.iter().any(|a| !a.known)
}

pub fn detect() {
    let list: Vec<_> = state().apps.iter().map(|a| a.def.clone()).collect();
    let found = sys::detect(&list);
    let mut s = state();
    for (a, f) in s.apps.iter_mut().zip(found) {
        a.installed = f;
        name_portable(a);
    }
    drop(s);
    sys::wake();
}
/// 单文件程序会自己更新，这时按文件校验值认出它现在的版本。
fn name_portable(a: &mut App) {
    let App { installed: Some(i), releases, .. } = a else { return };
    if let Some(r) = i.sha.as_ref().and_then(|s| releases.iter().find(|r| r.sha == *s)) {
        i.version = r.version.clone();
    }
}

pub fn refresh() {
    let jobs: Vec<_> = {
        let mut s = state();
        if s.apps.iter().any(|a| a.loading) {
            return;
        }
        s.error = None;
        s.apps.iter_mut().for_each(|a| a.loading = true);
        s.apps.iter().map(|a| a.def.clone()).enumerate().collect()
    };
    sys::wake();
    let queue = Mutex::new(jobs.into_iter());
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| loop {
                let Some((i, def)) = queue.lock().unwrap().next() else { break };
                let got = fetch(&def);
                let mut s = state();
                let a = &mut s.apps[i];
                a.loading = false;
                match got {
                    Ok(list) => {
                        a.releases = list;
                        a.known = true;
                        name_portable(a);
                    }
                    Err(e) => s.error = Some(e),
                }
                drop(s);
                sys::wake();
            });
        }
    });
    save_cache();
}
fn fetch(def: &Def) -> Result<Vec<Release>, E> {
    let url = if def.source.starts_with("https:") { def.source.into() } else { format!("https://api.github.com/repos/{}/releases?per_page=20", def.source) };
    let (os, arch) = target();
    parse(&net::text(&url)?, os, arch).ok_or(E::Net)
}

// ---- 安装与卸载 ----

/// 占住一个软件；已经有任务在跑就返回 None。
fn begin(i: usize, stage: Stage) -> Option<(Arc<Def>, Option<Installed>, Arc<AtomicBool>)> {
    let mut s = state();
    let a = s.apps.get_mut(i)?;
    if a.job.is_some() {
        return None;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    a.error = None;
    a.job = Some(Job { stage, done: 0, total: 0, cancel: cancel.clone() });
    Some((a.def.clone(), a.installed.clone(), cancel))
}
fn stage(i: usize, stage: Stage) {
    if let Some(j) = &mut state().apps[i].job {
        j.stage = stage;
    }
    sys::wake();
}
fn finish(i: usize, r: Result<(), E>) -> Result<(), E> {
    let mut s = state();
    s.apps[i].job = None;
    s.apps[i].error = r.clone().err().filter(|e| *e != E::Cancel);
    drop(s);
    sys::wake();
    r
}
/// 同一时间只运行一个安装程序；下载可以同时进行。
static ONE: Mutex<()> = Mutex::new(());

pub fn install(i: usize, release: Release) -> Result<(), E> {
    let Some((def, now, cancel)) = begin(i, Stage::Download) else { return Ok(()) };
    let run = || {
        sys::ready(&def, now.as_ref())?;
        let dir = std::env::temp_dir().join(format!("ShibaWow-{}-{i}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let done = (|| {
            let file = download(i, &release, &dir, &cancel)?;
            stage(i, Stage::Waiting);
            let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            if cancel.load(Relaxed) {
                return Err(E::Cancel);
            }
            stage(i, Stage::Install);
            sys::ready(&def, now.as_ref())?;
            sys::install(&def, &file, &release, now.as_ref())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        done?;
        detect();
        if state().apps[i].installed.is_none() { Err(E::Fail("?".into())) } else { Ok(()) }
    };
    finish(i, run())
}

fn download(i: usize, r: &Release, dir: &Path, cancel: &AtomicBool) -> Result<PathBuf, E> {
    let path = dir.join(file_name(&r.url));
    let mut file = std::fs::File::create(&path)?;
    let (mut hash, mut done, mut shown) = (Sha256::new(), 0u64, 0u64);
    net::get(&r.url, &mut |part| {
        if cancel.load(Relaxed) {
            return Err(E::Cancel);
        }
        file.write_all(part)?;
        hash.update(part);
        done += part.len() as u64;
        // 每多 0.5% 才重画一次
        if done - shown > r.size / 200 {
            shown = done;
            if let Some(j) = &mut state().apps[i].job {
                (j.done, j.total) = (done, r.size);
            }
            sys::wake();
        }
        Ok(())
    })?;
    file.sync_all()?;
    if hex(&hash.finalize()) == r.sha { Ok(path) } else { Err(E::Hash) }
}
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// 打开程序。系统可能弹窗，所以不在界面线程里做。
pub fn open(i: usize) {
    std::thread::spawn(move || {
        let Some(now) = state().apps[i].installed.clone() else { return };
        let r = sys::open(&now);
        state().apps[i].error = r.err();
        sys::wake();
    });
}

pub fn uninstall(i: usize) -> Result<(), E> {
    let Some((def, now, _)) = begin(i, Stage::Waiting) else { return Ok(()) };
    let Some(now) = now else { return finish(i, Ok(())) };
    let run = || {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        stage(i, Stage::Remove);
        sys::ready(&def, Some(&now))?;
        sys::uninstall(&def, &now)?;
        // 有些卸载程序会先返回，再在后台删除。
        for _ in 0..60 {
            detect();
            if state().apps[i].installed.is_none() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(E::Cancel)
    };
    finish(i, run())
}

// ---- 我们自己放置的单文件程序（Windows 的 ShibaFlip、Linux 的 AppImage） ----

#[cfg(not(target_os = "macos"))]
pub mod portable {
    use super::*;
    const MARK: &str = ".shibawow";
    fn when(p: &Path) -> Option<SystemTime> {
        p.metadata().ok()?.modified().ok()
    }
    pub fn find(exe: &Path) -> Option<Installed> {
        let mark = exe.with_file_name(MARK);
        let version = std::fs::read_to_string(&mark).ok()?;
        let changed = when(exe)? > when(&mark)? + Duration::from_secs(2);
        let sha = changed.then(|| std::fs::read(exe).ok().map(|d| hex(&Sha256::digest(d)))).flatten();
        Some(Installed {
            version,
            open: Some(exe.into()),
            sha,
            #[cfg(windows)]
            portable: true,
            #[cfg(windows)]
            remove: String::new(),
        })
    }
    /// 先放到旁边再改名，中途失败不会弄坏旧的。
    pub fn put(file: &Path, exe: &Path, version: &str) -> Result<(), E> {
        std::fs::create_dir_all(exe.parent().unwrap())?;
        let new = exe.with_extension("new");
        std::fs::copy(file, &new)?;
        #[cfg(unix)]
        std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        std::fs::rename(&new, exe)?;
        Ok(std::fs::write(exe.with_file_name(MARK), version)?)
    }
    /// 只删我们放的文件；文件夹里有别的东西就留着。
    pub fn take(exe: &Path) -> Result<(), E> {
        std::fs::remove_file(exe)?;
        let _ = std::fs::remove_file(exe.with_file_name(MARK));
        let _ = std::fs::remove_dir(exe.parent().unwrap());
        Ok(())
    }

    #[test]
    fn put_find_take() {
        let dir = std::env::temp_dir().join(format!("shibawow-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, exe) = (dir.join("src"), dir.join("app").join("App.exe"));
        std::fs::write(&src, b"one").unwrap();
        put(&src, &exe, "1.0").unwrap();
        put(&src, &exe, "1.1").unwrap();
        let i = find(&exe).unwrap();
        assert_eq!((i.version.as_str(), i.sha.is_none()), ("1.1", true));
        // 程序自己更新了
        let f = std::fs::File::options().write(true).open(&exe).unwrap();
        f.set_modified(SystemTime::now() + Duration::from_secs(60)).unwrap();
        drop(f);
        assert_eq!(find(&exe).unwrap().sha.unwrap(), "7692c3ad3540bb803c020b3aee66cd8887123234ea0c6e7143c0add73ff431ed");
        std::fs::write(exe.with_file_name("user.txt"), b"keep").unwrap();
        take(&exe).unwrap();
        assert!(find(&exe).is_none() && exe.with_file_name("user.txt").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
