fn main() {
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=apps.txt");
    // 按 apps.txt 的顺序嵌入 assets/icons/<名称>.png
    let here = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let list = std::fs::read_to_string("apps.txt").unwrap();
    let names = list.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).map(|l| l.split('|').next().unwrap());
    let items: String = names.map(|n| format!("include_bytes!({:?}),", format!("{here}/assets/icons/{n}.png"))).collect();
    let out = std::env::var("OUT_DIR").unwrap() + "/icons.rs";
    std::fs::write(out, format!("pub static ICONS: &[&[u8]] = &[{items}];")).unwrap();
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/app.rc", embed_resource::NONE).manifest_required().unwrap();
    }
}
