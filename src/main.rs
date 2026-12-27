#![windows_subsystem = "windows"]
mod app;
mod catalog;
mod i18n;
mod net;
#[cfg(windows)]
mod reader;
mod ui;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod sys;
#[cfg(target_os = "macos")]
#[path = "mac.rs"]
mod sys;
#[cfg(windows)]
mod win;
#[cfg(windows)]
use win as sys;

fn language_file() -> std::path::PathBuf {
    sys::data_dir().join("language.txt")
}
fn saved_language() -> Option<usize> {
    i18n::pick(std::fs::read_to_string(language_file()).ok()?.trim())
}
/// None 表示跟随系统。
fn set_language(l: Option<usize>) {
    let _ = match l {
        Some(i) => std::fs::create_dir_all(sys::data_dir()).and_then(|_| std::fs::write(language_file(), i18n::LANGS[i].0)),
        None => std::fs::remove_file(language_file()),
    };
    i18n::set(l.or_else(system_language).unwrap_or(0));
}
/// 按系统的语言顺序，取第一个我们有的。
fn system_language() -> Option<usize> {
    sys::languages().iter().find_map(|l| i18n::pick(l))
}

fn main() {
    i18n::set(saved_language().or_else(system_language).unwrap_or(0));
    let args: Vec<String> = std::env::args().skip(1).collect();
    // 从访达打开时，旧系统会带上 -psn 参数。
    // --updated：刚更新完自己，旧的那个还在退出，不能当成重复打开
    let updated = args.first().is_some_and(|a| a == "--updated");
    if updated || args.is_empty() || args[0].starts_with("-psn") {
        if !updated && sys::already_open() {
            return;
        }
        app::PATIENT.store(true, std::sync::atomic::Ordering::Relaxed);
        std::thread::spawn(app::start);
        sys::run();
        return;
    }
    sys::console();
    std::process::exit(match command(&args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    });
}

/// 命令行：list | install <名称> [版本] | uninstall <名称> | update（更新 ShibaWowo 自己）
fn command(args: &[String]) -> Result<(), String> {
    let find = || {
        let name = args.get(1).ok_or("name?")?;
        let s = app::state();
        let i = s.apps.iter().position(|a| a.def.name.eq_ignore_ascii_case(name)).ok_or(format!("{name}?"))?;
        Ok::<_, String>((i, s.apps[i].releases.clone()))
    };
    let need = || {
        app::start();
        if let Some(e) = &app::state().error {
            eprintln!("{}", e.text());
        }
    };
    match args[0].as_str() {
        "list" => {
            need();
            app::state().apps.iter().filter(|a| a.visible()).for_each(|a| println!("{}", ui::describe(a)));
            Ok(())
        }
        "install" => {
            need();
            let (i, list) = find()?;
            let r = match args.get(2) {
                Some(v) => list.iter().find(|r| r.version == *v),
                None => catalog::latest(&list),
            };
            let r = r.ok_or_else(|| app::E::None.text())?;
            println!("{} {}", catalog::file_name(&r.url), r.sha);
            app::install(i, r.clone()).map_err(|e| e.text())
        }
        "uninstall" => {
            need();
            app::uninstall(find()?.0).map_err(|e| e.text())
        }
        "update" => {
            need();
            app::refresh(); // 缓存里不记自己的新版本
            app::update_self().map_err(|e| e.text())
        }
        _ => {
            println!("ShibaWowo {}\nshibawowo list\nshibawowo install <name> [version]\nshibawowo uninstall <name>\nshibawowo update", app::VERSION);
            Ok(())
        }
    }
}
