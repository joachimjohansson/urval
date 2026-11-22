// Kärnan länkar LibRaw och libjpeg byggda för dynamisk CRT (vcpkg x64-windows-static-md),
// så Tauris statiska vcruntime måste vara avstängd.
fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(tauri_build::WindowsAttributes::new().static_vc_runtime(false)))
        .expect("tauri-build misslyckades");
}
