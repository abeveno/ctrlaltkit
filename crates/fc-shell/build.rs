fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut resource = winresource::WindowsResource::new();
        resource.set("FileDescription", "Ctrl-Alt-Kit context menu");
        resource.set("ProductName", "Ctrl-Alt-Kit");
        resource.compile().expect("biên dịch tài nguyên Windows");
    }
}
