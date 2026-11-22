//! ExifTool som en långlivad process (`-stay_open`), som R3 mätte: ≥ 117 skrivningar/s per process.
//! Varje kommando avslutas med `-echo4 {fu-done}`, så att felen på stderr kan knytas till rätt kommando.
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};

const DONE: &str = "{fu-done}";

pub struct ExifTool {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    err: BufReader<ChildStderr>,
}

/// `FU_EXIFTOOL`, sedan PATH, sedan standardplatsen för Windows-installationen.
pub fn find() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("FU_EXIFTOOL") {
        return Some(PathBuf::from(p));
    }
    let names: &[&str] = if cfg!(windows) { &["exiftool.exe", "ExifTool.exe"] } else { &["exiftool"] };
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        for n in names {
            if dir.join(n).is_file() {
                return Some(dir.join(n));
            }
        }
    }
    let local = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()).join("Programs").join("ExifTool").join("ExifTool.exe");
    local.is_file().then_some(local)
}

pub struct Output {
    pub stdout: String,
    pub errors: Vec<String>,
}

impl ExifTool {
    pub fn start() -> io::Result<Self> {
        let exe = find().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "ExifTool hittades inte (sätt FU_EXIFTOOL eller installera ExifTool)"))?;
        let mut cmd = Command::new(exe);
        cmd.args(["-stay_open", "True", "-@", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let err = BufReader::new(child.stderr.take().unwrap());
        Ok(ExifTool { child, stdin, out, err })
    }

    /// Kör ett kommando. Argumenten får inte innehålla radbrytningar (de skiljer argumenten åt).
    pub fn run(&mut self, args: &[String]) -> io::Result<Output> {
        let mut buf = String::from("-charset\nfilename=utf8\n");
        for a in args {
            if a.contains('\n') || a.contains('\r') {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "argument med radbrytning"));
            }
            buf.push_str(a);
            buf.push('\n');
        }
        buf.push_str(&format!("-echo4\n{DONE}\n-execute\n"));
        self.stdin.write_all(buf.as_bytes())?;
        self.stdin.flush()?;
        let mut stdout = String::new();
        loop {
            let mut line = String::new();
            if self.out.read_line(&mut line)? == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "ExifTool avslutades"));
            }
            if line.trim_end() == "{ready}" {
                break;
            }
            stdout.push_str(&line);
        }
        let mut errors = vec![];
        loop {
            let mut line = String::new();
            if self.err.read_line(&mut line)? == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "ExifTool avslutades"));
            }
            let l = line.trim_end();
            if l == DONE {
                break;
            }
            if !l.is_empty() {
                errors.push(l.to_string());
            }
        }
        Ok(Output { stdout, errors })
    }
}

impl Drop for ExifTool {
    fn drop(&mut self) {
        let _ = self.stdin.write_all(b"-stay_open\nFalse\n");
        let _ = self.stdin.flush();
        for _ in 0..50 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = self.child.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_and_errors_are_separated_per_command() {
        let Ok(mut et) = ExifTool::start() else {
            eprintln!("ExifTool saknas, testet hoppas över");
            return;
        };
        let v = et.run(&["-ver".into()]).unwrap();
        assert!(v.stdout.trim().parse::<f64>().is_ok(), "{}", v.stdout);
        assert!(v.errors.is_empty());
        let e = et.run(&["finns-inte.jpg".into()]).unwrap();
        assert!(e.errors.iter().any(|l| l.contains("not found") || l.contains("finns-inte")), "{:?}", e.errors);
        let v2 = et.run(&["-ver".into()]).unwrap();
        assert_eq!(v.stdout, v2.stdout, "nästa kommando ska inte få föregående fel");
    }
}
