fn main() {
    for file in ["assets/app.rc", "assets/app.ico", "assets/app.manifest"] {
        println!("cargo:rerun-if-changed={file}");
    }
    let compiled = embed_resource::compile("assets/app.rc", embed_resource::NONE);
    // Release builds use MSVC; other toolchains may lack a resource compiler.
    let result = if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        compiled.manifest_required()
    } else {
        compiled.manifest_optional()
    };
    if let Err(error) = result {
        panic!("Could not embed the application icon and manifest: {error}");
    }
}
