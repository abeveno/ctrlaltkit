fn main() {
    println!("cargo:rerun-if-changed=../../assets/ApplicationIcon.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("../../assets/ApplicationIcon.ico");
        resource.set("FileDescription", "Ctrl-Alt-Kit");
        resource.set("ProductName", "Ctrl-Alt-Kit");
        resource.compile().expect("biên dịch tài nguyên Windows");
        // Chỉ tìm DLL gắn sẵn trong System32, không tìm cạnh file exe (0x800 = LOAD_LIBRARY_SEARCH_SYSTEM32).
        if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "msvc") {
            println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        }
    }
}
