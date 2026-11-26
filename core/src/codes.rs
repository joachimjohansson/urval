//! Kodersättningar som i Photo Mechanic: `\kod\` i en text byts mot kodens text, t.ex. `\10\` mot ett spelarnamn.
//! Listan är en textfil med en kod per rad, kod och text skilda med tabb (Photo Mechanics format, så att en befintlig
//! fil kan läsas in som den är) eller `=`. Rader som börjar med `#` är kommentarer. En okänd kod lämnas som den står.
//! shortcut: bara textens första kolumn används; Photo Mechanics `\kod#2\` för fler kolumner saknas.
use std::collections::HashMap;
use std::path::PathBuf;

/// `%APPDATA%\se.urval.app\kodersättningar.txt`, eller `FU_CODES` (en filsökväg, för testerna).
pub fn path() -> PathBuf {
    crate::profile::config_dir("FU_CODES", "kodersättningar.txt")
}

pub fn load_text() -> String {
    std::fs::read_to_string(path()).unwrap_or_default()
}

pub fn save_text(text: &str) -> Result<(), String> {
    let p = path();
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))
}

/// Läser en kodfil från Photo Mechanic eller annat program: UTF-16 (med BOM), UTF-8 eller Windows-1252.
pub fn read_file(p: &std::path::Path) -> Result<String, String> {
    let b = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if let Some(rest) = b.strip_prefix(&[0xFF, 0xFE]) {
        let w: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return Ok(String::from_utf16_lossy(&w));
    }
    let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&b);
    // Latin-1 som reserv: Windows-1252 skiljer sig bara i 0x80–0x9F, som sällan förekommer i namn.
    Ok(String::from_utf8(b.to_vec()).unwrap_or_else(|_| b.iter().map(|&c| c as char).collect()))
}

pub fn parse(text: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for line in text.lines().map(|l| l.trim_end_matches('\r')) {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('\t').or_else(|| line.split_once('=')) {
            let v = v.split('\t').next().unwrap_or("").trim();
            if !k.trim().is_empty() {
                m.insert(k.trim().to_string(), v.to_string());
            }
        }
    }
    m
}

/// Byter `\kod\` mot kodens text. En okänd kod och ett ensamt `\` lämnas orörda.
pub fn expand(s: &str, codes: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('\\').and_then(|j| codes.get(&after[..j]).map(|v| (j, v))) {
            Some((j, v)) => {
                out.push_str(v);
                rest = &after[j + 1..];
            }
            None => {
                out.push('\\');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_from_photo_mechanic_format_expand_in_text() {
        let c = parse("# Lag\n10\tZlatan Ibrahimović\tanfallare\nMFF=Malmö FF\r\n\nskräp utan avskiljare\n");
        assert_eq!(c.len(), 2);
        assert_eq!(expand(r"\10\ gör 1–0 för \MFF\.", &c), "Zlatan Ibrahimović gör 1–0 för Malmö FF.");
        assert_eq!(expand(r"\99\ och C:\mapp\ och \", &c), r"\99\ och C:\mapp\ och \", "okänt lämnas orört");
        assert_eq!(expand(r"\x\10\", &c), r"\xZlatan Ibrahimović", "en okänd kod före en känd");
    }
}
