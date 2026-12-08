//! Det egna bygget har ingen uppdaterare (den publika versionen skulle ersätta det). I stället letar det
//! efter en nyare installationsfil i en mapp som användaren pekat ut.
use std::path::{Path, PathBuf};

fn version(s: &str) -> Option<[u32; 3]> {
    let mut p = s.split('.').map(|n| n.parse().ok());
    let v = [p.next()??, p.next()??, p.next()??];
    p.next().is_none().then_some(v)
}

/// Den nyaste `Urval_<version>_x64-faces-setup.exe` i mappen, om den är nyare än `current`.
pub fn newer(dir: &Path, current: &str) -> Result<Option<(String, PathBuf)>, String> {
    let have = version(current).ok_or_else(|| format!("okänd version: {current}"))?;
    let fail = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut best: Option<([u32; 3], PathBuf)> = None;
    for entry in std::fs::read_dir(dir).map_err(fail)? {
        let path = entry.map_err(fail)?.path();
        let found = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("Urval_")?.strip_suffix("_x64-faces-setup.exe")).and_then(version);
        if let Some(v) = found.filter(|v| *v > have && best.as_ref().map_or(true, |b| *v > b.0)) {
            best = Some((v, path));
        }
    }
    Ok(best.map(|([a, b, c], p)| (format!("{a}.{b}.{c}"), p)))
}

#[cfg(test)]
mod tests {
    use super::newer;

    #[test]
    fn only_a_newer_faces_installer_counts_and_versions_are_numbers() {
        let d = std::env::temp_dir().join(format!("fu-installer-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for name in ["Urval_0.4.9_x64-faces-setup.exe", "Urval_0.4.46_x64-faces-setup.exe", "Urval_0.4.100_x64-faces-setup.exe", "Urval_0.9.0_x64-setup.exe", "anteckning.txt"] {
            std::fs::write(d.join(name), b"").unwrap();
        }
        assert_eq!(newer(&d, "0.4.46").unwrap().map(|f| f.0).as_deref(), Some("0.4.100"));
        assert_eq!(newer(&d, "0.4.100").unwrap(), None);
        std::fs::remove_dir_all(&d).unwrap();
        assert!(newer(&d, "0.4.46").is_err(), "en mapp som inte finns ska ge ett fel, inte \"senaste versionen\"");
    }
}
