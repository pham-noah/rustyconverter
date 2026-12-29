//! Embeds `rustyconverter.rc` (the app icon, id 1, and the version info) into `rustyconverter.exe`,
//! the way rustyfiles embeds its own: Windows shows the icon in Explorer and the taskbar, and the
//! version follows Cargo.toml instead of a second hand-kept copy.

fn main() {
    println!("cargo:rerun-if-changed=rustyconverter.rc");
    println!("cargo:rerun-if-changed=assets/rustyconverter.ico");

    let version = env!("CARGO_PKG_VERSION");
    let numbers = version
        .split('.')
        .map(|p| p.parse::<u32>().unwrap_or(0).to_string())
        .chain(std::iter::repeat("0".to_string()))
        .take(4)
        .collect::<Vec<_>>()
        .join(",");

    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let ico_abs = manifest.join("assets").join("rustyconverter.ico");
    let text = std::fs::read_to_string(manifest.join("rustyconverter.rc")).expect("read rustyconverter.rc");
    let text = text
        .replace("assets/rustyconverter.ico", &ico_abs.to_string_lossy().replace('\\', "/"))
        .replace("0,1,0,0", &numbers)
        .replace("\"0.1.0\"", &format!("\"{version}\""));

    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    let copy = std::path::Path::new(&out).join("rustyconverter.rc");
    std::fs::write(&copy, text).expect("write .rc copy");
    embed_resource::compile_for(&copy, ["rustyconverter"], embed_resource::NONE)
        .manifest_optional()
        .expect("embed resources");
}
