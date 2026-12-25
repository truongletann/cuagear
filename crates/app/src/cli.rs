use lexopt::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Run { debug: bool },
    Install,
    Uninstall { all: bool },
    Update { check: bool },
    Probe,
    Help,
    Version,
}

pub fn parse_from<I, S>(args: I) -> Result<Command, String>
where
    I: IntoIterator<Item = S>,
    S: Into<std::ffi::OsString>,
{
    let mut parser = lexopt::Parser::from_args(args);
    let mut subcmd: Option<String> = None;
    let mut debug = false;
    let mut all = false;
    let mut check = false;

    while let Some(arg) = parser.next().map_err(|e| e.to_string())? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help),
            Short('V') | Long("version") => return Ok(Command::Version),
            Long("debug") => debug = true,
            Long("all") => all = true,
            Long("check") => check = true,
            Value(val) if subcmd.is_none() => {
                subcmd = Some(val.string().map_err(|e| e.to_string())?);
            }
            other => return Err(format!("tham số không hợp lệ: {}", other.unexpected())),
        }
    }

    match subcmd.as_deref() {
        None => Ok(Command::Run { debug }),
        Some("install") => Ok(Command::Install),
        Some("uninstall") => Ok(Command::Uninstall { all }),
        Some("update") => Ok(Command::Update { check }),
        Some("probe") => Ok(Command::Probe),
        Some(other) => Err(format!("lệnh không hợp lệ: {other}")),
    }
}

pub fn parse() -> Result<Command, String> {
    parse_from(std::env::args_os().skip(1))
}

pub fn help_text() -> &'static str {
    "cuagear — Xem pin ngoại vi, Bluetooth & Audio nhanh trên Windows tray

Cách dùng:
  cuagear                   Chạy nền trên khay hệ thống
  cuagear --debug           Chạy kèm log chi tiết ra terminal
  cuagear probe             Quét phần cứng (G703, MonsGeek M1W, BT, Audio)
  cuagear install           Cài vào %LOCALAPPDATA%\\Programs\\cuagear và tự khởi động
  cuagear uninstall [--all] Gỡ cài đặt (--all xóa luôn %APPDATA%\\cuagear)
  cuagear update [--check]  Kiểm tra / cập nhật bản mới có chữ ký Ed25519
  cuagear --version         In phiên bản
"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_subcommands_and_flags() {
        assert_eq!(parse_from(["--debug"]).unwrap(), Command::Run { debug: true });
        assert_eq!(
            parse_from(Vec::<&str>::new()).unwrap(),
            Command::Run { debug: false }
        );
        assert_eq!(parse_from(["install"]).unwrap(), Command::Install);
        assert_eq!(
            parse_from(["uninstall"]).unwrap(),
            Command::Uninstall { all: false }
        );
        assert_eq!(
            parse_from(["uninstall", "--all"]).unwrap(),
            Command::Uninstall { all: true }
        );
        assert_eq!(
            parse_from(["update"]).unwrap(),
            Command::Update { check: false }
        );
        assert_eq!(
            parse_from(["update", "--check"]).unwrap(),
            Command::Update { check: true }
        );
        assert_eq!(parse_from(["probe"]).unwrap(), Command::Probe);
        assert_eq!(parse_from(["--help"]).unwrap(), Command::Help);
        assert_eq!(parse_from(["--version"]).unwrap(), Command::Version);
        assert!(parse_from(["unknown"]).is_err());
    }
}
