//! The login in the Mac's keychain, through macOS's own `security`.
//!
//! macOS ties an entry to the build that wrote it. The app has no Apple
//! certificate, so each update would ask for the user's password.
//! `security` stays the same program.

use std::io::Write as _;
use std::process::{Command, Stdio};

const TOOL: &str = "/usr/bin/security";
/// Not the `twitch` of the first builds: that entry would ask for the password.
const ACCOUNT: &str = "twitch-login";
/// `security` exits with it when there is no such entry.
const NOT_FOUND: i32 = 44;

pub fn read(service: &str) -> Result<Option<String>, String> {
    let out = Command::new(TOOL)
        .args(["find-generic-password", "-s", service, "-a", ACCOUNT, "-w"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    match out.status.code() {
        Some(0) => Ok(String::from_utf8(out.stdout).ok().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty())),
        Some(NOT_FOUND) => Ok(None),
        code => Err(format!("security: {code:?}")),
    }
}

pub fn write(service: &str, token: &str) -> Result<(), String> {
    // It goes in a command line that `security` parses.
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("not a Twitch token".to_owned());
    }
    // Through its input: any program can read another's arguments.
    let mut tool = Command::new(TOOL)
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let sent = tool.stdin.take().map_or(Ok(()), |mut input| {
        writeln!(input, "add-generic-password -U -s {service} -a {ACCOUNT} -w {token}")
    });
    let status = tool.wait().map_err(|e| e.to_string())?;
    sent.map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err(format!("security: {:?}", status.code())) }
}

pub fn delete(service: &str) -> Result<(), String> {
    let status = Command::new(TOOL)
        .args(["delete-generic-password", "-s", service, "-a", ACCOUNT])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    match status.code() {
        Some(0 | NOT_FOUND) => Ok(()),
        code => Err(format!("security: {code:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{delete, read, write};

    #[test]
    #[ignore = "writes an entry of its own to the keychain"]
    fn keeps_the_login() {
        let service = "com.kernoeb.secousse.unit-test";
        write(service, "abc123").unwrap();
        write(service, "def456").unwrap();
        assert_eq!(read(service).unwrap().as_deref(), Some("def456"));
        delete(service).unwrap();
        assert_eq!(read(service), Ok(None));
        delete(service).unwrap();
    }

    #[test]
    fn refuses_what_is_not_a_token() {
        for bad in ["", "a b", "a\nb", "a\"b"] {
            assert!(write("com.kernoeb.secousse.unit-test", bad).is_err());
        }
    }
}
