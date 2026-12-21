fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("icons/icon.ico").set("ProductName", "Record Player").set("FileDescription", "Record Player");
    resource.compile().expect("icon");
}
