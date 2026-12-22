fn main() {
    // Icon, version and manifest of Kass.exe (Windows only).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("kass.rc", embed_resource::NONE).manifest_required().unwrap();
    }
}
