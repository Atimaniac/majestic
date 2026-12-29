fn main() {
    let cfg = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", cfg).expect("ui");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/majestic.ico");
    r.set("ProductName", "Majestic");
    r.set("FileDescription", "Majestic");
    r.compile().expect("zasoby");
}
