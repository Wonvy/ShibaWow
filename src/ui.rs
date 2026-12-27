//! 界面：布局、绘制和操作都在这里，各系统只负责开窗口和画矩形、文字。
use crate::app::{self, state, App, Stage, E};
use crate::i18n::{self, t};
use std::sync::atomic::Ordering::Relaxed;

/// 窗口标题；中文叫“小柴窝窝”。
pub fn title() -> &'static str {
    t("title")
}
pub const SIZE: (i32, i32) = (440, 640);
pub const MIN: (i32, i32) = (360, 400);

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}
/// 坐标都是逻辑像素，颜色是 0xRRGGBB。
pub trait Canvas {
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32);
    /// 单行，垂直居中，放不下就显示省略号。
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, x: f32, y: f32, w: f32, h: f32, s: &str, size: f32, bold: bool, color: u32, align: Align);
    fn width(&mut self, s: &str, size: f32, bold: bool) -> f32;
    /// 第 n 个软件的图标，正方形。
    fn icon(&mut self, x: f32, y: f32, size: f32, n: usize);
}
include!(concat!(env!("OUT_DIR"), "/icons.rs"));

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    Refresh,
    UpdateAll,
    Row(usize),
    Main(usize),
    Open(usize),
    Remove(usize),
    Install(usize, usize),
    /// 展开或收起某个版本的更新内容
    Notes(usize, usize),
    SelfUpdate,
    Reopen,
    QuitAfter,
    QuitNow,
    More,
    Langs,
    Lang(Option<usize>),
}
#[derive(Clone, Copy)]
pub enum Key {
    Next,
    Prev,
    Enter,
    Escape,
    Reload,
}

struct Theme {
    bg: u32,
    fg: u32,
    dim: u32,
    line: u32,
    button: u32,
    hover: u32,
    accent: u32,
    on: u32,
    bad: u32,
}
const LIGHT: Theme = Theme { bg: 0xffffff, fg: 0x1c1c1e, dim: 0x76767a, line: 0xececee, button: 0xf2f2f4, hover: 0xe6e6e9, accent: 0xbf5710, on: 0xffffff, bad: 0xc62828 };
const DARK: Theme = Theme { bg: 0x1c1c1e, fg: 0xf0f0f2, dim: 0x98989e, line: 0x2e2e31, button: 0x2c2c2f, hover: 0x3a3a3e, accent: 0xf09a56, on: 0x241204, bad: 0xff7b72 };

/// 一个可以操作的区域；label 是读屏软件念的名字。
pub struct Hit {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub what: Do,
    pub label: String,
    /// 在滚动区里
    list: bool,
}

const HEAD: f32 = 60.0;
const FOOT: f32 = 40.0;
const PAD: f32 = 22.0;
const ROW: f32 = 62.0;
const SUB: f32 = 34.0;
const LINE: f32 = 19.0;
const FEW: usize = 4;
const ICON: f32 = 36.0;

#[derive(Default)]
pub struct Ui {
    pub dark: bool,
    mouse: (f32, f32),
    hits: Vec<Hit>,
    size: (f32, f32),
    scroll: f32,
    tall: f32,
    open: Option<usize>,
    more: bool,
    langs: bool,
    /// 等待第二次点击确认卸载
    sure: Option<usize>,
    focus: Option<Do>,
    reveal: bool,
    /// 正在看哪个软件的哪个版本的更新内容，以及折好的行
    notes: Option<(usize, String)>,
    lines: Vec<String>,
    /// 任务没完成时点了关闭
    asking: bool,
}

/// 把文字折成不超过 w 宽的行，最多 max 行。
fn wrap(c: &mut dyn Canvas, text: &str, size: f32, w: f32, max: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for para in text.lines() {
        let (mut line, mut used) = (String::new(), 0.0);
        // 中日韩文字逐字断开，其他文字按空格断开
        let wide = |c: char| c as u32 >= 0x2e80;
        let mut words: Vec<String> = vec![];
        for ch in para.chars() {
            match words.last_mut() {
                Some(l) if !wide(ch) && !l.ends_with(|c: char| c == ' ' || wide(c)) => l.push(ch),
                // 标点不放到行首
                Some(l) if "，。、；：！？）」』”’…,.;:!?)".contains(ch) => l.push(ch),
                _ => words.push(ch.into()),
            }
        }
        for word in words {
            let n = c.width(&word, size, false);
            if used + n > w && !line.is_empty() {
                out.push(std::mem::take(&mut line));
                used = 0.0;
            }
            line += &word;
            used += n;
        }
        out.push(line);
        if out.len() > max {
            out.truncate(max);
            out[max - 1].push('…');
            break;
        }
    }
    out
}

fn megabytes(n: u64) -> String {
    match n {
        0 => String::new(),
        n if n < 10 << 20 => format!("{:.1} MB", n as f64 / 1048576.0),
        n => format!("{:.0} MB", n as f64 / 1048576.0),
    }
}

impl Ui {
    fn over(&self, x: f32, y: f32) -> Option<Do> {
        let inside = |h: &&Hit| {
            let shown = !h.list || (y >= HEAD && y < self.size.1 - FOOT);
            shown && x >= h.x && x < h.x + h.w && y >= h.y && y < h.y + h.h
        };
        self.hits.iter().rev().find(inside).map(|h| h.what)
    }
    fn hot(&self) -> Option<Do> {
        self.over(self.mouse.0, self.mouse.1)
    }
    /// 返回是否需要重画。
    pub fn motion(&mut self, x: f32, y: f32) -> bool {
        let old = self.hot();
        self.mouse = (x, y);
        old != self.hot()
    }
    pub fn clickable(&self) -> bool {
        self.hot().is_some()
    }
    pub fn wheel(&mut self, dy: f32) {
        self.scroll -= dy;
        self.clamp();
    }
    fn clamp(&mut self) {
        let room = (self.tall - (self.size.1 - HEAD - FOOT)).max(0.0);
        self.scroll = self.scroll.clamp(0.0, room);
    }
    pub fn click(&mut self, x: f32, y: f32) {
        self.mouse = (x, y);
        self.focus = None;
        match self.over(x, y) {
            Some(what) => self.act(what),
            None => self.sure = None,
        }
    }
    pub fn key(&mut self, key: Key) {
        match key {
            Key::Reload => self.act(Do::Refresh),
            Key::Enter => {
                if let Some(f) = self.focus {
                    self.act(f)
                }
            }
            Key::Escape => {
                if self.langs {
                    self.langs = false
                } else {
                    self.open = None
                }
                (self.sure, self.focus) = (None, None);
            }
            Key::Next | Key::Prev => {
                let n = self.hits.len();
                if n == 0 {
                    return;
                }
                let at = self.hits.iter().position(|h| Some(h.what) == self.focus);
                let to = match (at, matches!(key, Key::Next)) {
                    (None, true) => 0,
                    (None, false) => n - 1,
                    (Some(i), true) => (i + 1) % n,
                    (Some(i), false) => (i + n - 1) % n,
                };
                self.focus = Some(self.hits[to].what);
                self.reveal = true;
            }
        }
    }

    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }
    /// 读屏软件替用户按下第 n 个区域。
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn press(&mut self, n: usize) {
        if let Some(what) = self.hits.get(n).map(|h| h.what) {
            self.act(what);
        }
    }
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn focused(&self) -> Option<usize> {
        self.hits.iter().position(|h| Some(h.what) == self.focus)
    }
    /// 用户要关窗口。返回 false 表示先别关，页脚会问他；再关一次就真的关。
    pub fn close(&mut self) -> bool {
        if self.asking || !state().busy() {
            app::leaving();
            return true;
        }
        self.asking = true;
        false
    }

    fn act(&mut self, what: Do) {
        let sure = self.sure.take();
        let s = state();
        match what {
            Do::Refresh => drop(std::thread::spawn(|| {
                app::detect();
                app::refresh()
            })),
            Do::UpdateAll => {
                let list: Vec<_> = s.apps.iter().enumerate().filter_map(|(i, a)| Some((i, a.update()?.clone()))).collect();
                for (i, r) in list {
                    std::thread::spawn(move || app::install(i, r));
                }
            }
            Do::Row(i) => {
                self.open = (self.open != Some(i)).then_some(i);
                self.more = false;
                // 有新版本时，直接展示它改了什么
                self.notes = s.apps[i].update().map(|r| (i, r.version.clone()));
            }
            Do::Notes(i, n) => {
                let to = s.apps[i].releases.get(n).map(|r| (i, r.version.clone()));
                self.notes = if self.notes == to { None } else { to };
            }
            Do::SelfUpdate => drop(std::thread::spawn(app::update_self)),
            Do::QuitAfter => {
                drop(s);
                let mut s = state();
                s.quit = !s.quit;
            }
            Do::Reopen => drop(std::thread::spawn(app::reopen)),
            Do::QuitNow => {
                drop(s);
                app::leaving();
                std::process::exit(0)
            }
            Do::Main(i) => {
                let a = &s.apps[i];
                if let Some(j) = &a.job {
                    j.cancel.store(true, Relaxed);
                } else if a.again.is_some() {
                    std::thread::spawn(move || app::retry(i));
                } else if let Some(r) = a.update().cloned() {
                    std::thread::spawn(move || app::install(i, r));
                } else if a.installed.is_some() {
                    app::open(i);
                } else if let Some(r) = crate::catalog::latest(&a.releases).cloned() {
                    std::thread::spawn(move || app::install(i, r));
                }
            }
            Do::Open(i) => app::open(i),
            Do::Remove(i) if sure == Some(i) => drop(std::thread::spawn(move || app::uninstall(i))),
            Do::Remove(i) => self.sure = Some(i),
            Do::Install(i, n) => {
                if let Some(r) = s.apps[i].releases.get(n).cloned() {
                    std::thread::spawn(move || app::install(i, r));
                }
            }
            Do::More => self.more = true,
            Do::Langs => {
                self.langs = !self.langs;
                self.scroll = 0.0;
            }
            Do::Lang(l) => {
                crate::set_language(l);
                crate::sys::retitle();
                self.langs = false;
                self.scroll = 0.0;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn hit(&mut self, x: f32, y: f32, w: f32, h: f32, what: Do, list: bool, label: String) -> bool {
        self.hits.push(Hit { x, y, w, h, what, list, label });
        self.focus == Some(what)
    }
    /// 靠右对齐的按钮，返回它的左边缘。
    #[allow(clippy::too_many_arguments)]
    fn button(&mut self, c: &mut dyn Canvas, th: &Theme, hot: Option<Do>, right: f32, y: f32, s: &str, name: &str, strong: bool, what: Do) -> f32 {
        let w = (c.width(s, 12.5, true) + 26.0).max(64.0);
        let x = right - w;
        if self.hit(x, y, w, 28.0, what, true, format!("{s} {name}")) {
            c.rect(x - 2.0, y - 2.0, w + 4.0, 32.0, 9.0, th.fg);
            c.rect(x - 1.0, y - 1.0, w + 2.0, 30.0, 8.0, th.bg);
        }
        let fill = if strong { th.accent } else if hot == Some(what) { th.hover } else { th.button };
        c.rect(x, y, w, 28.0, 7.0, fill);
        c.text(x, y, w, 28.0, s, 12.5, true, if strong { th.on } else { th.fg }, Align::Center);
        x
    }
    /// 纯文字按钮，返回宽度。
    #[allow(clippy::too_many_arguments)]
    fn link(&mut self, c: &mut dyn Canvas, hot: Option<Do>, x: f32, y: f32, s: &str, name: &str, color: u32, what: Do, list: bool, right: bool) -> f32 {
        let w = c.width(s, 12.5, false);
        let x = if right { x - w } else { x };
        let focus = self.hit(x - 8.0, y, w + 16.0, 28.0, what, list, format!("{s} {name}").trim_end().into());
        c.text(x, y, w + 2.0, 28.0, s, 12.5, false, color, Align::Left);
        if hot == Some(what) || focus {
            c.rect(x, y + 23.0, w, 1.0, 0.0, color);
        }
        w
    }

    pub fn paint(&mut self, c: &mut dyn Canvas, w: f32, h: f32) {
        // 悬停按上一帧的位置算；滚动或展开后位置变了，再画一遍就准。
        self.frame(c, w, h);
        if std::mem::take(&mut self.reveal) {
            if let Some(f) = self.hits.iter().find(|f| f.list && Some(f.what) == self.focus) {
                let (top, end) = (HEAD + 6.0, h - FOOT - 6.0);
                self.scroll += if f.y < top { f.y - top } else { (f.y + f.h - end).max(0.0) };
            }
            self.clamp();
        }
        self.frame(c, w, h);
    }

    fn frame(&mut self, c: &mut dyn Canvas, w: f32, h: f32) {
        let th = if self.dark { &DARK } else { &LIGHT };
        self.size = (w, h);
        self.clamp();
        let hot = self.hot();
        self.hits.clear();
        c.rect(0.0, 0.0, w, h, 0.0, th.bg);
        let s = state();
        let top = HEAD - self.scroll;
        let end = if self.langs { self.languages(c, th, hot, w, top) } else { self.list(c, th, hot, w, h, top, &s.apps) };
        self.tall = end - top;

        // 滚动条
        let view = h - HEAD - FOOT;
        if self.tall > view {
            let bar = (view * view / self.tall).max(24.0);
            let y = HEAD + (view - bar) * self.scroll / (self.tall - view);
            c.rect(w - 6.0, y, 3.0, bar, 1.5, th.hover);
        }

        // 页眉
        c.rect(0.0, 0.0, w, HEAD, 0.0, th.bg);
        c.text(PAD, 0.0, 160.0, HEAD, title(), 18.0, true, th.fg, Align::Left);
        let loading = s.apps.iter().any(|a| a.loading);
        let y = HEAD / 2.0 - 14.0;
        let mut x = w - PAD;
        if loading {
            let n = c.width(t("loading"), 12.5, false);
            c.text(x - n, y, n + 2.0, 28.0, t("loading"), 12.5, false, th.dim, Align::Left);
            x -= n + 20.0;
        } else {
            x -= self.link(c, hot, x, y, t("refresh"), "", th.dim, Do::Refresh, false, true) + 20.0;
        }
        let updates = s.apps.iter().filter(|a| a.job.is_none() && a.update().is_some()).count();
        if updates > 0 {
            let label = format!("{} ({updates})", t("update_all"));
            self.link(c, hot, x, y, &label, "", th.accent, Do::UpdateAll, false, true);
        }

        // 页脚
        c.rect(0.0, h - FOOT, w, FOOT, 0.0, th.bg);
        c.rect(0.0, h - FOOT, w, 1.0, 0.0, th.line);
        let y = h - FOOT + 6.0;
        self.asking &= s.busy();
        if self.asking {
            let n = self.link(c, hot, w - PAD, y, t("quit_now"), "", th.bad, Do::QuitNow, false, true);
            let x = w - PAD - n - 20.0;
            let on = if s.quit { "✓ " } else { "" };
            let n = self.link(c, hot, x, y, &format!("{on}{}", t("quit_after")), "", th.accent, Do::QuitAfter, false, true);
            c.text(PAD, h - FOOT, x - n - PAD - 16.0, FOOT, t("quit_busy"), 12.5, false, th.fg, Align::Left);
            return;
        }
        let n = self.link(c, hot, PAD, y, t("name"), "", th.dim, Do::Langs, false, false);
        let x = PAD + n + 20.0;
        let error = s.me_error.as_ref().or(s.error.as_ref());
        if let Some(part) = s.me_job {
            let line = t("self_update").replace("{}", s.me.as_ref().map_or("", |r| &r.version));
            c.text(x, h - FOOT, w - x - PAD, FOOT, &format!("{line}  {:.0}%", part * 100.0), 12.5, false, th.dim, Align::Right);
        } else if let Some(e) = error {
            c.text(x, h - FOOT, w - x - PAD, FOOT, &e.text(), 12.0, false, th.bad, Align::Right);
        } else if s.busy() || s.me_quiet {
        } else if let (Some(r), Some(_)) = (&s.me, &s.me_ready) {
            self.link(c, hot, w - PAD, y, &t("self_ready").replace("{}", &r.version), "", th.accent, Do::Reopen, false, true);
        } else if let Some(r) = &s.me {
            self.link(c, hot, w - PAD, y, &t("self_update").replace("{}", &r.version), "", th.accent, Do::SelfUpdate, false, true);
        }
    }

    fn languages(&mut self, c: &mut dyn Canvas, th: &Theme, hot: Option<Do>, w: f32, mut y: f32) -> f32 {
        let auto = crate::saved_language().is_none();
        for i in 0..=i18n::LANGS.len() {
            let (label, what, on) = match i.checked_sub(1) {
                None => (t("auto"), Do::Lang(None), auto),
                Some(i) => (i18n::find(i, "name").unwrap_or(""), Do::Lang(Some(i)), !auto && i18n::now() == i),
            };
            if self.hit(10.0, y, w - 20.0, 40.0, what, true, label.into()) || hot == Some(what) {
                c.rect(10.0, y, w - 20.0, 40.0, 8.0, th.button);
            }
            c.text(PAD, y, w - PAD * 2.0, 40.0, label, 14.0, on, if on { th.accent } else { th.fg }, Align::Left);
            y += 40.0;
        }
        y + 10.0
    }

    #[allow(clippy::too_many_arguments)]
    fn list(&mut self, c: &mut dyn Canvas, th: &Theme, hot: Option<Do>, w: f32, h: f32, mut y: f32, apps: &[App]) -> f32 {
        // 要先知道更新内容有几行，才能排版
        let notes = self.notes.as_ref().filter(|n| self.open == Some(n.0));
        let text = notes.and_then(|(i, v)| apps[*i].releases.iter().find(|r| r.version == *v)).map(|r| r.notes.as_str());
        self.lines = text.map(|t| wrap(c, t, 12.0, w - PAD * 2.0 - 8.0, 12)).unwrap_or_default();
        for have in [true, false] {
            let part: Vec<_> = apps.iter().enumerate().filter(|(_, a)| a.visible() && a.installed.is_some() == have).collect();
            if part.is_empty() {
                continue;
            }
            c.text(PAD, y, w, 26.0, t(if have { "installed" } else { "available" }), 12.0, false, th.dim, Align::Left);
            y += 28.0;
            for (i, a) in part {
                let tall = ROW + if self.open == Some(i) { self.detail(a) } else { 0.0 };
                // 看不见的行只登记位置，不画。
                if y + tall < HEAD - 80.0 || y > h {
                    self.hit(0.0, y, w, ROW, Do::Row(i), true, a.def.name.into());
                } else {
                    self.row(c, th, hot, w, y, i, a);
                }
                y += tall;
            }
            y += 14.0;
        }
        y
    }
    fn shown(&self, a: &App) -> usize {
        a.releases.len().min(if self.more { usize::MAX } else { FEW })
    }
    fn reading(&self, v: &str) -> bool {
        self.notes.as_ref().is_some_and(|n| n.1 == v) && !self.lines.is_empty()
    }
    fn detail(&self, a: &App) -> f32 {
        let n = self.shown(a);
        let notes = if a.releases.iter().take(n).any(|r| self.reading(&r.version)) { self.lines.len() as f32 * LINE + 12.0 } else { 0.0 };
        n as f32 * SUB + if n < a.releases.len() || a.installed.is_some() { SUB } else { 0.0 } + 10.0 + notes
    }

    #[allow(clippy::too_many_arguments)]
    fn row(&mut self, c: &mut dyn Canvas, th: &Theme, hot: Option<Do>, w: f32, y: f32, i: usize, a: &App) {
        let open = self.open == Some(i);
        let update = a.update();
        let version = a.installed.as_ref().map(|n| update.map_or(n.version.clone(), |u| format!("{} → {}", n.version, u.version)));
        let wait = a.job.as_ref().and_then(|j| j.wait.as_ref());
        let (line, color) = match (&a.error, wait) {
            (Some(e), _) => (e.text(), th.bad),
            (_, Some(n)) => (t("err_close").replace("{}", n), th.accent),
            _ if a.job.as_ref().is_some_and(|j| j.broken) => (t("reconnect").into(), th.accent),
            _ => (t(a.def.name).to_string(), th.dim),
        };
        let label = [Some(a.def.name), version.as_deref(), Some(&line)].into_iter().flatten().collect::<Vec<_>>().join(", ");
        let focus = self.hit(0.0, y, w, ROW, Do::Row(i), true, label);
        if open {
            c.rect(10.0, y, w - 20.0, ROW + self.detail(a) - 2.0, 10.0, if self.dark { 0x232326 } else { 0xf9f9fa });
        } else if focus || hot == Some(Do::Row(i)) {
            c.rect(10.0, y, w - 20.0, ROW - 2.0, 10.0, if self.dark { 0x232326 } else { 0xf9f9fa });
        }
        if focus {
            c.rect(10.0, y + 16.0, 3.0, ROW - 34.0, 1.5, th.accent);
        }

        // 右侧按钮
        let name = a.def.name;
        let right = w - PAD;
        let by = y + (ROW - 2.0) / 2.0 - 14.0;
        let mut edge = right;
        let mut note = None;
        if let Some(j) = &a.job {
            match j.stage {
                Stage::Download | Stage::Waiting => {
                    let part = if j.total > 0 { (j.done as f32 / j.total as f32).min(1.0) } else { 0.0 };
                    let what = Do::Main(i);
                    let label = if hot == Some(what) || j.wait.is_some() { t("cancel").into() } else { format!("{:.0}%", part * 100.0) };
                    let label = if j.stage == Stage::Waiting && j.wait.is_none() && hot != Some(what) { "…".into() } else { label };
                    edge = self.button(c, th, hot, right, by, &label, name, false, what);
                    c.rect(PAD, y + ROW - 7.0, w - PAD * 2.0, 2.0, 1.0, th.line);
                    c.rect(PAD, y + ROW - 7.0, (w - PAD * 2.0) * part, 2.0, 1.0, th.accent);
                }
                _ => note = Some(t(if j.stage == Stage::Install { "installing" } else { "removing" })),
            }
        } else if a.again.is_some() {
            edge = self.button(c, th, hot, right, by, t("retry"), name, false, Do::Main(i));
        } else if update.is_some() {
            edge = self.button(c, th, hot, right, by, t("update"), name, true, Do::Main(i));
        } else if let Some(n) = &a.installed {
            if n.open.is_some() {
                edge = self.button(c, th, hot, right, by, t("open"), name, false, Do::Main(i));
            }
        } else if !a.releases.is_empty() {
            edge = self.button(c, th, hot, right, by, t("install"), name, false, Do::Main(i));
        } else if a.loading {
            note = Some("…");
        }
        if let Some(n) = note {
            let nw = c.width(n, 12.5, false);
            c.text(right - nw - 2.0, by, nw + 4.0, 28.0, n, 12.5, false, th.dim, Align::Right);
            edge = right - nw;
        }

        // 名称、版本、说明
        c.icon(PAD, y + (ROW - 2.0 - ICON) / 2.0, ICON, i);
        let left = PAD + ICON + 12.0;
        let room = edge - left - 12.0;
        let name = c.width(a.def.name, 14.5, true).min(room);
        c.text(left, y + 9.0, name + 2.0, 22.0, a.def.name, 14.5, true, th.fg, Align::Left);
        if let Some(v) = version {
            c.text(left + name + 8.0, y + 10.0, room - name - 8.0, 22.0, &v, 12.0, false, th.dim, Align::Left);
        }
        c.text(left, y + 30.0, room, 20.0, &line, 12.5, false, color, Align::Left);

        if open {
            self.versions(c, th, hot, w, y + ROW, i, a);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn versions(&mut self, c: &mut dyn Canvas, th: &Theme, hot: Option<Do>, w: f32, mut y: f32, i: usize, a: &App) {
        let idle = a.job.is_none();
        let now = a.installed.as_ref().map(|n| n.version.as_str());
        let name = a.def.name;
        for (n, r) in a.releases.iter().take(self.shown(a)).enumerate() {
            c.rect(PAD, y, w - PAD * 2.0, 1.0, 0.0, th.line);
            let what = Do::Notes(i, n);
            if !r.notes.is_empty() && (self.hit(PAD, y, w - PAD * 2.0, SUB, what, true, format!("{name} {} {}", r.version, r.date)) || hot == Some(what)) {
                c.rect(PAD - 6.0, y + 3.0, w - PAD * 2.0 + 12.0, SUB - 5.0, 6.0, th.button);
            }
            c.text(PAD, y, 92.0, SUB, &r.version, 13.0, false, th.fg, Align::Left);
            c.text(PAD + 96.0, y, 84.0, SUB, &r.date, 12.0, false, th.dim, Align::Left);
            c.text(PAD + 184.0, y, 66.0, SUB, &megabytes(r.size), 12.0, false, th.dim, Align::Left);
            if now.is_some_and(|v| crate::catalog::compare(v, &r.version).is_eq()) {
                c.text(w - PAD - 130.0, y, 130.0, SUB, t("installed"), 12.5, false, th.dim, Align::Right);
            } else if idle {
                self.link(c, hot, w - PAD, y + 3.0, t("install"), &format!("{name} {}", r.version), th.accent, Do::Install(i, n), true, true);
            }
            y += SUB;
            if self.reading(&r.version) {
                for l in &self.lines {
                    c.text(PAD, y, w - PAD * 2.0, LINE, l, 12.0, false, th.dim, Align::Left);
                    y += LINE;
                }
                y += 12.0;
            }
        }
        c.rect(PAD, y, w - PAD * 2.0, 1.0, 0.0, th.line);
        let y = y + 4.0;
        if self.shown(a) < a.releases.len() {
            self.link(c, hot, PAD, y, t("versions"), name, th.dim, Do::More, true, false);
        }
        if let (Some(n), true) = (&a.installed, idle) {
            let sure = self.sure == Some(i);
            let x = w - PAD;
            let used = self.link(c, hot, x, y, t(if sure { "confirm" } else { "uninstall" }), name, if sure { th.bad } else { th.dim }, Do::Remove(i), true, true);
            if n.open.is_some() && a.update().is_some() {
                self.link(c, hot, x - used - 22.0, y, t("open"), name, th.dim, Do::Open(i), true, true);
            }
        }
    }
}

/// 给没有图形界面时用的一行说明。
pub fn describe(a: &App) -> String {
    let v = a.installed.as_ref().map_or("-", |n| n.version.as_str());
    let l = crate::catalog::latest(&a.releases).map_or("-", |r| r.version.as_str());
    let e = a.error.as_ref().map(E::text).unwrap_or_default();
    format!("{:<16} {:<12} {:<12} {}", a.def.name, v, l, e).trim_end().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 每个字都是 10 宽。
    struct Fake;
    impl Canvas for Fake {
        fn rect(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: u32) {}
        fn text(&mut self, _: f32, _: f32, _: f32, _: f32, _: &str, _: f32, _: bool, _: u32, _: Align) {}
        fn width(&mut self, s: &str, _: f32, _: bool) -> f32 {
            s.chars().count() as f32 * 10.0
        }
        fn icon(&mut self, _: f32, _: f32, _: f32, _: usize) {}
    }
    #[test]
    fn wrapping() {
        let w = |t: &str, n| wrap(&mut Fake, t, 12.0, 60.0, n);
        assert_eq!(w("ab cd efg\nx", 9), ["ab cd ", "efg", "x"]);
        assert_eq!(w("一二三四五六，七", 9), ["一二三四五", "六，七"]);
        assert_eq!(w("a\nb\nc", 2), ["a", "b…"]);
        assert_eq!(w("abcdefghij", 9), ["abcdefghij"]);
    }
}
