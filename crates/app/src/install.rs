pub const TASK_NAME: &str = "cuagear";

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// XML Task Scheduler: chạy khi user đăng nhập với quyền thường (LeastPrivilege),
/// không dừng khi dùng pin, không giới hạn thời gian chạy.
pub fn task_xml(exe: &str, user: &str) -> String {
    let exe = xml_escape(exe);
    let user = xml_escape(user);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>cuagear - theo dõi pin ngoại vi và audio nhanh</Description></RegistrationInfo>
  <Triggers>
    <LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
  </Settings>
  <Actions Context="Author">
    <Exec><Command>{exe}</Command></Exec>
  </Actions>
</Task>
"#
    )
}

fn same_dir(a: &str, b: &str) -> bool {
    a.trim()
        .trim_end_matches('\\')
        .eq_ignore_ascii_case(b.trim().trim_end_matches('\\'))
}

pub fn path_with(path: &str, dir: &str) -> Option<String> {
    if path.split(';').any(|p| same_dir(p, dir)) {
        return None;
    }
    let base = path.trim_end_matches(';');
    Some(if base.is_empty() {
        dir.to_string()
    } else {
        format!("{base};{dir}")
    })
}

pub fn path_without(path: &str, dir: &str) -> Option<String> {
    let parts: Vec<&str> = path.split(';').collect();
    let kept: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|p| !same_dir(p, dir))
        .collect();
    (kept.len() != parts.len()).then(|| kept.join(";"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_xml_uses_least_privilege_and_escapes_special_chars() {
        let x = task_xml(r"C:\Users\A&B\cuagear.exe", r"PC\a&b");
        assert!(x.contains(r"<Command>C:\Users\A&amp;B\cuagear.exe</Command>"));
        assert!(x.contains(r"<UserId>PC\a&amp;b</UserId>"));
        assert!(x.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(x.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(x.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
    }

    #[test]
    fn path_add_and_remove_are_case_insensitive() {
        let dir = r"C:\Users\a\AppData\Local\Programs\cuagear";
        assert_eq!(path_with("", dir).as_deref(), Some(dir));
        assert_eq!(path_with(r"C:\bin;", dir), Some(format!(r"C:\bin;{dir}")));
        let upper = format!(r"C:\bin;{}\", dir.to_uppercase());
        assert_eq!(path_with(&upper, dir), None);
        let full = format!(r"C:\bin;{dir};D:\x");
        assert_eq!(path_without(&full, dir).as_deref(), Some(r"C:\bin;D:\x"));
        assert_eq!(path_without(r"C:\bin", dir), None);
    }
}
