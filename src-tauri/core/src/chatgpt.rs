//! Pure parts of ChatGPT sign-in through Codex, kept here so they can be
//! tested anywhere: which models to offer, which sign-in page to open, and
//! taking the program out of OpenAI's package.

use serde_json::{json, Value};
use std::path::Path;

/// Models on the person's plan that can see the screen, best first. Port of
/// `codexModels` in `app/providers.js`.
pub fn models(data: &Value) -> Vec<Value> {
    let has = |m: &Value, what: &str| {
        m["inputModalities"]
            .as_array()
            .is_some_and(|list| list.iter().any(|v| v == what))
    };
    let mut list: Vec<(bool, bool, Value)> = data
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| has(m, "image") && m["hidden"] != true)
        .filter_map(|m| {
            let id = m["model"].as_str()?;
            let audio = has(m, "audio");
            let preferred = m["isDefault"] == true;
            let tiers: Vec<Value> = m["serviceTiers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|t| matches!(t["id"].as_str(), Some("priority" | "ultrafast")))
                .map(|t| json!({ "id": t["id"], "name": t["name"] }))
                .collect();
            Some((
                audio,
                preferred,
                json!({ "id": id, "audio": audio, "preferred": preferred, "tiers": tiers }),
            ))
        })
        .collect();
    list.sort_by_key(|(audio, preferred, _)| (!*audio, !*preferred));
    list.into_iter().map(|(_, _, m)| m).collect()
}

/// Is this where ChatGPT's sign-in should send the person?
pub fn trusted_sign_in(url: &str) -> bool {
    url.strip_prefix("https://auth.openai.com")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || rest.starts_with('?'))
}

/// Take one regular file out of a .tgz and make it runnable. Names in the
/// archive never become paths: everything but `wanted` is skipped. Fails with
/// "changed" when the package doesn't hold it, "failed" when writing fails.
pub fn extract(archive: &Path, wanted: &str, output: &Path) -> Result<(), &'static str> {
    let file = std::fs::File::open(archive).map_err(|_| "failed")?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    for entry in tar.entries().map_err(|_| "changed")? {
        let mut entry = entry.map_err(|_| "changed")?;
        let name = entry.path().map_err(|_| "changed")?;
        if name.to_str() != Some(wanted) || !entry.header().entry_type().is_file() {
            continue;
        }
        let temp = output.with_extension("new");
        let mut out = std::fs::File::create(&temp).map_err(|_| "failed")?;
        std::io::copy(&mut entry, &mut out).map_err(|_| "failed")?;
        drop(out);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755))
                .map_err(|_| "failed")?;
        }
        std::fs::rename(&temp, output).map_err(|_| "failed")?;
        return Ok(());
    }
    Err("changed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_openai_sign_in_pages_are_opened() {
        assert!(trusted_sign_in(
            "https://auth.openai.com/oauth/authorize?x=1"
        ));
        assert!(!trusted_sign_in("https://auth.openai.com.evil.test/"));
        assert!(!trusted_sign_in("https://auth.openai.com@evil.test/"));
        assert!(!trusted_sign_in("http://auth.openai.com/"));
        assert!(!trusted_sign_in(
            "https://example.com/?https://auth.openai.com"
        ));
    }

    #[test]
    fn models_that_see_come_first_by_voice_then_default() {
        let data = json!([
            { "model": "text-only", "inputModalities": ["text"] },
            { "model": "hidden", "inputModalities": ["text", "image"], "hidden": true },
            { "model": "plain", "inputModalities": ["text", "image"] },
            { "model": "default", "inputModalities": ["text", "image"], "isDefault": true,
              "serviceTiers": [{ "id": "priority", "name": "Fast" }, { "id": "flex", "name": "Flex" }] },
            { "model": "hears", "inputModalities": ["text", "image", "audio"] },
            { "inputModalities": ["image"] },
            { "model": "bad", "inputModalities": "image" },
        ]);
        let ids: Vec<_> = models(&data).iter().map(|m| m["id"].clone()).collect();
        assert_eq!(ids, vec!["hears", "default", "plain"]);
        assert_eq!(
            models(&data)[1]["tiers"],
            json!([{ "id": "priority", "name": "Fast" }])
        );
        assert!(models(&json!(null)).is_empty());
    }

    fn package(dir: &Path, files: &[(&str, &[u8], tar::EntryType)]) -> std::path::PathBuf {
        let path = dir.join("p.tgz");
        let gz = flate2::write::GzEncoder::new(
            std::fs::File::create(&path).unwrap(),
            flate2::Compression::fast(),
        );
        let mut builder = tar::Builder::new(gz);
        for (name, data, kind) in files {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(*kind);
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, name, *data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
        path
    }

    #[test]
    fn takes_only_the_program_and_makes_it_runnable() {
        let dir = std::env::temp_dir().join(format!("flash-extract-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wanted = "package/vendor/aarch64-apple-darwin/bin/codex";
        let archive = package(
            &dir,
            &[
                ("package/README.md", b"readme", tar::EntryType::Regular),
                (
                    "package/vendor/aarch64-apple-darwin/bin/codex-other",
                    b"no",
                    tar::EntryType::Regular,
                ),
                (wanted, b"program", tar::EntryType::Regular),
            ],
        );
        let output = dir.join("codex");
        assert_eq!(extract(&archive, wanted, &output), Ok(()));
        assert_eq!(std::fs::read(&output).unwrap(), b"program");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&output).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        // Nothing else from the package lands on disk.
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_package_without_the_program_is_refused() {
        let dir =
            std::env::temp_dir().join(format!("flash-extract-missing-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wanted = "package/vendor/aarch64-apple-darwin/bin/codex";
        // A folder or link with the right name doesn't count.
        let archive = package(
            &dir,
            &[
                (wanted, b"", tar::EntryType::Directory),
                ("package/x", b"x", tar::EntryType::Regular),
            ],
        );
        let output = dir.join("codex");
        assert_eq!(extract(&archive, wanted, &output), Err("changed"));
        assert!(!output.exists());
        std::fs::write(dir.join("junk.tgz"), b"not a package").unwrap();
        assert_eq!(
            extract(&dir.join("junk.tgz"), wanted, &output),
            Err("changed")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
