//! smoolyctl — talk to the running daemon.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

const USAGE: &str = "\
usage: smoolyctl <command>

  status     what the daemon is doing right now
  toggle     pause / resume smoothing
  pause      stop transforming input (buttons and wheel go native)
  resume     start again
  reload     re-read ~/.config/smooly/config.toml
  devices    which mice are grabbed
";

fn socket_path() -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(dir).join("smoolyd.sock")
}

fn main() -> std::process::ExitCode {
    let Some(cmd) = std::env::args().nth(1) else {
        eprint!("{USAGE}");
        return std::process::ExitCode::from(2);
    };
    if cmd == "--help" || cmd == "-h" {
        print!("{USAGE}");
        return std::process::ExitCode::SUCCESS;
    }

    let path = socket_path();
    let mut sock = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "smoolyctl: cannot reach smoolyd at {} ({e})\n\
                 is it running?  systemctl --user status smooly",
                path.display()
            );
            return std::process::ExitCode::FAILURE;
        }
    };

    if let Err(e) = writeln!(sock, "{cmd}").and_then(|()| sock.flush()) {
        eprintln!("smoolyctl: {e}");
        return std::process::ExitCode::FAILURE;
    }
    let mut reply = String::new();
    if let Err(e) = sock.read_to_string(&mut reply) {
        eprintln!("smoolyctl: {e}");
        return std::process::ExitCode::FAILURE;
    }
    let reply = reply.trim_end();
    println!("{reply}");
    if reply.starts_with("error:") {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}
