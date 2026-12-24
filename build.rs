fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).unwrap();
    // Το εικονίδιο του mydata-classifier (static/app.ico) στο ίδιο το .exe.
    println!("cargo:rerun-if-changed=ui/app.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        winresource::WindowsResource::new().set_icon("ui/app.ico").compile().unwrap();
    }
}
