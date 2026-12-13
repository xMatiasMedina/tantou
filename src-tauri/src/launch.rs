//! Command-line handling: which documents the user asked to open.

use std::path::{Path, PathBuf};

/// Document paths in `args` (the first item is the executable), resolved against `cwd`.
///
/// Explorer passes one quoted path per launch (`"%1"`); flags are ignored so
/// Windows or WebView2 switches never get mistaken for files.
pub fn document_args<I>(args: I, cwd: &Path) -> Vec<PathBuf>
where
    I: IntoIterator<Item = String>,
{
    args.into_iter()
        .skip(1)
        .map(|arg| arg.trim().trim_matches('"').to_owned())
        .filter(|arg| !arg.is_empty() && !arg.starts_with('-'))
        .map(|arg| {
            let path = PathBuf::from(arg);
            let absolute = if path.is_absolute() {
                path
            } else {
                cwd.join(path)
            };
            dunce::canonicalize(&absolute).unwrap_or(absolute)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn document_args_should_skip_the_executable() {
        let found = document_args(args(&["tantou.exe"]), Path::new("C:/"));
        assert!(found.is_empty());
    }

    #[test]
    fn document_args_should_ignore_flags() {
        let found = document_args(args(&["tantou.exe", "--flag", "-x"]), Path::new("C:/"));
        assert!(found.is_empty());
    }

    #[test]
    fn document_args_should_resolve_relative_paths_against_cwd() {
        let found = document_args(
            args(&["tantou.exe", "missing-dir/a.pdf"]),
            Path::new("C:/work"),
        );
        assert_eq!(found, vec![PathBuf::from("C:/work/missing-dir/a.pdf")]);
    }

    #[test]
    fn document_args_should_strip_stray_quotes() {
        let found = document_args(
            args(&["tantou.exe", "\"C:/missing/b.pdf\""]),
            Path::new("C:/"),
        );
        assert_eq!(found, vec![PathBuf::from("C:/missing/b.pdf")]);
    }
}
