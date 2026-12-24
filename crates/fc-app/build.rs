fn main() {
    println!("cargo:rerun-if-changed=../../assets/ApplicationIcon.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("../../assets/ApplicationIcon.ico");
        resource.set("FileDescription", "Ctrl-Alt-Kit");
        resource.set("ProductName", "Ctrl-Alt-Kit");
        resource.compile().expect("biên dịch tài nguyên Windows");
    }
}
