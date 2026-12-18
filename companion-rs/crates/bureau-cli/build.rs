//! Windows version info on bureau.exe: a named, versioned exe looks less like malware to
//! antivirus heuristics than an anonymous one (see main's 9520e96 for the Python exes).

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = env!("CARGO_PKG_VERSION");
    let mut res = winresource::WindowsResource::new();
    res.set("CompanyName", "Bureau")
        .set("ProductName", "Bureau")
        .set("FileDescription", "Bureau companion (command line)")
        .set("InternalName", "bureau")
        .set("OriginalFilename", "bureau.exe")
        .set("LegalCopyright", "MIT License")
        .set("ProductVersion", version)
        .set("FileVersion", version);
    res.compile().expect("compile the Windows version resource");
}
