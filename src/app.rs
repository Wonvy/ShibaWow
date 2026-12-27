//! 状态和后台任务：检查版本、下载、安装、卸载。界面只读这里的状态。
use crate::catalog::{compare, defs, file_name, latest, parse, Def, Release};
use crate::{i18n::t, net, sys};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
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
    Disk,
    Access,
    /// 另一个安装程序占着
    #[cfg_attr(not(windows), allow(dead_code))]
    Other,
    /// 不能续传，要从头下载；不会显示给用户
    Restart,
    /// 要先关闭的程序
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Busy(String),
    Fail(String),
}
impl E {
    pub fn text(&self) -> String {
        match self {
            E::Net | E::Restart => t("err_net").into(),
            E::Disk => t("err_disk").into(),
            E::Access => t("err_access").into(),
            E::Other => t("err_other").into(),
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
        match e.kind() {
            std::io::ErrorKind::StorageFull => E::Disk,
            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem => E::Access,
            _ => E::Fail(e.to_string()),
        }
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
    /// 正在等用户关闭的程序
    pub wait: Option<String>,
    /// 断线了，正在重试
    pub broken: bool,
}
/// 失败之后，重试该做什么。
#[derive(Clone)]
pub enum Again {
    Install(Release),
    Remove,
}
pub struct App {
    pub def: Arc<Def>,
    pub releases: Vec<Release>,
    pub loading: bool,
    pub known: bool,
    pub installed: Option<Installed>,
    pub job: Option<Job>,
    pub error: Option<E>,
    pub again: Option<Again>,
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
    /// ShibaWowo 自己的新版本
    pub me: Option<Release>,
    /// 自己更新的进度 0–1
    pub me_job: Option<f32>,
    pub me_error: Option<E>,
    /// 正在后台悄悄更新自己
    pub me_quiet: bool,
    /// 已经换成新版，重新打开就生效；值是要打开的程序
    pub me_ready: Option<PathBuf>,
    /// 任务全部完成后退出
    pub quit: bool,
}
impl State {
    pub fn busy(&self) -> bool {
        self.me_job.is_some() || self.apps.iter().any(|a| a.job.is_some())
    }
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
            out += &[a.def.name, &r.version, &r.date, &r.size.to_string(), &r.sha, &r.url, if r.pre { "1" } else { "0" }, &r.notes.replace('\\', "\\\\").replace('\n', "\\n")].join("\t");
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
        } else if let [name, version, date, size, sha, url, pre, notes] = l.split('\t').collect::<Vec<_>>()[..] {
            let r = Release { version: version.into(), date: date.into(), size: size.parse().unwrap_or(0), sha: sha.into(), url: url.into(), pre: pre == "1", notes: unescape(notes) };
            map.entry(name.into()).or_default().push(r);
        }
    }
    Some((time, map))
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match (c, c == '\\') {
            (_, true) => out.push(if it.next() == Some('n') { '\n' } else { '\\' }),
            (c, _) => out.push(c),
        }
    }
    out
}

/// 启动：先用缓存和本机检测填满界面，再决定要不要联网。
pub fn start() {
    sweep();
    if stale() {
        refresh();
    }
}
/// 清掉一周前没下完的文件。
fn sweep() {
    for f in std::fs::read_dir(downloads()).into_iter().flatten().flatten() {
        let old = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > 7 * 86400);
        if old {
            let _ = std::fs::remove_dir_all(f.path());
        }
    }
}
/// 返回缓存是否过期；刚查过就不再查。
fn stale() -> bool {
    let list: Vec<_> = defs().into_iter().map(Arc::new).collect();
    let (time, mut cache) = load_cache().unwrap_or_default();
    state().apps = list
        .into_iter()
        .map(|def| {
            let old = cache.remove(def.name);
            App { known: old.is_some(), def, releases: old.unwrap_or_default(), loading: false, installed: None, job: None, error: None, again: None }
        })
        .collect();
    detect();
    seconds().abs_diff(time) > 300 || state().apps.iter().any(|a| !a.known)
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

/// GitHub 上的软件都从这一份汇总里读（Actions 每半小时更新）；读不到或太旧，才逐个去问 GitHub。
const INDEX: &str = "https://raw.githubusercontent.com/Wonvy/ShibaWowo/index/index.json";
pub const SELF: &str = "Wonvy/ShibaWowo";
/// 编译时可以另外指定，用来测试更新自己。
pub const VERSION: &str = match option_env!("SHIBAWOW_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

pub fn refresh() {
    let (feeds, repos): (Vec<_>, Vec<_>) = {
        let mut s = state();
        if s.apps.iter().any(|a| a.loading) {
            return;
        }
        s.error = None;
        s.apps.iter_mut().for_each(|a| a.loading = true);
        s.apps.iter().map(|a| a.def.source).enumerate().partition(|d| d.1.starts_with("https:"))
    };
    sys::wake();
    std::thread::scope(|scope| {
        for (i, url) in feeds {
            scope.spawn(move || loaded(i, fetch(url)));
        }
        scope.spawn(move || {
            let mut index = index().unwrap_or_default();
            let mine = index.remove(SELF);
            let mut left = vec![];
            for (i, repo) in repos {
                match index.remove(repo) {
                    Some(list) => loaded(i, Ok(list)),
                    None => left.push((i, repo)),
                }
            }
            let queue = Mutex::new(left.into_iter());
            std::thread::scope(|scope| {
                for _ in 0..6 {
                    scope.spawn(|| loop {
                        let Some((i, repo)) = queue.lock().unwrap().next() else { break };
                        loaded(i, fetch(&api(repo)));
                    });
                }
            });
            // 自己的更新查不到就算了，不打扰用户
            let list = mine.or_else(|| fetch(&api(SELF)).ok()).unwrap_or_default();
            state().me = latest(&list).filter(|r| compare(&r.version, VERSION).is_gt()).cloned();
            sys::wake();
        });
    });
    save_cache();
    // 只更新自己；列表里的软件由用户决定什么时候更新
    if PATIENT.load(Relaxed) && !cfg!(debug_assertions) {
        update_quietly();
    }
}
fn index() -> Option<HashMap<String, Vec<Release>>> {
    let (os, arch) = target();
    let (time, map) = crate::catalog::parse_index(&net::text(INDEX).ok()?, os, arch)?;
    (seconds().saturating_sub(time) < 3 * 86400).then_some(map)
}
fn api(repo: &str) -> String {
    format!("https://api.github.com/repos/{repo}/releases?per_page=20")
}
fn fetch(url: &str) -> Result<Vec<Release>, E> {
    let (os, arch) = target();
    parse(&net::text(url)?, os, arch).ok_or(E::Net)
}
fn loaded(i: usize, got: Result<Vec<Release>, E>) {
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
}

// ---- 安装与卸载 ----

/// 占住一个软件；已经有任务在跑就返回 None。
fn begin(i: usize, stage: Stage) -> Option<(Arc<Def>, Option<Installed>, Arc<AtomicBool>)> {
    let mut s = state();
    // 更新自己之后会重新打开，不能在这时开始别的任务
    let me = s.me_job.is_some();
    let a = s.apps.get_mut(i)?;
    if me || a.job.is_some() {
        return None;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    a.error = None;
    a.again = None;
    a.job = Some(Job { stage, done: 0, total: 0, cancel: cancel.clone(), wait: None, broken: false });
    Some((a.def.clone(), a.installed.clone(), cancel))
}
fn job(i: usize, change: impl FnOnce(&mut Job)) {
    if let Some(j) = &mut state().apps[i].job {
        change(j);
    }
    sys::wake();
}
fn finish(i: usize, r: Result<(), E>, again: Again) -> Result<(), E> {
    let mut s = state();
    let a = &mut s.apps[i];
    a.job = None;
    a.error = r.clone().err().filter(|e| *e != E::Cancel);
    a.again = a.error.is_some().then_some(again);
    let failed = a.error.is_some();
    drop(s);
    settle(failed);
    r
}
/// 用户选了“完成后退出”：全部成功就退出，有失败就留下来给他看。
fn settle(failed: bool) {
    let mut s = state();
    if failed {
        s.quit = false;
    }
    let leave = s.quit && !s.busy();
    drop(s);
    if leave {
        leaving();
        std::process::exit(0);
    }
    sys::wake();
}
/// 有窗口时会等用户关闭正在运行的软件；命令行直接报告。
pub static PATIENT: AtomicBool = AtomicBool::new(false);
/// 同一时间只运行一个安装程序；下载可以同时进行。
static ONE: Mutex<()> = Mutex::new(());

/// 等软件关闭、轮到自己，再执行 work。等待时可以取消。
fn when_ready(i: usize, def: &Def, now: Option<&Installed>, cancel: &AtomicBool, stage: Stage, work: impl FnOnce() -> Result<(), E>) -> Result<(), E> {
    loop {
        if cancel.load(Relaxed) {
            return Err(E::Cancel);
        }
        match sys::ready(def, now) {
            Err(E::Busy(name)) if PATIENT.load(Relaxed) => {
                job(i, |j| (j.stage, j.wait) = (Stage::Waiting, Some(name)));
                std::thread::sleep(Duration::from_millis(800));
                continue;
            }
            r => r?,
        }
        job(i, |j| (j.stage, j.wait) = (Stage::Waiting, None));
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        // 排队期间可能又被打开或取消了
        if cancel.load(Relaxed) || sys::ready(def, now).is_err() {
            continue;
        }
        job(i, |j| j.stage = stage);
        return work();
    }
}

pub fn install(i: usize, release: Release) -> Result<(), E> {
    let Some((def, now, cancel)) = begin(i, Stage::Download) else { return Ok(()) };
    let run = || {
        if !PATIENT.load(Relaxed) {
            sys::ready(&def, now.as_ref())?;
        }
        // 软件开着也先下载，下完再等它关闭
        let file = download(&release, &cancel, |done, broken| job(i, |j| (j.done, j.total, j.broken) = (done, release.size, broken)))?;
        when_ready(i, &def, now.as_ref(), &cancel, Stage::Install, || sys::install(&def, &file, &release, now.as_ref()))?;
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
        detect();
        if state().apps[i].installed.is_none() { Err(E::Fail("?".into())) } else { Ok(()) }
    };
    let r = run();
    finish(i, r, Again::Install(release))
}

fn downloads() -> PathBuf {
    sys::data_dir().join("downloads")
}
/// 下载并核对。断线会自动重连，从断的地方接着下；取消或退出后，下次也能接上。
fn download(r: &Release, cancel: &AtomicBool, mut progress: impl FnMut(u64, bool)) -> Result<PathBuf, E> {
    let dir = downloads().join(r.sha.get(..16).unwrap_or("x"));
    std::fs::create_dir_all(&dir)?;
    let (part, path) = (dir.join("part"), dir.join(file_name(&r.url)));
    let (mut tries, mut restarted) = (0, false);
    loop {
        let mut file = std::fs::File::options().create(true).append(true).read(true).open(&part)?;
        // 已经下好的部分重新算一遍校验值
        let (mut hash, mut done, mut buf) = (Sha256::new(), 0u64, vec![0; 1 << 16]);
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            done += n as u64;
        }
        let (start, mut shown) = (done, done);
        progress(done, false);
        let got = if done > 0 && done == r.size {
            Ok(())
        } else {
            net::get(&r.url, done, &mut |data| {
                if cancel.load(Relaxed) {
                    return Err(E::Cancel);
                }
                file.write_all(data)?;
                hash.update(data);
                done += data.len() as u64;
                // 每多 0.5% 才重画一次
                if done - shown > r.size / 200 {
                    shown = done;
                    progress(done, false);
                }
                Ok(())
            })
        };
        match got {
            Ok(()) if hex(&hash.finalize()) == r.sha => {
                file.sync_all()?;
                drop(file);
                std::fs::rename(&part, &path)?;
                return Ok(path);
            }
            // 续传接出来的文件不对，或服务器不支持续传：从头再来一次
            Ok(()) | Err(E::Restart) => {
                drop(file);
                std::fs::remove_file(&part)?;
                if start == 0 || restarted {
                    return Err(E::Hash);
                }
                restarted = true;
            }
            Err(E::Net) => {
                // 有进展就重新计数，连续 5 次没进展才放弃
                tries = if done > start { 1 } else { tries + 1 };
                if tries >= 5 {
                    return Err(E::Net);
                }
                progress(done, true);
                for _ in 0..tries * 10 {
                    if cancel.load(Relaxed) {
                        return Err(E::Cancel);
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
            Err(e) => return Err(e),
        }
    }
}

/// 换文件时不能退出，否则可能只换了一半。
static SWAP: Mutex<()> = Mutex::new(());
fn swap(file: &std::path::Path) -> Result<PathBuf, E> {
    let _one = SWAP.lock().unwrap();
    let me = sys::replace_self(file)?;
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
    Ok(me)
}
/// 退出前调用：等正在换的文件换完，之后也不再开始换。
pub fn leaving() {
    static ONCE: AtomicBool = AtomicBool::new(false);
    if !ONCE.swap(true, Relaxed) {
        std::mem::forget(SWAP.lock().unwrap());
    }
}
/// 后台更新自己：不打断正在用的窗口，下次打开就是新版。
/// 失败了不出声，页脚仍有手动更新的入口，点了会说明原因。
fn update_quietly() {
    let r = {
        let mut s = state();
        let Some(r) = s.me.clone().filter(|_| !s.me_quiet && s.me_ready.is_none() && s.me_job.is_none()) else { return };
        s.me_quiet = true;
        r
    };
    sys::wake();
    let done = download(&r, &AtomicBool::new(false), |_, _| {}).and_then(|file| swap(&file));
    let mut s = state();
    s.me_quiet = false;
    s.me_ready = done.ok();
    drop(s);
    sys::wake();
}
/// 重新打开，用上已经换好的新版。
pub fn reopen() {
    let Some(me) = state().me_ready.clone() else { return };
    match sys::relaunch(&me) {
        Ok(()) => std::process::exit(0),
        Err(e) => state().me_error = Some(e),
    }
    sys::wake();
}

/// 更新 ShibaWowo 自己，成功后重新打开。
pub fn update_self() -> Result<(), E> {
    let r = {
        let mut s = state();
        let Some(r) = s.me.clone().filter(|_| !s.busy() && !s.me_quiet && s.me_ready.is_none()) else { return Ok(()) };
        (s.me_job, s.me_error) = (Some(0.0), None);
        r
    };
    sys::wake();
    let never = AtomicBool::new(false);
    let done = download(&r, &never, |n, _| {
        state().me_job = Some(n as f32 / r.size.max(1) as f32);
        sys::wake();
    })
    .and_then(|file| sys::relaunch(&swap(&file)?));
    if done.is_ok() {
        std::process::exit(0);
    }
    let mut s = state();
    (s.me_job, s.me_error) = (None, done.clone().err());
    drop(s);
    settle(true);
    done
}
/// 失败的操作再来一次。
pub fn retry(i: usize) {
    let again = state().apps[i].again.clone();
    match again {
        Some(Again::Install(r)) => drop(install(i, r)),
        Some(Again::Remove) => drop(uninstall(i)),
        None => {}
    }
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
    let Some((def, now, cancel)) = begin(i, Stage::Waiting) else { return Ok(()) };
    let Some(now) = now else { return finish(i, Ok(()), Again::Remove) };
    let run = || {
        when_ready(i, &def, Some(&now), &cancel, Stage::Remove, || sys::uninstall(&def, &now))?;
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
    let r = run();
    finish(i, r, Again::Remove)
}

// ---- 我们自己放置的单文件程序（Windows 的 ShibaFlip、Linux 的 AppImage） ----

#[cfg(not(target_os = "macos"))]
pub mod portable {
    use super::*;
    use std::path::Path;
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
        std::fs::copy(file, &new).inspect_err(|_| drop(std::fs::remove_file(&new)))?;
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
        let dir = std::env::temp_dir().join(format!("shibawowo-test-{}", std::process::id()));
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

#[cfg(test)]
mod tests {
    #[test]
    fn notes_survive_the_cache() {
        let s = "a\\nb\nc\\";
        assert_eq!(super::unescape(&s.replace('\\', "\\\\").replace('\n', "\\n")), s);
    }
}
