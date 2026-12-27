//! Windows：注册表检测、运行安装程序，以及 Win32 窗口。
use crate::app::{portable, Installed, E};
use crate::catalog::{compare, Def, Release};
use crate::ui::{self, Align, Canvas, Key, Ui};
use std::cell::RefCell;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::prelude::v1::Ok; // GDI+ 里也有个叫 Ok 的常量
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering::Relaxed};
use std::sync::Arc;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Globalization::*;
use windows_sys::Win32::Graphics::{Dwm::*, Gdi::*, GdiPlus::*};
use windows_sys::Win32::System::{Com::*, Console::*, Diagnostics::ToolHelp::*, LibraryLoader::*, Registry::*, SystemInformation::*, Threading::*};
use windows_sys::Win32::UI::Accessibility::NotifyWinEvent;
use windows_sys::Win32::UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn narrow(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
}

// ---- 系统信息 ----

/// 真正的处理器类型：x64 版程序在 ARM 电脑上转译运行时也能认出来。
pub fn arch() -> &'static str {
    let (mut a, mut b) = (0, 0);
    unsafe { IsWow64Process2(GetCurrentProcess(), &mut a, &mut b) };
    if b == IMAGE_FILE_MACHINE_ARM64 { "aarch64" } else { "x86_64" }
}
fn local() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}
/// 目录沿用改名前的名字，老用户的设置和已装的软件才接得上。
pub fn data_dir() -> PathBuf {
    std::env::var_os("SHIBAWOW_DATA").map(PathBuf::from).unwrap_or_else(|| local().join("ShibaWow"))
}
pub fn languages() -> Vec<String> {
    let (mut n, mut len, mut buf) = (0, 512u32, [0u16; 512]);
    let ok = unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut n, buf.as_mut_ptr(), &mut len) };
    if ok == 0 { vec![] } else { String::from_utf16_lossy(&buf[..len as usize]).split('\0').map(String::from).collect() }
}
/// 从终端运行时，把输出接到那个终端。
pub fn console() {
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

// ---- 检测 ----

struct RegKey(HKEY);
impl Drop for RegKey {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}
impl RegKey {
    fn open(root: HKEY, path: &str, view: u32) -> Option<RegKey> {
        let mut k = null_mut();
        let e = unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ | view, &mut k) };
        (e == 0).then_some(RegKey(k))
    }
    fn children(&self) -> Vec<String> {
        let mut out = vec![];
        loop {
            let (mut name, mut len) = ([0u16; 256], 256);
            if unsafe { RegEnumKeyExW(self.0, out.len() as u32, name.as_mut_ptr(), &mut len, null(), null_mut(), null_mut(), null_mut()) } != 0 {
                return out;
            }
            out.push(narrow(&name));
        }
    }
    fn get(&self, sub: &str, name: &str) -> Option<String> {
        let (sub, name) = (wide(sub), wide(name));
        let mut len = 0u32;
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
        unsafe {
            if RegGetValueW(self.0, sub.as_ptr(), name.as_ptr(), flags, null_mut(), null_mut(), &mut len) != 0 {
                return None;
            }
            let mut buf = vec![0u16; len as usize / 2 + 1];
            len = buf.len() as u32 * 2;
            (RegGetValueW(self.0, sub.as_ptr(), name.as_ptr(), flags, null_mut(), buf.as_mut_ptr() as _, &mut len) == 0).then(|| narrow(&buf))
        }
    }
}

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

fn portable_path(def: &Def) -> PathBuf {
    local().join("Programs").join(def.name).join(format!("{}.exe", def.name))
}
/// “ShibaCAD”“ShibaCAD 版本 1.9”“ShibaKit 系统工具”都算，“ShibaPPTX”不会被当成“ShibaPPT”。
fn same(display: &str, name: &str) -> bool {
    let (d, n) = (display.to_lowercase(), name.to_lowercase());
    d.strip_prefix(&n).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}
fn unquote(s: &str) -> &str {
    s.trim().trim_matches('"')
}
fn is_exe(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) && p.is_file()
}

pub fn detect(defs: &[Arc<Def>]) -> Vec<Option<Installed>> {
    let mut out: Vec<Option<Installed>> = defs.iter().map(|d| if d.kind == "portable" { portable::find(&portable_path(d)) } else { None }).collect();
    let places = [(HKEY_CURRENT_USER, 0), (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY), (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY)];
    for (root, view) in places {
        let Some(list) = RegKey::open(root, UNINSTALL, view) else { continue };
        for key in list.children() {
            let Some(display) = list.get(&key, "DisplayName") else { continue };
            let Some(i) = defs.iter().position(|d| d.aliases.iter().any(|a| same(&display, a))) else { continue };
            let Some(remove) = list.get(&key, "UninstallString") else { continue };
            // 安装文件已经被手动删掉的残留记录不算
            if !remove.to_lowercase().contains("msiexec") && !Path::new(&split(&remove).0).is_file() {
                continue;
            }
            let version = list.get(&key, "DisplayVersion").unwrap_or_default();
            if out[i].as_ref().is_some_and(|o| compare(&o.version, &version).is_ge()) {
                continue;
            }
            let dir = list.get(&key, "InstallLocation").map(|d| PathBuf::from(unquote(&d)));
            let icon = list.get(&key, "DisplayIcon").map(|s| {
                let s = s.trim();
                // 可能写成 "C:\x.exe",0
                PathBuf::from(unquote(s.rsplit_once(',').filter(|p| p.1.trim().parse::<i32>().is_ok()).map_or(s, |p| p.0)))
            });
            let main = list.get(&key, "MainBinaryName").and_then(|m| Some(dir.as_ref()?.join(m)));
            let guess = dir.as_ref().map(|d| d.join(format!("{}.exe", defs[i].name)));
            let own = |p: &PathBuf| is_exe(p) && !p.file_name().unwrap().to_string_lossy().to_lowercase().starts_with("unins");
            let open = [main, icon, guess].into_iter().flatten().find(own).filter(|_| defs[i].host.is_none());
            out[i] = Some(Installed { version, open, remove, ..Default::default() });
        }
    }
    out
}

fn running(exe: &str) -> bool {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut p: PROCESSENTRY32W = std::mem::zeroed();
        p.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let (mut found, mut more) = (false, Process32FirstW(snap, &mut p));
        while more != 0 && !found {
            found = narrow(&p.szExeFile).eq_ignore_ascii_case(exe);
            more = Process32NextW(snap, &mut p);
        }
        CloseHandle(snap);
        found
    }
}

/// 安装程序在静默模式下会直接结束正在运行的程序，可能丢掉没保存的内容，所以先请用户关闭。
pub fn ready(def: &Def, now: Option<&Installed>) -> Result<(), E> {
    if let Some((exe, name)) = def.host {
        return if running(exe) { Err(E::Busy(name.into())) } else { Ok(()) };
    }
    // ShibaKit 常驻后台，它的安装程序自己会处理。
    let exe = now.and_then(|n| n.open.as_ref()).and_then(|p| p.file_name()).map(|n| n.to_string_lossy());
    match exe {
        Some(e) if def.kind != "kit" && running(&e) => Err(E::Busy(def.name.into())),
        _ => Ok(()),
    }
}

// ---- 安装、卸载、打开 ----

/// 需要管理员权限的，系统会自己弹出授权窗口。
fn execute(file: &str, args: &str) -> Result<(), E> {
    let (file, args) = (wide(file), wide(args));
    unsafe {
        let mut i: SHELLEXECUTEINFOW = std::mem::zeroed();
        i.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        i.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
        i.lpFile = file.as_ptr();
        i.lpParameters = args.as_ptr();
        i.nShow = SW_SHOWNORMAL;
        if ShellExecuteExW(&mut i) == 0 {
            let e = GetLastError();
            return Err(if e == ERROR_CANCELLED { E::Cancel } else { E::Fail(e.to_string()) });
        }
        if i.hProcess.is_null() {
            return Ok(());
        }
        let mut code = 0;
        WaitForSingleObject(i.hProcess, INFINITE);
        GetExitCodeProcess(i.hProcess, &mut code);
        CloseHandle(i.hProcess);
        match code {
            0 | 3010 => Ok(()), // 3010：完成，重启后生效
            1223 | 1602 => Err(E::Cancel),
            5 => Err(E::Access),
            112 => Err(E::Disk),
            1618 => Err(E::Other),
            c => Err(E::Fail(c.to_string())),
        }
    }
}

const INNO: &str = "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART";

pub fn install(def: &Def, file: &Path, r: &Release, _now: Option<&Installed>) -> Result<(), E> {
    let args = match def.kind {
        "portable" => {
            let exe = portable_path(def);
            portable::put(file, &exe, &r.version)?;
            return shortcut(&menu_link(def), Some(&exe));
        }
        "inno" => INNO,
        "kit" => "--quiet",
        _ => "/S",
    };
    execute(&file.to_string_lossy(), args)
}

/// 把 `"C:\a b\x.exe" /arg` 拆成程序和参数；没有引号时取到 .exe 为止。
fn split(line: &str) -> (String, String) {
    let line = line.trim();
    if let Some((exe, rest)) = line.strip_prefix('"').and_then(|l| l.split_once('"')) {
        return (exe.into(), rest.trim().into());
    }
    let end = line.to_ascii_lowercase().find(".exe").map_or(line.len(), |i| i + 4);
    (line[..end].into(), line[end..].trim().into())
}

pub fn uninstall(def: &Def, now: &Installed) -> Result<(), E> {
    if now.portable {
        portable::take(&portable_path(def))?;
        return shortcut(&menu_link(def), None);
    }
    let (exe, args) = split(&now.remove);
    if exe.to_lowercase().contains("msiexec") {
        // 注册表里常写成 /I（修改），改成 /X（卸载）。
        let id = args.find('{').and_then(|a| args.get(a..a + 38)).ok_or(E::Fail(args.clone()))?;
        return execute("msiexec.exe", &format!("/X{id} /passive /norestart"));
    }
    let quiet = match def.kind {
        "inno" => INNO,
        "kit" => "",
        _ => "/S",
    };
    execute(&exe, format!("{args} {quiet}").trim())
}

fn menu_link(def: &Def) -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
    base.join(r"Microsoft\Windows\Start Menu\Programs").join(format!("{}.lnk", def.name))
}
/// 开始菜单快捷方式；target 为 None 时删除。
fn shortcut(link: &Path, target: Option<&Path>) -> Result<(), E> {
    let Some(target) = target else {
        let _ = std::fs::remove_file(link);
        return Ok(());
    };
    // 路径走环境变量，不拼进脚本。
    let script = "$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:SW_LINK);$s.TargetPath=$env:SW_TARGET;$s.Save()";
    let mut c = Command::new("powershell.exe");
    c.args(["-NoProfile", "-NonInteractive", "-Command", script]).env("SW_LINK", link).env("SW_TARGET", target);
    let done = c.creation_flags(CREATE_NO_WINDOW).status()?;
    if done.success() { Ok(()) } else { Err(E::Fail("shortcut".into())) }
}

pub fn open(now: &Installed) -> Result<(), E> {
    let Some(p) = &now.open else { return Ok(()) };
    let dir = p.parent().map(|d| wide(&d.to_string_lossy()));
    let r = unsafe { ShellExecuteW(null_mut(), null(), wide(&p.to_string_lossy()).as_ptr(), null(), dir.as_ref().map_or(null(), |d| d.as_ptr()), SW_SHOWNORMAL) };
    if r as usize > 32 { Ok(()) } else { Err(E::Fail((r as usize).to_string())) }
}

// ---- 更新自己、只开一个窗口 ----

/// 正在运行的 exe 不能覆盖，但可以改名。旧的留给下次启动时删除。
pub fn replace_self(file: &Path) -> Result<PathBuf, E> {
    let me = std::env::current_exe()?;
    let (new, old) = (me.with_extension("new"), me.with_extension("old"));
    std::fs::copy(file, &new).inspect_err(|_| drop(std::fs::remove_file(&new)))?;
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&me, &old)?;
    if let Err(e) = std::fs::rename(&new, &me) {
        std::fs::rename(&old, &me)?;
        return Err(e.into());
    }
    Ok(me)
}
/// 打开换好的新版；调用者随后退出。
pub fn relaunch(me: &Path) -> Result<(), E> {
    Command::new(me).arg("--updated").spawn()?;
    Ok(())
}
fn drop_old_self() {
    std::thread::spawn(|| {
        let Ok(old) = std::env::current_exe().map(|e| e.with_extension("old")) else { return };
        // 旧程序可能还没完全退出
        for _ in 0..20 {
            if !old.exists() || std::fs::remove_file(&old).is_ok() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
}
/// 已经开着就把那个窗口带到前面。
pub fn already_open() -> bool {
    unsafe {
        let w = FindWindowW(wide(CLASS).as_ptr(), null());
        if w.is_null() {
            return false;
        }
        if IsIconic(w) != 0 {
            ShowWindow(w, SW_RESTORE);
        }
        SetForegroundWindow(w);
        true
    }
}

// ---- 窗口 ----

// 沿用改名前的名字，新旧版本才能认出彼此
const CLASS: &str = "ShibaWow";
const WM_PRESS: u32 = WM_APP + 2;

static WINDOW: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(null_mut());
const WM_WAKE: u32 = WM_APP + 1;
pub fn wake() {
    let w = WINDOW.load(Relaxed);
    if !w.is_null() {
        unsafe { PostMessageW(w, WM_WAKE, 0, 0) };
    }
}

thread_local! {
    static UI: RefCell<Ui> = RefCell::default();
    static ICONS: RefCell<Vec<*mut GpBitmap>> = const { RefCell::new(vec![]) };
    static FONTS: RefCell<Vec<((i32, bool), HFONT)>> = const { RefCell::new(vec![]) };
}

struct Gdi {
    dc: HDC,
    scale: f32,
}
impl Gdi {
    fn font(&self, size: f32, bold: bool) {
        let key = ((size * self.scale).round() as i32, bold);
        FONTS.with_borrow_mut(|all| {
            let f = all.iter().find(|f| f.0 == key).map(|f| f.1).unwrap_or_else(|| {
                // 中日韩文字由系统自动换用对应字体
                let face = match crate::i18n::LANGS[crate::i18n::now()].0 {
                    "zh-Hans" => "Microsoft YaHei UI",
                    "zh-Hant" => "Microsoft JhengHei UI",
                    "ja" => "Yu Gothic UI",
                    "ko" => "Malgun Gothic",
                    _ => "Segoe UI",
                };
                let weight = if bold { FW_SEMIBOLD } else { FW_NORMAL } as i32;
                let f = unsafe { CreateFontW(-key.0, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide(face).as_ptr()) };
                all.push((key, f));
                f
            });
            unsafe { SelectObject(self.dc, f) };
        });
    }
}
/// 换语言或缩放后字体要重建。
fn drop_fonts() {
    FONTS.with_borrow_mut(|all| all.drain(..).for_each(|f| {
        unsafe { DeleteObject(f.1) };
    }));
}
fn bgr(c: u32) -> u32 {
    (c & 0xff) << 16 | (c & 0xff00) | c >> 16
}
impl Canvas for Gdi {
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
        let s = self.scale;
        // 边缘对齐到整像素，细线至少 1 像素
        let (l, t) = ((x * s).round(), (y * s).round());
        let (w, h) = (((x + w) * s).round() - l, ((h * s).round()).max(1.0));
        if w <= 0.0 {
            return;
        }
        unsafe {
            if r == 0.0 {
                let b = CreateSolidBrush(bgr(color));
                FillRect(self.dc, &RECT { left: l as i32, top: t as i32, right: (l + w) as i32, bottom: (t + h) as i32 }, b);
                DeleteObject(b);
                return;
            }
            let (mut g, mut path, mut brush) = (null_mut(), null_mut(), null_mut());
            GdipCreateFromHDC(self.dc, &mut g);
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipCreateSolidFill(0xff000000 | color, &mut brush);
            let d = (r * 2.0 * s).min(w).min(h);
            GdipAddPathArc(path, l, t, d, d, 180.0, 90.0);
            GdipAddPathArc(path, l + w - d, t, d, d, 270.0, 90.0);
            GdipAddPathArc(path, l + w - d, t + h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(path, l, t + h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
            GdipFillPath(g, brush as _, path);
            GdipDeleteBrush(brush as _);
            GdipDeletePath(path);
            GdipDeleteGraphics(g);
        }
    }
    fn text(&mut self, x: f32, y: f32, w: f32, h: f32, s: &str, size: f32, bold: bool, color: u32, align: Align) {
        self.font(size, bold);
        let k = self.scale;
        let mut r = RECT { left: (x * k).round() as i32, top: (y * k).round() as i32, right: ((x + w) * k).ceil() as i32, bottom: ((y + h) * k).round() as i32 };
        let side = match align {
            Align::Left => DT_LEFT,
            Align::Center => DT_CENTER,
            Align::Right => DT_RIGHT,
        };
        unsafe {
            SetBkMode(self.dc, TRANSPARENT as _);
            SetTextColor(self.dc, bgr(color));
            DrawTextW(self.dc, wide(s).as_ptr(), -1, &mut r, side | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
        }
    }
    fn icon(&mut self, x: f32, y: f32, size: f32, n: usize) {
        let k = self.scale;
        ICONS.with_borrow_mut(|all| unsafe {
            if all.is_empty() {
                // 数据流要和图片活得一样久，都留到程序退出
                all.extend(ui::ICONS.iter().map(|png| {
                    let mut b = null_mut();
                    GdipCreateBitmapFromStream(SHCreateMemStream(png.as_ptr(), png.len() as u32), &mut b);
                    b
                }));
            }
            let mut g = null_mut();
            GdipCreateFromHDC(self.dc, &mut g);
            GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            let side = (size * k).round() as i32;
            GdipDrawImageRectI(g, all[n] as _, (x * k).round() as i32, (y * k).round() as i32, side, side);
            GdipDeleteGraphics(g);
        });
    }
    fn width(&mut self, s: &str, size: f32, bold: bool) -> f32 {
        self.font(size, bold);
        let (s, mut z) = (wide(s), SIZE { cx: 0, cy: 0 });
        unsafe { GetTextExtentPoint32W(self.dc, s.as_ptr(), s.len() as i32 - 1, &mut z) };
        z.cx as f32 / self.scale
    }
}

fn scale(w: HWND) -> f32 {
    unsafe { GetDpiForWindow(w).max(96) as f32 / 96.0 }
}
fn dark() -> bool {
    if let Ok(v) = std::env::var("SHIBAWOW_THEME") {
        return v == "dark"; // 截图和测试用
    }
    let (mut v, mut n) = (1u32, 4u32);
    let path = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    unsafe { RegGetValueW(HKEY_CURRENT_USER, path.as_ptr(), wide("AppsUseLightTheme").as_ptr(), RRF_RT_REG_DWORD, null_mut(), &mut v as *mut u32 as _, &mut n) };
    v == 0
}
fn theme(w: HWND) {
    let d = dark();
    UI.with_borrow_mut(|u| u.dark = d);
    unsafe {
        DwmSetWindowAttribute(w, DWMWA_USE_IMMERSIVE_DARK_MODE as _, &(d as i32) as *const i32 as _, 4);
        let bar = if d { bgr(0x1c1c1e) } else { bgr(0xffffff) };
        DwmSetWindowAttribute(w, DWMWA_CAPTION_COLOR as _, &bar as *const u32 as _, 4);
        InvalidateRect(w, null(), 0);
    }
}
fn paint(w: HWND) {
    unsafe {
        let mut p: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(w, &mut p);
        let mut r: RECT = std::mem::zeroed();
        GetClientRect(w, &mut r);
        // 先画到内存里再一次贴上，不会闪
        let mem = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, r.right.max(1), r.bottom.max(1));
        let old = SelectObject(mem, bmp);
        let k = scale(w);
        UI.with_borrow_mut(|u| u.paint(&mut Gdi { dc: mem, scale: k }, r.right as f32 / k, r.bottom as f32 / k));
        BitBlt(dc, 0, 0, r.right, r.bottom, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        EndPaint(w, &p);
    }
}

unsafe extern "system" fn proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let redraw = || unsafe { InvalidateRect(w, null(), 0) };
    let point = || ((lp & 0xffff) as i16 as f32 / scale(w), (lp >> 16 & 0xffff) as i16 as f32 / scale(w));
    match msg {
        WM_PAINT => paint(w),
        WM_ERASEBKGND => return 1,
        WM_WAKE | WM_SIZE => drop(redraw()),
        WM_MOUSEMOVE => {
            let (x, y) = point();
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: w, dwHoverTime: 0 };
            TrackMouseEvent(&mut t);
            if UI.with_borrow_mut(|u| u.motion(x, y)) {
                redraw();
            }
        }
        WM_MOUSELEAVE => {
            UI.with_borrow_mut(|u| u.motion(-1.0, -1.0));
            redraw();
        }
        WM_LBUTTONUP => {
            let (x, y) = point();
            UI.with_borrow_mut(|u| u.click(x, y));
            drop_fonts();
            redraw();
        }
        WM_MOUSEWHEEL => {
            UI.with_borrow_mut(|u| u.wheel((wp >> 16) as i16 as f32 / 120.0 * 60.0));
            redraw();
        }
        WM_KEYDOWN => {
            let back = GetKeyState(VK_SHIFT as i32) < 0;
            let key = match wp as u16 {
                VK_TAB if back => Key::Prev,
                VK_TAB | VK_DOWN => Key::Next,
                VK_UP => Key::Prev,
                VK_RETURN | VK_SPACE => Key::Enter,
                VK_ESCAPE => Key::Escape,
                VK_F5 => Key::Reload,
                _ => return 0,
            };
            UI.with_borrow_mut(|u| u.key(key));
            drop_fonts();
            redraw();
            UpdateWindow(w); // 先画，读屏软件要的位置才是新的
            if let Some(n) = UI.with_borrow(|u| u.focused()) {
                NotifyWinEvent(EVENT_OBJECT_FOCUS, w, OBJID_CLIENT, n as i32 + 1);
            }
        }
        WM_SETCURSOR if lp & 0xffff == HTCLIENT as isize => {
            let hand = UI.with_borrow(|u| u.clickable());
            SetCursor(LoadCursorW(null_mut(), if hand { IDC_HAND } else { IDC_ARROW }));
            return 1;
        }
        WM_GETMINMAXINFO => {
            let k = scale(w);
            let m = &mut *(lp as *mut MINMAXINFO);
            m.ptMinTrackSize = POINT { x: (ui::MIN.0 as f32 * k) as i32, y: (ui::MIN.1 as f32 * k) as i32 };
        }
        WM_DPICHANGED => {
            let r = &*(lp as *const RECT);
            drop_fonts();
            SetWindowPos(w, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        WM_SETTINGCHANGE => theme(w),
        WM_CLOSE => {
            if UI.with_borrow_mut(|u| u.close()) {
                DestroyWindow(w);
            }
            redraw();
        }
        WM_GETOBJECT if lp as i32 == OBJID_CLIENT => return crate::reader::object(wp),
        WM_PRESS => {
            UI.with_borrow_mut(|u| u.press(wp));
            drop_fonts();
            redraw();
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(w, msg, wp, lp),
    }
    0
}

/// 读屏软件要的信息：第 n 个区域的名字、屏幕上的位置、是不是焦点。
pub struct Seen {
    pub label: String,
    pub rect: RECT,
    pub focus: bool,
}
pub fn window() -> HWND {
    WINDOW.load(Relaxed)
}
pub fn seen() -> Vec<Seen> {
    let w = window();
    let (k, mut at) = (scale(w), POINT { x: 0, y: 0 });
    unsafe { ClientToScreen(w, &mut at) };
    UI.with(|u| {
        let Ok(u) = u.try_borrow() else { return vec![] };
        let focus = u.focused();
        let one = |(n, h): (usize, &ui::Hit)| {
            let (l, t) = (at.x + (h.x * k) as i32, at.y + (h.y * k) as i32);
            Seen { label: h.label.clone(), rect: RECT { left: l, top: t, right: l + (h.w * k) as i32, bottom: t + (h.h * k) as i32 }, focus: focus == Some(n) }
        };
        u.hits().iter().enumerate().map(one).collect()
    })
}
/// 换了语言，窗口标题也跟着换。
pub fn retitle() {
    unsafe { SetWindowTextW(window(), wide(ui::title()).as_ptr()) };
}
pub fn press(n: usize) {
    unsafe { PostMessageW(window(), WM_PRESS, n, 0) };
}

pub fn run() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32); // 读屏接口要用
        let mut token = 0;
        let mut start: GdiplusStartupInput = std::mem::zeroed();
        start.GdiplusVersion = 1;
        GdiplusStartup(&mut token, &start, null_mut());
        drop_old_self();
        let (class, me) = (wide(CLASS), GetModuleHandleW(null()));
        let mut c: WNDCLASSW = std::mem::zeroed();
        c.lpfnWndProc = Some(proc);
        c.hInstance = me;
        c.lpszClassName = class.as_ptr();
        c.hIcon = LoadIconW(me, 1 as _);
        c.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        RegisterClassW(&c);
        let title = wide(ui::title());
        let w = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, 0, 0, null_mut(), null_mut(), me, null());
        // 按所在显示器的缩放定大小，再居中
        let k = scale(w);
        let mut m: MONITORINFO = std::mem::zeroed();
        m.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST), &mut m);
        let a = m.rcWork;
        let (x, y) = ((ui::SIZE.0 as f32 * k) as i32, ((ui::SIZE.1 as f32 * k) as i32).min(a.bottom - a.top));
        SetWindowPos(w, null_mut(), (a.left + a.right - x) / 2, (a.top + a.bottom - y) / 2, x, y, SWP_NOZORDER);
        WINDOW.store(w, Relaxed);
        theme(w);
        ShowWindow(w, SW_SHOW);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_and_commands() {
        assert!(same("ShibaKit 系统工具", "ShibaKit") && same("shibafont", "ShibaFont") && same("ShibaDesign 0.10.3", "ShibaDesign"));
        assert!(!same("ShibaPPTX", "ShibaPPT") && !same("My ShibaPPT", "ShibaPPT"));
        assert_eq!(split(r#""C:\a b\un.exe" /currentuser"#), (r"C:\a b\un.exe".into(), "/currentuser".into()));
        assert_eq!(split(r"C:\a b\un.exe /x"), (r"C:\a b\un.exe".into(), "/x".into()));
        assert_eq!(split("MsiExec.exe /I{A}").0, "MsiExec.exe");
    }
}
