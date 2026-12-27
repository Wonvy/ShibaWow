//! Linux：把 AppImage 放到用户目录，以及 GTK 3 窗口。
//! GTK 在运行时才加载，所以编译不需要开发包，没有桌面时命令行照样能用。
use crate::app::{portable, Installed, E};
use crate::catalog::{Def, Release};
use crate::ui::{self, Align, Canvas, Key, Ui};
use std::cell::RefCell;
use std::ffi::{c_char, c_int, c_uint, c_void, CString};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

pub fn arch() -> &'static str {
    std::env::consts::ARCH
}
fn share() -> PathBuf {
    let home = || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share");
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(home)
}
/// 目录沿用改名前的名字，老用户的设置和已装的软件才接得上。
pub fn data_dir() -> PathBuf {
    std::env::var_os("SHIBAWOW_DATA").map(PathBuf::from).unwrap_or_else(|| share().join("shibawow"))
}
pub fn languages() -> Vec<String> {
    let list = std::env::var("LANGUAGE").unwrap_or_default();
    let main = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| !v.is_empty());
    list.split(':').map(String::from).chain(main).filter(|l| !l.is_empty()).collect()
}
pub fn console() {}

fn slug(def: &Def) -> String {
    def.name.to_lowercase().replace(' ', "-")
}
fn exe(def: &Def) -> PathBuf {
    share().join("shibawow/apps").join(slug(def)).join(format!("{}.AppImage", slug(def)))
}
fn entry(def: &Def) -> PathBuf {
    share().join("applications").join(format!("shibawow-{}.desktop", slug(def)))
}
pub fn detect(defs: &[Arc<Def>]) -> Vec<Option<Installed>> {
    defs.iter().map(|d| portable::find(&exe(d))).collect()
}
/// 换文件用的是改名，正在运行的旧版不受影响。
pub fn ready(_: &Def, _: Option<&Installed>) -> Result<(), E> {
    Ok(())
}
pub fn install(def: &Def, file: &Path, r: &Release, _: Option<&Installed>) -> Result<(), E> {
    let exe = exe(def);
    portable::put(file, &exe, &r.version)?;
    let link = entry(def);
    std::fs::create_dir_all(link.parent().unwrap())?;
    // 桌面文件规范：引号里的 \ " $ ` 要转义，% 要写两次
    let path: String = exe.to_string_lossy().chars().fold(String::new(), |mut s, c| {
        match c {
            '\\' => s += r"\\\\",
            '"' | '$' | '`' => s.extend(['\\', '\\', c]),
            '%' => s += "%%",
            c => s.push(c),
        }
        s
    });
    let text = format!("[Desktop Entry]\nType=Application\nName={}\nExec=\"{path}\"\nIcon=application-x-executable\nTerminal=false\nCategories=Utility;\n", def.name);
    Ok(std::fs::write(link, text)?)
}
pub fn uninstall(def: &Def, _: &Installed) -> Result<(), E> {
    portable::take(&exe(def))?;
    let _ = std::fs::remove_file(entry(def));
    Ok(())
}
pub fn open(now: &Installed) -> Result<(), E> {
    let Some(p) = &now.open else { return Ok(()) };
    let mut c = Command::new(p);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // 没有 FUSE 2 的系统不能直接挂载 AppImage，改为解开运行
    if !["/usr/bin/fusermount", "/bin/fusermount"].iter().any(|f| Path::new(f).exists()) {
        c.env("APPIMAGE_EXTRACT_AND_RUN", "1");
    }
    let mut child = c.spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// 换掉自己的文件，返回新程序的位置。
pub fn replace_self(file: &Path) -> Result<PathBuf, E> {
    let me = std::env::current_exe()?;
    let new = me.with_extension("new");
    std::fs::copy(file, &new).inspect_err(|_| drop(std::fs::remove_file(&new)))?;
    std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    std::fs::rename(&new, &me)?;
    Ok(me)
}
/// 打开换好的新版；调用者随后退出。
pub fn relaunch(me: &Path) -> Result<(), E> {
    Command::new(me).arg("--updated").spawn()?;
    Ok(())
}

fn socket() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(data_dir).join("shibawow.sock")
}
/// 能连上说明已经开着；那个窗口收到连接就会自己到前面来。
pub fn already_open() -> bool {
    UnixStream::connect(socket()).is_ok()
}
fn listen() {
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::remove_file(socket());
    let Ok(l) = UnixListener::bind(socket()) else { return };
    std::thread::spawn(move || {
        for _ in l.incoming().flatten() {
            unsafe { (g().g_idle_add)(present, null_mut()) };
        }
    });
}

// ---- 窗口 ----

type P = *mut c_void;
extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> P;
    fn dlsym(lib: P, name: *const c_char) -> P;
}
macro_rules! gtk {
    ($($name:ident($($t:ty),*) $(-> $r:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Gtk { $($name: unsafe extern "C" fn($($t),*) $(-> $r)?,)* }
        impl Gtk {
            /// 从 GTK 和它依赖的库里找出要用的函数；缺一个就算没有。
            unsafe fn load() -> Option<Gtk> {
                const LAZY_GLOBAL: c_int = 0x101;
                let lib = dlopen(c"libgtk-3.so.0".as_ptr(), LAZY_GLOBAL);
                if lib.is_null() { return None }
                Some(Gtk { $($name: {
                    let f = dlsym(lib, concat!(stringify!($name), "\0").as_ptr() as _);
                    if f.is_null() { return None }
                    std::mem::transmute::<P, unsafe extern "C" fn($($t),*) $(-> $r)?>(f)
                },)* })
            }
        }
    };
}
gtk! {
    gtk_init_check(P, P) -> c_int;
    gtk_main();
    gtk_main_quit();
    gtk_window_new(c_int) -> P;
    gtk_window_set_title(P, *const c_char);
    gtk_window_set_default_size(P, c_int, c_int);
    gtk_window_set_position(P, c_int);
    gtk_drawing_area_new() -> P;
    gtk_container_add(P, P);
    gtk_widget_set_size_request(P, c_int, c_int);
    gtk_widget_add_events(P, c_int);
    gtk_widget_set_can_focus(P, c_int);
    gtk_widget_grab_focus(P);
    gtk_widget_show_all(P);
    gtk_widget_queue_draw(P);
    gtk_widget_get_allocated_width(P) -> c_int;
    gtk_widget_get_allocated_height(P) -> c_int;
    gtk_widget_get_style_context(P) -> P;
    gtk_style_context_get_color(P, c_uint, *mut [f64; 4]);
    gtk_window_present(P);
    gtk_widget_get_toplevel(P) -> P;
    gtk_widget_get_accessible(P) -> P;
    atk_object_set_name(P, *const c_char);
    atk_object_set_role(P, c_int);
    gtk_widget_get_window(P) -> P;
    gtk_widget_get_display(P) -> P;
    gdk_cursor_new_from_name(P, *const c_char) -> P;
    gdk_window_set_cursor(P, P);
    gdk_event_get_coords(P, *mut f64, *mut f64) -> c_int;
    gdk_event_get_keyval(P, *mut c_uint) -> c_int;
    gdk_event_get_scroll_deltas(P, *mut f64, *mut f64) -> c_int;
    gdk_event_get_scroll_direction(P, *mut c_int) -> c_int;
    g_signal_connect_data(P, *const c_char, P, P, P, c_int) -> u64;
    g_idle_add(unsafe extern "C" fn(P) -> c_int, P) -> c_uint;
    g_object_unref(P);
    cairo_set_source_rgb(P, f64, f64, f64);
    cairo_new_path(P);
    cairo_arc(P, f64, f64, f64, f64, f64);
    cairo_close_path(P);
    cairo_rectangle(P, f64, f64, f64, f64);
    cairo_fill(P);
    cairo_save(P);
    cairo_restore(P);
    cairo_translate(P, f64, f64);
    cairo_scale(P, f64, f64);
    cairo_paint(P);
    gdk_cairo_set_source_pixbuf(P, P, f64, f64);
    gdk_pixbuf_loader_new() -> P;
    gdk_pixbuf_loader_write(P, *const u8, usize, P) -> c_int;
    gdk_pixbuf_loader_close(P, P) -> c_int;
    gdk_pixbuf_loader_get_pixbuf(P) -> P;
    gdk_pixbuf_get_width(P) -> c_int;
    cairo_move_to(P, f64, f64);
    pango_cairo_create_layout(P) -> P;
    pango_cairo_show_layout(P, P);
    pango_layout_set_text(P, *const c_char, c_int);
    pango_layout_set_font_description(P, P);
    pango_layout_set_width(P, c_int);
    pango_layout_set_ellipsize(P, c_int);
    pango_layout_set_alignment(P, c_int);
    pango_layout_get_pixel_size(P, *mut c_int, *mut c_int);
    pango_font_description_new() -> P;
    pango_font_description_free(P);
    pango_font_description_set_family(P, *const c_char);
    pango_font_description_set_weight(P, c_int);
    pango_font_description_set_absolute_size(P, f64);
}
static GTK: OnceLock<Gtk> = OnceLock::new();
fn g() -> &'static Gtk {
    GTK.get().unwrap()
}
static AREA: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
thread_local! {
    static UI: RefCell<Ui> = RefCell::default();
    static ICONS: RefCell<Vec<P>> = const { RefCell::new(vec![]) };
}

unsafe extern "C" fn redraw(_: P) -> c_int {
    let a = AREA.load(Relaxed);
    if !a.is_null() {
        (g().gtk_widget_queue_draw)(a);
    }
    0
}
unsafe extern "C" fn present(_: P) -> c_int {
    let a = AREA.load(Relaxed);
    if !a.is_null() {
        (g().gtk_window_present)((g().gtk_widget_get_toplevel)(a));
    }
    0
}
/// 换了语言，窗口标题也跟着换。只在界面线程调用。
pub fn retitle() {
    let (a, title) = (AREA.load(Relaxed), CString::new(ui::title()).unwrap());
    if !a.is_null() {
        unsafe { (g().gtk_window_set_title)((g().gtk_widget_get_toplevel)(a), title.as_ptr()) };
    }
}
pub fn wake() {
    // g_idle_add 可以在任何线程调用
    if !AREA.load(Relaxed).is_null() {
        unsafe { (g().g_idle_add)(redraw, null_mut()) };
    }
}

struct Cairo(P);
const PANGO: f64 = 1024.0;
impl Cairo {
    unsafe fn layout(&self, s: &str, size: f32, bold: bool) -> P {
        let l = (g().pango_cairo_create_layout)(self.0);
        let f = (g().pango_font_description_new)();
        (g().pango_font_description_set_family)(f, c"sans-serif".as_ptr());
        (g().pango_font_description_set_weight)(f, if bold { 600 } else { 400 });
        (g().pango_font_description_set_absolute_size)(f, size as f64 * PANGO);
        (g().pango_layout_set_font_description)(l, f);
        (g().pango_font_description_free)(f);
        (g().pango_layout_set_text)(l, s.as_ptr() as _, s.len() as c_int);
        l
    }
    unsafe fn color(&self, c: u32) {
        let f = |s: u32| (c >> s & 0xff) as f64 / 255.0;
        (g().cairo_set_source_rgb)(self.0, f(16), f(8), f(0));
    }
}
impl Canvas for Cairo {
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
        let r = r.min(w / 2.0).min(h / 2.0) as f64;
        let (x, y, w, h) = (x as f64, y as f64, w as f64, h as f64);
        if w <= 0.0 {
            return;
        }
        unsafe {
            self.color(color);
            (g().cairo_new_path)(self.0);
            if r <= 0.0 {
                (g().cairo_rectangle)(self.0, x, y, w, h);
            } else {
                use std::f64::consts::{FRAC_PI_2 as Q, PI};
                let arc = g().cairo_arc;
                arc(self.0, x + r, y + r, r, PI, PI + Q);
                arc(self.0, x + w - r, y + r, r, -Q, 0.0);
                arc(self.0, x + w - r, y + h - r, r, 0.0, Q);
                arc(self.0, x + r, y + h - r, r, Q, PI);
                (g().cairo_close_path)(self.0);
            }
            (g().cairo_fill)(self.0);
        }
    }
    fn text(&mut self, x: f32, y: f32, w: f32, h: f32, s: &str, size: f32, bold: bool, color: u32, align: Align) {
        unsafe {
            let l = self.layout(s, size, bold);
            (g().pango_layout_set_width)(l, (w.max(0.0) as f64 * PANGO) as c_int);
            (g().pango_layout_set_ellipsize)(l, 3);
            (g().pango_layout_set_alignment)(l, match align {
                Align::Left => 0,
                Align::Center => 1,
                Align::Right => 2,
            });
            let (mut a, mut tall) = (0, 0);
            (g().pango_layout_get_pixel_size)(l, &mut a, &mut tall);
            self.color(color);
            (g().cairo_move_to)(self.0, x as f64, (y + (h - tall as f32) / 2.0).round() as f64);
            (g().pango_cairo_show_layout)(self.0, l);
            (g().g_object_unref)(l);
        }
    }
    fn icon(&mut self, x: f32, y: f32, size: f32, n: usize) {
        ICONS.with_borrow_mut(|all| unsafe {
            if all.is_empty() {
                // 图片归加载器所有，加载器留到程序退出
                all.extend(ui::ICONS.iter().map(|png| {
                    let l = (g().gdk_pixbuf_loader_new)();
                    (g().gdk_pixbuf_loader_write)(l, png.as_ptr(), png.len(), null_mut());
                    (g().gdk_pixbuf_loader_close)(l, null_mut());
                    (g().gdk_pixbuf_loader_get_pixbuf)(l)
                }));
            }
            if all[n].is_null() {
                return;
            }
            let k = size as f64 / (g().gdk_pixbuf_get_width)(all[n]) as f64;
            (g().cairo_save)(self.0);
            (g().cairo_translate)(self.0, x as f64, y as f64);
            (g().cairo_scale)(self.0, k, k);
            (g().gdk_cairo_set_source_pixbuf)(self.0, all[n], 0.0, 0.0);
            (g().cairo_paint)(self.0);
            (g().cairo_restore)(self.0);
        });
    }
    fn width(&mut self, s: &str, size: f32, bold: bool) -> f32 {
        unsafe {
            let l = self.layout(s, size, bold);
            let (mut w, mut h) = (0, 0);
            (g().pango_layout_get_pixel_size)(l, &mut w, &mut h);
            (g().g_object_unref)(l);
            w as f32 + 1.0
        }
    }
}

unsafe extern "C" fn on_draw(a: P, cr: P, _: P) -> c_int {
    // 主题的文字是浅色，就说明是深色主题
    let mut c = [0.0; 4];
    (g().gtk_style_context_get_color)((g().gtk_widget_get_style_context)(a), 0, &mut c);
    let (w, h) = ((g().gtk_widget_get_allocated_width)(a), (g().gtk_widget_get_allocated_height)(a));
    UI.with_borrow_mut(|u| {
        u.dark = c[0] + c[1] + c[2] > 1.5;
        u.paint(&mut Cairo(cr), w as f32, h as f32);
    });
    1
}
unsafe fn moved(a: P, x: f32, y: f32) {
    let (change, hand) = UI.with_borrow_mut(|u| (u.motion(x, y), u.clickable()));
    if change {
        let name = if hand { c"pointer" } else { c"default" };
        let cursor = (g().gdk_cursor_new_from_name)((g().gtk_widget_get_display)(a), name.as_ptr());
        (g().gdk_window_set_cursor)((g().gtk_widget_get_window)(a), cursor);
        if !cursor.is_null() {
            (g().g_object_unref)(cursor);
        }
        (g().gtk_widget_queue_draw)(a);
    }
}
unsafe fn point(e: P) -> (f32, f32) {
    let (mut x, mut y) = (0.0, 0.0);
    (g().gdk_event_get_coords)(e, &mut x, &mut y);
    (x as f32, y as f32)
}
unsafe extern "C" fn on_move(a: P, e: P, _: P) -> c_int {
    let (x, y) = point(e);
    moved(a, x, y);
    1
}
unsafe extern "C" fn on_leave(a: P, _: P, _: P) -> c_int {
    moved(a, -1.0, -1.0);
    1
}
unsafe extern "C" fn on_click(a: P, e: P, _: P) -> c_int {
    let (x, y) = point(e);
    UI.with_borrow_mut(|u| u.click(x, y));
    (g().gtk_widget_queue_draw)(a);
    1
}
unsafe extern "C" fn on_scroll(a: P, e: P, _: P) -> c_int {
    let (mut x, mut y, mut dir) = (0.0, 0.0, 0);
    if (g().gdk_event_get_scroll_deltas)(e, &mut x, &mut y) == 0 {
        (g().gdk_event_get_scroll_direction)(e, &mut dir);
        y = [-1.0, 1.0].get(dir as usize).copied().unwrap_or(0.0);
    }
    UI.with_borrow_mut(|u| u.wheel(-y as f32 * 60.0));
    (g().gtk_widget_queue_draw)(a);
    1
}
unsafe extern "C" fn on_key(a: P, e: P, _: P) -> c_int {
    let mut k = 0;
    (g().gdk_event_get_keyval)(e, &mut k);
    let key = match k {
        0xff09 | 0xff54 => Key::Next,
        0xfe20 | 0xff52 => Key::Prev, // Shift+Tab 有自己的键值
        0xff0d | 0xff8d | 0x20 => Key::Enter,
        0xff1b => Key::Escape,
        0xffc2 => Key::Reload,
        _ => return 0,
    };
    let name = UI.with_borrow_mut(|u| {
        u.key(key);
        u.focused().map(|n| u.hits()[n].label.clone())
    });
    // 整个窗口对读屏软件是一个控件，移动焦点时把它的名字换成当前按钮的名字
    if let Some(name) = name.and_then(|n| CString::new(n).ok()) {
        (g().atk_object_set_name)((g().gtk_widget_get_accessible)(a), name.as_ptr());
    }
    (g().gtk_widget_queue_draw)(a);
    1
}
unsafe extern "C" fn on_delete(_: P, _: P, _: P) -> c_int {
    let yes = UI.with_borrow_mut(|u| u.close());
    redraw(null_mut());
    !yes as c_int
}
unsafe extern "C" fn on_close(_: P, _: P) {
    AREA.store(null_mut(), Relaxed);
    (g().gtk_main_quit)();
}

pub fn run() {
    unsafe {
        let ok = Gtk::load().is_some_and(|l| GTK.set(l).is_ok()) && (g().gtk_init_check)(null_mut(), null_mut()) != 0;
        if !ok {
            eprintln!("ShibaWowo: GTK 3 and a desktop session are needed for the window. Try: shibawowo list");
            std::process::exit(1);
        }
        let w = (g().gtk_window_new)(0);
        let title = CString::new(ui::title()).unwrap();
        (g().gtk_window_set_title)(w, title.as_ptr());
        (g().gtk_window_set_default_size)(w, ui::SIZE.0, ui::SIZE.1);
        (g().gtk_window_set_position)(w, 1);
        let a = (g().gtk_drawing_area_new)();
        (g().gtk_widget_set_size_request)(a, ui::MIN.0, ui::MIN.1);
        (g().gtk_widget_set_can_focus)(a, 1);
        // 指针移动、按下、松开、按键、离开、滚轮、平滑滚动
        (g().gtk_widget_add_events)(a, 1 << 2 | 1 << 8 | 1 << 9 | 1 << 10 | 1 << 13 | 1 << 21 | 1 << 23);
        type On = unsafe extern "C" fn(P, P, P) -> c_int;
        let on = |name: &std::ffi::CStr, f: On| {
            (g().g_signal_connect_data)(a, name.as_ptr(), f as P, null_mut(), null_mut(), 0);
        };
        on(c"draw", on_draw);
        on(c"motion-notify-event", on_move);
        on(c"leave-notify-event", on_leave);
        on(c"button-release-event", on_click);
        on(c"scroll-event", on_scroll);
        on(c"key-press-event", on_key);
        (g().g_signal_connect_data)(w, c"destroy".as_ptr(), on_close as unsafe extern "C" fn(P, P) as P, null_mut(), null_mut(), 0);
        (g().g_signal_connect_data)(w, c"delete-event".as_ptr(), on_delete as On as P, null_mut(), null_mut(), 0);
        const PUSH_BUTTON: c_int = 43;
        (g().atk_object_set_role)((g().gtk_widget_get_accessible)(a), PUSH_BUTTON);
        listen();
        (g().gtk_container_add)(w, a);
        (g().gtk_widget_show_all)(w);
        (g().gtk_widget_grab_focus)(a);
        AREA.store(a, Relaxed);
        (g().gtk_main)();
    }
}
