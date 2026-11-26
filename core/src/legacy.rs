//! Flytt från det gamla namnet Fotourval (före 2026-11-27): jobbets katalogmapp, programmets mappar och
//! nyckelringen. Allt flyttas bara när det nya inte redan finns, så flytten kan köras hur ofta som helst.
//! shortcut: kan tas bort när inga jobb eller installationer från tiden före namnbytet finns kvar.
use std::path::Path;

/// Programmets mapp under `%APPDATA%` och `%LOCALAPPDATA%` (samma namn som Tauri använder för webbvyns data).
pub const APP_DIR: &str = "se.urval.app";
const OLD_KEYRING: &str = "Fotourval";

/// Flyttar `old` till `new`: hela mappen om `new` saknas, annars varje del som saknas i `new`. `old` tas bort
/// när den blivit tom. Fel lämnar det gamla kvar, så att inget går förlorat.
pub fn move_into(old: &Path, new: &Path) {
    if !old.is_dir() {
        return;
    }
    if !new.exists() {
        if std::fs::rename(old, new).is_ok() {
            return;
        }
        let _ = std::fs::create_dir_all(new);
    }
    for e in std::fs::read_dir(old).into_iter().flatten().flatten() {
        let to = new.join(e.file_name());
        if !to.exists() {
            let _ = std::fs::rename(e.path(), to);
        }
    }
    let _ = std::fs::remove_dir(old); // bara om den är tom
}

/// Flyttar programmets gamla mappar (`Fotourval` och webbvyns `se.fotourval.app`) till `se.urval.app`.
pub fn migrate_app_dirs() {
    for var in ["APPDATA", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(var).map(std::path::PathBuf::from) {
            for old in ["Fotourval", "se.fotourval.app"] {
                move_into(&base.join(old), &base.join(APP_DIR));
            }
        }
    }
}

/// Posten i nyckelringen för `user`. En hemlighet som bara finns under det gamla namnet flyttas först.
pub fn keyring_entry(user: &str) -> Result<keyring::Entry, String> {
    let err = |e: keyring::Error| format!("nyckelringen: {e}");
    let e = keyring::Entry::new("Urval", user).map_err(err)?;
    if let Err(keyring::Error::NoEntry) = e.get_password() {
        let old = keyring::Entry::new(OLD_KEYRING, user).map_err(err)?;
        if let Ok(p) = old.get_password() {
            e.set_password(&p).map_err(err)?;
            let _ = old.delete_credential();
        }
    }
    Ok(e)
}

#[cfg(test)]
mod tests {
    #[test]
    fn move_into_merges_and_keeps_what_exists() {
        let d = std::env::temp_dir().join(format!("fu-legacy-{}", std::process::id()));
        let (old, new) = (d.join("gammal"), d.join("ny"));
        std::fs::create_dir_all(old.join("a")).unwrap();
        std::fs::write(old.join("b.txt"), "gammal").unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("b.txt"), "ny").unwrap();
        super::move_into(&old, &new);
        assert!(new.join("a").is_dir(), "det som saknas flyttas");
        assert_eq!(std::fs::read_to_string(new.join("b.txt")).unwrap(), "ny", "det som finns skrivs inte över");
        assert!(old.join("b.txt").is_file(), "det som inte kunde flyttas ligger kvar");
        std::fs::remove_dir_all(&d).ok();
    }
}
