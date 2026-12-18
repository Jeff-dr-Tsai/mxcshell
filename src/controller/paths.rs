use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
};

use crate::AppResult;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

pub fn directory(path: &Path) -> AppResult<PathBuf> {
    let mut parts = path.components();
    if !matches!(parts.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
        || parts.next() != Some(Component::RootDir)
        || parts.clone().next().is_none()
    {
        return Err(format!(
            "Expected an existing directory below a local drive root: {}",
            path.display()
        )
        .into());
    }
    for part in parts {
        match part {
            Component::Normal(name) => {
                validate_name(name.to_str().ok_or("Invalid Unicode path.")?)?
            }
            _ => return Err(format!("Invalid directory path: {}", path.display()).into()),
        }
    }
    for ancestor in path.ancestors() {
        let info = fs::symlink_metadata(ancestor)?;
        validate_metadata(ancestor, &info)?;
        if !info.is_dir() {
            return Err(format!("Expected a directory: {}", ancestor.display()).into());
        }
    }
    canonical(path)
}

pub fn canonical(path: &Path) -> AppResult<PathBuf> {
    let full = path.canonicalize()?;
    let full = full.to_str().ok_or("Invalid Unicode path.")?;
    let full = Path::new(full.strip_prefix(r"\\?\").unwrap_or(full));
    if !matches!(full.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
    {
        return Err("Expected a local Windows drive path.".into());
    }
    Ok(full.to_path_buf())
}

pub fn nested(root: &Path, path: &Path) -> bool {
    let mut parts = path.components();
    root.components().all(|prefix| {
        parts.next().is_some_and(|part| {
            prefix
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&part.as_os_str().to_string_lossy())
        })
    })
}

pub fn artifact(root: &Path, relative: &str, create: bool) -> AppResult<PathBuf> {
    let mut target = root.to_path_buf();
    let mut parts = relative.split(['\\', '/']).peekable();
    while let Some(part) = parts.next() {
        validate_name(part)?;
        target.push(part);
        match fs::symlink_metadata(&target) {
            Ok(info) => {
                validate_metadata(&target, &info)?;
                if parts.peek().is_some() && !info.is_dir() {
                    return Err(format!("Expected a directory: {}", target.display()).into());
                }
            }
            Err(error)
                if create
                    && parts.peek().is_none()
                    && error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(target)
}

pub fn workspace_relative(current: &Path, input: &str) -> AppResult<PathBuf> {
    if input.is_empty() || input.starts_with(['\\', '/']) {
        return Err("Use a path relative to the current workspace directory.".into());
    }

    let mut result = current.to_path_buf();
    for part in input.split(['\\', '/']) {
        match part {
            "" | "." => {}
            ".." => {
                if !result.pop() {
                    return Err("Path would leave the authorized workspace.".into());
                }
            }
            name => {
                validate_name(name)?;
                result.push(name);
            }
        }
    }
    Ok(result)
}

fn validate_metadata(path: &Path, info: &fs::Metadata) -> AppResult<()> {
    if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(format!(
            "Reparse points are outside the PoC path scope: {}",
            path.display()
        )
        .into());
    }
    Ok(())
}

fn validate_name(name: &str) -> AppResult<()> {
    let device = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let numbered_device = ["COM", "LPT"].iter().any(|prefix| {
        device.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.chars().any(|ch| ch < ' ' || "<>:\"|?*".contains(ch))
        || matches!(
            device.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || numbered_device
    {
        return Err(format!("Invalid Windows path component: {name:?}").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_supports_workspace_subdirectories_and_parent() {
        let current = Path::new("drafts");
        assert_eq!(workspace_relative(current, "..").unwrap(), Path::new(""));
        assert_eq!(
            workspace_relative(current, "../notes/./").unwrap(),
            Path::new("notes")
        );
    }

    #[test]
    fn navigation_rejects_paths_outside_workspace() {
        assert!(workspace_relative(Path::new(""), "..").is_err());
        assert!(workspace_relative(Path::new("drafts"), "../../outside").is_err());
        assert!(workspace_relative(Path::new(""), r"C:\other").is_err());
        assert!(workspace_relative(Path::new(""), r"\other").is_err());
    }
}
