//! Only recognize encoded commands that round-trip through our Windows handler.
use super::{windows_hook_handler_with_data_dir, OUTPUT};

pub(super) fn matches(command: &str, script: &str) -> bool {
    let Some(invocation) = script.strip_prefix(OUTPUT) else {
        return false;
    };
    let Some((flag, source, path, data_dir)) = arguments(invocation) else {
        return false;
    };
    flag.ends_with("-hook")
        && windows_hook_handler_with_data_dir(source, flag, &path, data_dir.as_deref())
            .is_ok_and(|handler| handler["commandWindows"] == command)
}

fn arguments(invocation: &str) -> Option<(&str, &str, String, Option<String>)> {
    let prefix = format!("$env:{}=", crate::DATA_DIR_VARIABLE);
    let (call, data_dir) = if let Some(value) = invocation.strip_prefix(&prefix) {
        let (dir, rest) = literal(value)?;
        (rest.strip_prefix("; ")?, Some(dir))
    } else {
        (invocation, None)
    };
    let (path, rest) = literal(call.strip_prefix("& ")?)?;
    let (flag, source) = rest.strip_prefix(' ')?.split_once(' ')?;
    Some((flag, source, path, data_dir))
}

/// A quote inside a PowerShell single-quoted path is doubled.
fn literal(input: &str) -> Option<(String, &str)> {
    let mut chars = input.strip_prefix('\'')?.chars();
    let mut path = String::new();
    while let Some(ch) = chars.next() {
        if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            if !chars.as_str().starts_with(ch) {
                return (ch == '\'').then_some((path, chars.as_str()));
            }
            chars.next();
        }
        path.push(ch);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::{powershell_script, OUTPUT, RUN};
    use base64::Engine;

    #[test]
    fn a_matching_suffix_does_not_make_another_script_ours() {
        for body in [
            "Write-Output ignored; & 'hud.exe' --permission-hook codex",
            "$env:OTHER='dir'; & 'hud.exe' --permission-hook codex",
            "& 'hud.exe' --permission-hook codex; & 'hud.exe' --permission-hook codex",
        ] {
            let bytes: Vec<_> = format!("{OUTPUT}{body}")
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
            assert!(powershell_script(&format!("{RUN}{encoded}")).is_none());
        }
    }
}
