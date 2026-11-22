// Länkar LibRaw statiskt från vcpkg (triplet x64-windows-static-md).
// shortcut: bara Windows; macOS/Linux får egen triplet (x64-osx / x64-linux) när spiken körs där.
fn main() {
    let root = std::env::var("VCPKG_ROOT").unwrap_or_else(|_| "C:/dev/vcpkg".into());
    println!("cargo:rerun-if-env-changed=VCPKG_ROOT");
    println!("cargo:rustc-link-search=native={root}/installed/x64-windows-static-md/lib");
    println!("cargo:rerun-if-changed=src/shim.c");
    cc::Build::new().file("src/shim.c").include(format!("{root}/installed/x64-windows-static-md/include")).compile("fushim");
    for lib in ["raw_r", "lcms2", "jasper", "jpeg", "libzs"] {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    println!("cargo:rustc-link-lib=dylib=ws2_32");
    tauri_build::build()
}
