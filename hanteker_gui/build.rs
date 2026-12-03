fn main() {
    // The icon of the program file, which Windows shows wherever there is no
    // window to ask: it has to be among the resources of the file.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile()
            .expect("can not put the icon into the program file");
    }
}
