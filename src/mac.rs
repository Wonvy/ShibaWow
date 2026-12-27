//! macOS：从 dmg / zip 安装 .app，以及 AppKit 窗口。
use crate::app::{Installed, E};
use crate::catalog::{Def, Release};
use crate::ui::{self, Align, Canvas, Key, Ui};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, AnyThread, msg_send, sel, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{ns_string, NSArray, NSData, NSAttributedStringKey, NSDictionary, NSLocale, NSNotification, NSPoint, NSRect, NSSize, NSString};
use std::cell::RefCell;
use std::ffi::{c_void, OsStr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicPtr, Ordering::Relaxed};
use std::sync::Arc;

/// Intel 版程序在 Apple 芯片上转译运行时也能认出来。
pub fn arch() -> &'static str {
    let out = Command::new("/usr/sbin/sysctl").args(["-n", "hw.optional.arm64"]).output();
    if out.is_ok_and(|o| o.stdout.starts_with(b"1")) { "aarch64" } else { "x86_64" }
}
fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}
/// 目录沿用改名前的名字，老用户的设置和已装的软件才接得上。
pub fn data_dir() -> PathBuf {
    std::env::var_os("SHIBAWOW_DATA").map(PathBuf::from).unwrap_or_else(|| home().join("Library/Application Support/ShibaWow"))
}
pub fn languages() -> Vec<String> {
    NSLocale::preferredLanguages().iter().map(|l| l.to_string()).collect()
}
pub fn console() {}

fn run_tool(tool: &str, args: &[&OsStr]) -> Result<String, E> {
    let o = Command::new(tool).args(args).output()?;
    if o.status.success() {
        return Ok(String::from_utf8_lossy(&o.stdout).trim().into());
    }
    let log = String::from_utf8_lossy(&o.stderr).into_owned();
    Err(E::Fail(log.lines().last().unwrap_or(tool).into()))
}

pub fn detect(defs: &[Arc<Def>]) -> Vec<Option<Installed>> {
    let places = [PathBuf::from("/Applications"), home().join("Applications")];
    let one = |d: &Arc<Def>| {
        let apps = d.aliases.iter().flat_map(|n| places.iter().map(move |p| p.join(format!("{n}.app"))));
        apps.into_iter().find(|p| p.join("Contents/Info.plist").is_file()).map(|p| {
            let info = p.join("Contents/Info");
            let version = run_tool("/usr/bin/defaults", &["read".as_ref(), info.as_ref(), "CFBundleShortVersionString".as_ref()]);
            Installed { version: version.unwrap_or_default(), open: Some(p), ..Default::default() }
        })
    };
    defs.iter().map(one).collect()
}

pub fn ready(def: &Def, now: Option<&Installed>) -> Result<(), E> {
    let Some(app) = now.and_then(|n| n.open.as_ref()) else { return Ok(()) };
    let list = run_tool("/bin/ps", &["-axo".as_ref(), "comm=".as_ref()]).unwrap_or_default();
    let inside = format!("{}/Contents/MacOS/", app.display());
    if list.lines().any(|l| l.starts_with(&inside)) { Err(E::Busy(def.name.into())) } else { Ok(()) }
}

fn find_app(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "app"))
}
fn trash(p: &Path) -> Result<(), E> {
    let name = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let bin = home().join(".Trash");
    let _ = std::fs::create_dir_all(&bin);
    Ok(std::fs::rename(p, bin.join(format!("{name} {stamp}.app")))?)
}

pub fn install(_: &Def, file: &Path, _: &Release, now: Option<&Installed>) -> Result<(), E> {
    let dir = file.with_extension("dir");
    std::fs::create_dir_all(&dir)?;
    if file.extension().is_some_and(|e| e == "zip") {
        run_tool("/usr/bin/ditto", &["-x".as_ref(), "-k".as_ref(), file.as_ref(), dir.as_ref()])?;
        return place(&dir, now);
    }
    let args = ["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"].map(OsStr::new);
    run_tool("/usr/bin/hdiutil", &[&args[..], &[dir.as_ref(), file.as_ref()]].concat())?;
    let done = place(&dir, now);
    let _ = run_tool("/usr/bin/hdiutil", &["detach".as_ref(), "-force".as_ref(), dir.as_ref()]);
    done
}
/// 新的先完整复制到旁边，再把旧的移到废纸篓，最后改名换上。
fn place(from: &Path, now: Option<&Installed>) -> Result<(), E> {
    let app = find_app(from).ok_or(E::Fail(".app".into()))?;
    let name = app.file_name().unwrap();
    let old = now.and_then(|n| n.open.clone());
    let new = |dir: &Path| dir.join(format!(".{}.new", name.to_string_lossy()));
    let copy = |dir: &Path| {
        std::fs::create_dir_all(dir)?;
        let new = new(dir);
        let _ = std::fs::remove_dir_all(&new);
        run_tool("/usr/bin/ditto", &[app.as_ref(), new.as_ref()]).inspect_err(|_| drop(std::fs::remove_dir_all(&new)))
    };
    let mut dir = match old.as_ref().and_then(|o| o.parent()) {
        Some(d) => d.to_path_buf(),
        None => PathBuf::from("/Applications"),
    };
    if let Err(e) = copy(&dir) {
        if old.is_some() {
            return Err(e);
        }
        // 不是管理员，不能写 /Applications：装到自己的“应用程序”
        dir = home().join("Applications");
        copy(&dir)?;
    }
    let to = dir.join(name);
    for p in old.iter().chain([&to]).filter(|p| p.exists()) {
        trash(p)?;
    }
    Ok(std::fs::rename(new(&dir), to)?)
}
pub fn uninstall(_: &Def, now: &Installed) -> Result<(), E> {
    now.open.as_ref().map_or(Ok(()), |p| trash(p))
}
pub fn open(now: &Installed) -> Result<(), E> {
    now.open.as_ref().map_or(Ok(()), |p| run_tool("/usr/bin/open", &[p.as_ref()]).map(drop))
}

/// 同一个 .app 只会开一个，系统会把已有的窗口带到前面。
pub fn already_open() -> bool {
    false
}
/// 换掉自己的文件，返回新程序的位置。
pub fn replace_self(file: &Path) -> Result<PathBuf, E> {
    let me = std::env::current_exe()?;
    // 直接从下载文件夹打开时，系统会从只读的临时位置运行，不能替换
    let app = me.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).filter(|p| !p.to_string_lossy().contains("/AppTranslocation/")).ok_or(E::Access)?;
    let dir = file.with_extension("dir");
    std::fs::create_dir_all(&dir)?;
    run_tool("/usr/bin/ditto", &["-x".as_ref(), "-k".as_ref(), file.as_ref(), dir.as_ref()])?;
    let fresh = find_app(&dir).ok_or(E::Fail(".app".into()))?;
    let new = app.with_file_name(".ShibaWowo.new");
    let _ = std::fs::remove_dir_all(&new);
    run_tool("/usr/bin/ditto", &[fresh.as_ref(), new.as_ref()]).inspect_err(|_| drop(std::fs::remove_dir_all(&new)))?;
    // 旧的先改名留着，换不成就放回去
    let old = app.with_file_name(".ShibaWowo.old");
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(app, &old)?;
    if let Err(e) = std::fs::rename(&new, app) {
        std::fs::rename(&old, app)?;
        return Err(e.into());
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(app.into())
}
/// 打开换好的新版；调用者随后退出。
pub fn relaunch(me: &Path) -> Result<(), E> {
    run_tool("/usr/bin/open", &["-n".as_ref(), me.as_ref(), "--args".as_ref(), "--updated".as_ref()]).map(drop)
}

// ---- 窗口 ----

#[repr(C)]
struct Queue {
    _private: [u8; 0],
}
extern "C" {
    static _dispatch_main_q: Queue;
    fn dispatch_async_f(queue: *const Queue, context: *mut c_void, work: extern "C" fn(*mut c_void));
}
thread_local!(static ICONS: RefCell<Vec<Option<Retained<NSImage>>>> = const { RefCell::new(vec![]) });
static VIEW: AtomicPtr<View> = AtomicPtr::new(std::ptr::null_mut());
extern "C" fn redraw(_: *mut c_void) {
    // 主线程执行；视图一直留到程序退出
    if let Some(v) = unsafe { VIEW.load(Relaxed).as_ref() } {
        v.setNeedsDisplay(true);
    }
}
/// 换了语言，窗口标题也跟着换。只在界面线程调用。
pub fn retitle() {
    if let Some(w) = unsafe { VIEW.load(Relaxed).as_ref() }.and_then(|v| v.window()) {
        w.setTitle(&NSString::from_str(ui::title()));
    }
}
pub fn wake() {
    if !VIEW.load(Relaxed).is_null() {
        unsafe { dispatch_async_f(&_dispatch_main_q, std::ptr::null_mut(), redraw) };
    }
}

fn color(c: u32) -> Retained<NSColor> {
    let f = |s: u32| (c >> s & 0xff) as f64 / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(f(16), f(8), f(0), 1.0)
}
fn area(x: f32, y: f32, w: f32, h: f32) -> NSRect {
    NSRect::new(NSPoint::new(x as f64, y as f64), NSSize::new(w.max(0.0) as f64, h as f64))
}
struct Quartz;
impl Quartz {
    fn style(size: f32, bold: bool, c: u32, align: Align) -> Retained<NSDictionary<NSAttributedStringKey, AnyObject>> {
        unsafe {
            let weight = if bold { NSFontWeightSemibold } else { NSFontWeightRegular };
            let font = NSFont::systemFontOfSize_weight(size as f64, weight);
            let p = NSMutableParagraphStyle::new();
            p.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            p.setAlignment(match align {
                Align::Left => NSTextAlignment::Left,
                Align::Center => NSTextAlignment::Center,
                Align::Right => NSTextAlignment::Right,
            });
            let keys = [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName];
            let values: [Retained<AnyObject>; 3] = [Retained::cast_unchecked(font), Retained::cast_unchecked(color(c)), Retained::cast_unchecked(p)];
            NSDictionary::from_retained_objects(&keys, &values)
        }
    }
}
impl Canvas for Quartz {
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: u32) {
        color(c).setFill();
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0) as f64;
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(area(x, y, w, h), r, r).fill();
    }
    fn text(&mut self, x: f32, y: f32, w: f32, h: f32, s: &str, size: f32, bold: bool, c: u32, align: Align) {
        let (s, st) = (NSString::from_str(s), Self::style(size, bold, c, align));
        unsafe {
            let tall = s.sizeWithAttributes(Some(&st)).height as f32;
            s.drawInRect_withAttributes(area(x, y + (h - tall) / 2.0, w, tall), Some(&st));
        }
    }
    fn icon(&mut self, x: f32, y: f32, size: f32, n: usize) {
        ICONS.with_borrow_mut(|all| {
            if all.is_empty() {
                all.extend(ui::ICONS.iter().map(|png| NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png))));
            }
            let Some(i) = &all[n] else { return };
            let whole = area(0.0, 0.0, 0.0, 0.0);
            // 视图是上下翻转的，图片要跟着翻回来
            unsafe { i.drawInRect_fromRect_operation_fraction_respectFlipped_hints(area(x, y, size, size), whole, NSCompositingOperation::SourceOver, 1.0, true, None) };
        });
    }
    fn width(&mut self, s: &str, size: f32, bold: bool) -> f32 {
        let st = Self::style(size, bold, 0, Align::Left);
        unsafe { NSString::from_str(s).sizeWithAttributes(Some(&st)).width.ceil() as f32 }
    }
}

// 读屏软件（旁白）看到的一个按钮
define_class!(
    #[unsafe(super(NSAccessibilityElement))]
    #[name = "ShibaWowoItem"]
    #[ivars = usize]
    struct Item;

    impl Item {
        #[unsafe(method(accessibilityPerformPress))]
        fn press(&self) -> objc2::runtime::Bool {
            // 旁白在主线程调用
            let Some(v) = (unsafe { VIEW.load(Relaxed).as_ref() }) else { return false.into() };
            v.ivars().borrow_mut().press(*self.ivars());
            v.setNeedsDisplay(true);
            true.into()
        }
    }
);

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "ShibaWowoView"]
    #[ivars = RefCell<Ui>]
    struct View;

    impl View {
        #[unsafe(method(isAccessibilityElement))]
        fn readable(&self) -> bool {
            true
        }
        #[unsafe(method_id(accessibilityRole))]
        fn role(&self) -> Retained<NSString> {
            NSString::from_str("AXGroup")
        }
        #[unsafe(method_id(accessibilityLabel))]
        fn label(&self) -> Retained<NSString> {
            NSString::from_str(ui::title())
        }
        #[unsafe(method_id(accessibilityChildren))]
        fn children(&self) -> Retained<NSArray> {
            self.items()
        }
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }
        #[unsafe(method(acceptsFirstResponder))]
        fn first(&self) -> bool {
            true
        }
        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _: Option<&NSEvent>) -> bool {
            true
        }
        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            let size = self.bounds().size;
            let name = self.effectiveAppearance().name().to_string();
            let mut u = self.ivars().borrow_mut();
            u.dark = name.contains("Dark");
            u.paint(&mut Quartz, size.width as f32, size.height as f32);
        }
        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance(&self) {
            self.setNeedsDisplay(true);
        }
        #[unsafe(method(mouseMoved:))]
        fn moved(&self, e: &NSEvent) {
            self.motion(self.at(e));
        }
        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, e: &NSEvent) {
            self.motion(self.at(e));
        }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _: &NSEvent) {
            self.motion((-1.0, -1.0));
        }
        #[unsafe(method(mouseDown:))]
        fn down(&self, _: &NSEvent) {}
        #[unsafe(method(mouseUp:))]
        fn up(&self, e: &NSEvent) {
            let (x, y) = self.at(e);
            self.ivars().borrow_mut().click(x, y);
            self.setNeedsDisplay(true);
        }
        #[unsafe(method(scrollWheel:))]
        fn wheel(&self, e: &NSEvent) {
            let step = if e.hasPreciseScrollingDeltas() { 1.0 } else { 20.0 };
            self.ivars().borrow_mut().wheel(e.scrollingDeltaY() as f32 * step);
            self.setNeedsDisplay(true);
        }
        #[unsafe(method(keyDown:))]
        fn key(&self, e: &NSEvent) {
            let back = e.modifierFlags().contains(NSEventModifierFlags::Shift);
            let key = match e.keyCode() {
                48 if back => Key::Prev,
                48 | 125 => Key::Next,
                126 => Key::Prev,
                36 | 49 | 76 => Key::Enter,
                53 => Key::Escape,
                96 => Key::Reload,
                _ => return,
            };
            self.ivars().borrow_mut().key(key);
            self.setNeedsDisplay(true);
        }
    }

    unsafe impl NSObjectProtocol for View {}
    unsafe impl NSWindowDelegate for View {
        #[unsafe(method(windowShouldClose:))]
        fn should_close(&self, _: &NSWindow) -> bool {
            self.may_close()
        }
    }
    unsafe impl NSApplicationDelegate for View {
        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn close(&self, _: &NSApplication) -> bool {
            true
        }
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_quit(&self, _: &NSApplication) -> NSApplicationTerminateReply {
            if self.may_close() { NSApplicationTerminateReply::TerminateNow } else { NSApplicationTerminateReply::TerminateCancel }
        }
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _: &NSNotification) {
            #[allow(deprecated)]
            NSApplication::sharedApplication(self.mtm()).activateIgnoringOtherApps(true);
        }
    }
);
impl View {
    fn may_close(&self) -> bool {
        let yes = self.ivars().borrow_mut().close();
        self.setNeedsDisplay(true);
        yes
    }
    fn items(&self) -> Retained<NSArray> {
        let Ok(u) = self.ivars().try_borrow() else { return NSArray::new() };
        // 系统只记住对象的地址，不会替我们保留，所以按钮对象建好后一直重复使用
        thread_local!(static ITEMS: RefCell<Vec<Retained<Item>>> = const { RefCell::new(vec![]) });
        let get = |n: usize| {
            ITEMS.with_borrow_mut(|all| {
                while all.len() <= n {
                    let item = Item::alloc().set_ivars(all.len());
                    all.push(unsafe { msg_send![super(item), init] });
                }
                all[n].clone()
            })
        };
        let one = |(n, h): (usize, &ui::Hit)| -> Retained<AnyObject> {
            let item = get(n);
            let role = NSString::from_str("AXButton");
            let label = NSString::from_str(&h.label);
            let mut r = self.convertRect_toView(area(h.x, h.y, h.w, h.h), None);
            if let Some(w) = self.window() {
                r = w.convertRectToScreen(r);
            }
            unsafe {
                let _: () = msg_send![&item, setAccessibilityRole: &*role];
                let _: () = msg_send![&item, setAccessibilityLabel: &*label];
                let _: () = msg_send![&item, setAccessibilityFrame: r];
                let _: () = msg_send![&item, setAccessibilityParent: self];
                Retained::cast_unchecked(item)
            }
        };
        let list: Vec<_> = u.hits().iter().enumerate().map(one).collect();
        NSArray::from_retained_slice(&list)
    }
    fn at(&self, e: &NSEvent) -> (f32, f32) {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        (p.x as f32, p.y as f32)
    }
    fn motion(&self, (x, y): (f32, f32)) {
        let mut u = self.ivars().borrow_mut();
        if u.motion(x, y) {
            if u.clickable() { NSCursor::pointingHandCursor() } else { NSCursor::arrowCursor() }.set();
            self.setNeedsDisplay(true);
        }
    }
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let frame = area(0.0, 0.0, ui::SIZE.0 as f32, ui::SIZE.1 as f32);
    let view = View::alloc(mtm).set_ivars(RefCell::default());
    let view: Retained<View> = unsafe { msg_send![super(view), initWithFrame: frame] };
    unsafe {
        // 菜单：⌘Q 退出、⌘W 关闭
        let (bar, item, menu) = (NSMenu::new(mtm), NSMenuItem::new(mtm), NSMenu::new(mtm));
        menu.addItemWithTitle_action_keyEquivalent(ns_string!("Close"), Some(sel!(performClose:)), ns_string!("w"));
        menu.addItemWithTitle_action_keyEquivalent(ns_string!("Quit ShibaWowo"), Some(sel!(terminate:)), ns_string!("q"));
        item.setSubmenu(Some(&menu));
        bar.addItem(&item);
        app.setMainMenu(Some(&bar));

        let mask = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable;
        let w = NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), frame, mask, NSBackingStoreType::Buffered, false);
        w.setReleasedWhenClosed(false);
        w.setTitle(&NSString::from_str(ui::title()));
        w.setContentMinSize(NSSize::new(ui::MIN.0 as f64, ui::MIN.1 as f64));
        let track = NSTrackingAreaOptions::MouseMoved | NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveInKeyWindow | NSTrackingAreaOptions::InVisibleRect;
        let owner: &AnyObject = view.as_super().as_super().as_super();
        let t = NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), frame, track, Some(owner), None);
        view.addTrackingArea(&t);
        w.setContentView(Some(&view));
        w.makeFirstResponder(Some(&view));
        w.center();
        w.makeKeyAndOrderFront(None);
        w.setDelegate(Some(ProtocolObject::from_ref(&*view)));
        app.setDelegate(Some(ProtocolObject::from_ref(&*view)));
        VIEW.store(Retained::as_ptr(&view) as *mut View, Relaxed);
        app.run();
    }
}
