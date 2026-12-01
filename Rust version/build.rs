use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/app.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_manifest_file("app.manifest");

        let local_ico = Path::new("assets/app.ico");
        let py_ico = Path::new("../Python version/assets/app.ico");
        if local_ico.exists() {
            res.set_icon("assets/app.ico");
        } else if py_ico.exists() {
            res.set_icon("../Python version/assets/app.ico");
        }

        if let Err(err) = res.compile() {
            println!("cargo:warning=winresource compile skipped: {err}");
        }
    }
}
