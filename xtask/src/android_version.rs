//! The Android app's version, kept in step with the desktop's.
//!
//! Desktop and Android ship on the same tag `vX.Y.Z` (the APK is one more asset of the release), so
//! `cargo xtask version set` also writes `versionName` in `android/app/build.gradle.kts` (the same
//! X.Y.Z) and raises `versionCode` by one: Android only installs an update whose code is higher.

/// The Android app's Gradle file, relative to the repo root.
pub const GRADLE: &str = "android/app/build.gradle.kts";

/// The `versionName = "…"` and `versionCode = N` values of the Gradle file.
pub fn read(gradle: &str) -> Result<(String, u32), String> {
    let (_, name_line) = find_line(gradle, "versionName")?;
    let (_, code_line) = find_line(gradle, "versionCode")?;
    let name = value_of(name_line).trim_matches('"').to_string();
    let code = value_of(code_line).parse::<u32>().map_err(|_| format!("{GRADLE}: versionCode `{}` is not a number", value_of(code_line)))?;
    Ok((name, code))
}

/// `gradle` with `versionName` set to `new` and `versionCode` one higher. Setting the version the
/// file already has changes nothing (re-running `set` must not burn version codes). Everything
/// else, line endings included, is byte-for-byte unchanged.
pub fn replace(gradle: &str, new: &str) -> Result<String, String> {
    let (name, code) = read(gradle)?;
    if name == new {
        return Ok(gradle.to_string());
    }
    let next = code.checked_add(1).ok_or("versionCode overflow")?;
    let (name_idx, _) = find_line(gradle, "versionName")?;
    let (code_idx, _) = find_line(gradle, "versionCode")?;
    let mut out = String::with_capacity(gradle.len() + 8);
    for (i, line) in gradle.split_inclusive('\n').enumerate() {
        let replacement = if i == name_idx {
            Some(format!("versionName = \"{new}\""))
        } else if i == code_idx {
            Some(format!("versionCode = {next}"))
        } else {
            None
        };
        match replacement {
            Some(text) => {
                let indent = &line[..line.len() - line.trim_start().len()];
                let eol = &line[line.trim_end_matches(['\r', '\n']).len()..];
                out.push_str(indent);
                out.push_str(&text);
                out.push_str(eol);
            }
            None => out.push_str(line),
        }
    }
    Ok(out)
}

/// The text after `=` on a `key = value` line.
fn value_of(line: &str) -> &str {
    line.split_once('=').map(|(_, v)| v.trim()).unwrap_or_default()
}

/// Index and text of the line `key = …` (indented or not).
fn find_line<'a>(gradle: &'a str, key: &str) -> Result<(usize, &'a str), String> {
    for (i, line) in gradle.lines().enumerate() {
        if let Some(rest) = line.trim().strip_prefix(key)
            && rest.trim_start().starts_with('=')
        {
            return Ok((i, line));
        }
    }
    Err(format!("no `{key} = …` in {GRADLE}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "android {\r\n    defaultConfig {\r\n        targetSdk = 35\r\n        versionCode = 18\r\n        versionName = \"0.16.0\"\r\n    }\r\n}\r\n";

    #[test]
    fn reads_name_and_code() {
        assert_eq!(read(SAMPLE).unwrap(), ("0.16.0".to_string(), 18));
    }

    #[test]
    fn a_new_version_sets_the_name_and_raises_the_code_by_one() {
        let out = replace(SAMPLE, "0.17.2").unwrap();
        assert_eq!(read(&out).unwrap(), ("0.17.2".to_string(), 19));
        // Nothing else moves: indentation, the other lines and the CRLF line endings stay.
        assert_eq!(out, SAMPLE.replace("versionCode = 18", "versionCode = 19").replace("0.16.0", "0.17.2"));
    }

    #[test]
    fn the_same_version_again_burns_no_code() {
        let once = replace(SAMPLE, "0.17.2").unwrap();
        assert_eq!(replace(&once, "0.17.2").unwrap(), once);
    }

    #[test]
    fn a_file_without_the_lines_is_an_error() {
        assert!(replace("android {}\n", "1.0.0").is_err());
        assert!(read("versionName = \"1.0.0\"\nversionCode = abc\n").is_err());
    }
}
