// Embute o ícone e os dados de versão no .exe do Windows.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon/corrosion.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon/corrosion.ico");
        res.set("ProductName", "Corrosion");
        res.set("FileDescription", "Corrosion: pedaleira e amp para instrumentos");
        res.set("CompanyName", "Gustavo Verneck");
        if let Err(e) = res.compile() {
            println!("cargo:warning=sem ícone no .exe: {e}");
        }
    }
}
