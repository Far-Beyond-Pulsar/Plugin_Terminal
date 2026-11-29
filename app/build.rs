fn main() {
    #[cfg(target_os = "windows")]
    {
        // The engine's icon, from the Pulsar-Native workspace this builds in.
        const ICON: &str = "../../../../assets/images/logo_sqrkl.ico";
        println!("cargo:rerun-if-changed={ICON}");
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon(ICON)
            .set("FileDescription", "Pulsar Terminal")
            .set("ProductName", "Pulsar Terminal");
        if let Err(error) = resource.compile() {
            println!("cargo:warning=no icon in the executable: {error}");
        }
    }
}
