// Länkar LibRaw statiskt från vcpkg (triplet x64-windows-static-md, byggd med openmp och dng-lossy).
// shortcut: bara Windows; macOS/Linux får egen triplet och libraw_open_file i stället för open_wfile.
fn main() {
    let root = std::env::var("VCPKG_ROOT").unwrap_or_else(|_| "C:/dev/vcpkg".into());
    let inst = format!("{root}/installed/x64-windows-static-md");
    println!("cargo:rerun-if-env-changed=VCPKG_ROOT");
    println!("cargo:rerun-if-changed=src/rawmeta.c");
    println!("cargo:rerun-if-changed=src/jpeg.c");
    cc::Build::new().file("src/rawmeta.c").file("src/jpeg.c").include(format!("{inst}/include")).compile("fushim");
    println!("cargo:rustc-link-search=native={inst}/lib");
    for lib in ["raw_r", "lcms2", "jasper", "jpeg", "libzs"] {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    println!("cargo:rustc-link-lib=dylib=ws2_32");
}
