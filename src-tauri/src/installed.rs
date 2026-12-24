//! The apps on this Mac, by the names in the Applications folders. Speech
//! recognition gets them as hints, and the person can open them by name. The
//! list stays on this Mac.

use std::path::{Path, PathBuf};

/// The person's own apps come first, because there is room for 100 hints.
fn folders() -> Vec<PathBuf> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    let own = dirs::home_dir().map(|home| home.join("Applications"));
    own.into_iter()
        .chain(["/Applications", "/System/Applications"].map(PathBuf::from))
        .collect()
}

/// Apps in one folder, and in the folders right inside it, such as Utilities.
fn scan(folder: &Path, deeper: bool, found: &mut Vec<(String, PathBuf)>) {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    for path in paths {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if let Some(name) = name.strip_suffix(".app") {
            if (1..=60).contains(&name.chars().count()) && !name.chars().any(char::is_control) {
                found.push((name.to_string(), path.clone()));
            }
        } else if deeper && path.is_dir() {
            scan(&path, false, found);
        }
    }
}

fn apps() -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    for folder in folders() {
        scan(&folder, true, &mut found);
    }
    found
}

pub fn names() -> Vec<String> {
    apps().into_iter().map(|(name, _)| name).collect()
}

/// Where the app with exactly this name is.
pub fn path(name: &str) -> Option<PathBuf> {
    apps().into_iter().find(|(n, _)| n == name).map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_apps_and_nothing_inside_them() {
        let root = std::env::temp_dir().join(format!("flash-apps-{}", std::process::id()));
        for folder in [
            "Cursor.app/Contents/Helper.app",
            "Utilities/Terminal.app",
            "Deep/Deeper/Hidden.app",
            ".Trash.app",
            "Notes",
        ] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let mut found = Vec::new();
        scan(&root, true, &mut found);
        std::fs::remove_dir_all(&root).unwrap();
        let names: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Cursor", "Terminal"]);
        scan(&root.join("missing"), true, &mut found);
        assert_eq!(found.len(), 2);
    }
}
