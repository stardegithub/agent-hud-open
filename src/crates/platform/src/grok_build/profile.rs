//! Select one local desktop profile. Backend names only identify directories.
use sha2::{Digest, Sha256};
use std::{
    env,
    path::{Component, Path, PathBuf, Prefix},
};

pub fn daemon_dir(home: &Path) -> Option<PathBuf> {
    let custom = env::var_os("MOLTEN_GLASS_DAEMON_DIR").map(PathBuf::from);
    let channel = env::var("MOLTEN_GLASS_HOST_DATA_FOLDER_NAME");
    let backend = env::var("MOLTEN_GLASS_BACKEND_URL");
    resolve(
        home,
        custom.as_deref(),
        channel.as_deref().unwrap_or_default(),
        backend.as_deref().unwrap_or_default(),
    )
}

fn resolve(home: &Path, custom: Option<&Path>, channel: &str, backend: &str) -> Option<PathBuf> {
    let dir = if let Some(path) = custom {
        path.to_owned()
    } else {
        let channel = match channel {
            ".cursor" => "",
            name => name
                .strip_prefix(".cursor-")
                .or_else(|| name.strip_prefix('.'))
                .unwrap_or(name),
        };
        let mut folder = String::from("agent-host-daemon");
        if !channel.is_empty() {
            folder.push('-');
            folder.extend(channel.chars().map(|ch| {
                if ch.is_ascii_alphanumeric() || "._-".contains(ch) {
                    ch
                } else {
                    '_'
                }
            }));
        }
        let mut dir = home.join(".grok").join(folder);
        let backend = backend.trim().trim_end_matches('/');
        // The desktop stores its default backend directly in the profile.
        if !backend.is_empty() && backend != "https://api2.cursor.sh" {
            let hash = format!("{:x}", Sha256::digest(backend.as_bytes()));
            dir = dir.join("backends").join(&hash[..16]);
        }
        dir
    };
    let Component::Prefix(prefix) = dir.components().next()? else {
        return None;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_))
        || !dir.is_absolute()
        || dir.components().any(|c| c == Component::ParentDir)
    {
        return None;
    }
    Some(dir.components().collect())
}

#[test]
fn uses_only_the_requested_local_profile() {
    let home = env::temp_dir();
    let standard = home.join(".grok").join("agent-host-daemon");
    assert_eq!(resolve(&home, None, ".cursor", ""), Some(standard));
    let custom = home.join("custom profile");
    assert_eq!(
        resolve(&home, Some(&custom), ".cursor-dev", "test"),
        Some(custom.clone())
    );
    assert!(resolve(&home, Some(Path::new("relative")), "", "").is_none());
    assert!(resolve(&home, Some(Path::new(r"\\host\share")), "", "").is_none());
    let backend = resolve(&home, None, ".cursor-dev", "test/").unwrap();
    assert_eq!(
        backend,
        home.join(".grok/agent-host-daemon-dev/backends/9f86d081884c7d65")
    );
}
