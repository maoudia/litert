//! The files where a terminal is: this computer, or the host it is on.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::term::{Term, quote};

/// Read of a file that is shown.
const READ: usize = 50_000;

/// What `script` prints where `term` is, or why it failed.
fn run(term: &Term, script: &str, input: Stdio, output: Stdio) -> Result<Vec<u8>, String> {
    let done = term
        .aside(script)
        .stdin(input)
        .stdout(output)
        .stderr(Stdio::piped())
        .spawn()
        .and_then(std::process::Child::wait_with_output)
        .map_err(|e| format!("cannot reach the files: {e}"))?;
    if done.status.success() {
        return Ok(done.stdout);
    }
    let said = String::from_utf8_lossy(&done.stderr);
    Err(match said.trim().lines().last() {
        Some(line) => line.to_string(),
        None => format!("it failed ({})", done.status),
    })
}

/// The full path of `folder` and what is in it, folders ending with `/`.
/// An empty name is the home folder.
pub fn list(term: &Term, folder: &str) -> Result<(String, Vec<String>), String> {
    let to = if folder.is_empty() {
        String::new()
    } else {
        quote(folder)
    };
    // A broken link makes `ls` complain and still list the rest.
    let script = format!("cd {to} && pwd && {{ ls -ApL; [ $? -lt 2 ]; }}");
    let out = run(term, &script, Stdio::null(), Stdio::piped())?;
    let text = String::from_utf8_lossy(&out);
    let mut lines = text.lines().map(String::from);
    let at = lines.next().unwrap_or_default();
    let mut names: Vec<String> = lines.collect();
    names.sort_by_key(|n| (!n.ends_with('/'), n.to_lowercase()));
    Ok((at, names))
}

/// `name` inside `folder`.
pub fn join(folder: &str, name: &str) -> String {
    format!("{}/{name}", folder.trim_end_matches('/'))
}

/// The start of a text file.
pub fn read(term: &Term, path: &str) -> Result<String, String> {
    let script = format!("head -c {READ} < {}", quote(path));
    let bytes = run(term, &script, Stdio::null(), Stdio::piped())?;
    if bytes.contains(&0) {
        return Err("this is not a text file; download it instead".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Copies of one name that are tried before giving up.
const COPIES: usize = 1000;

/// The name a copy goes by: the first as it is, then "1 name", "2 name"...
fn copy_name(folder: &Path, name: &str, copy: usize) -> PathBuf {
    match copy {
        0 => folder.join(name),
        copy => folder.join(format!("{copy} {name}")),
    }
}

/// Copy a file from there into `folder` here, beside any of the same name.
pub fn download(term: &Term, path: &str, folder: &Path) -> Result<PathBuf, String> {
    // Only the last part, so a strange name cannot leave the folder.
    let name = Path::new(path)
        .file_name()
        .ok_or_else(|| format!("{path} has no name"))?;
    let name = name.to_string_lossy();
    let (to, file) = (0..COPIES)
        .map(|copy| copy_name(folder, &name, copy))
        .find_map(|to| match File::create_new(&to) {
            Ok(file) => Some(Ok((to, file))),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
            Err(e) => Some(Err(format!("cannot write {}: {e}", to.display()))),
        })
        .unwrap_or(Err("too many files of that name".to_string()))?;
    let script = format!("cat < {}", quote(path));
    run(term, &script, Stdio::null(), file.into())
        .map(|_| to.clone())
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&to);
        })
}

/// Copy a file from here into `folder` there. One of the same name is kept,
/// and the copy refused.
pub fn upload(term: &Term, from: &Path, folder: &str) -> Result<(), String> {
    let name = from.file_name().unwrap_or_default().to_string_lossy();
    let file = File::open(from).map_err(|e| format!("cannot read {}: {e}", from.display()))?;
    let to = quote(&join(folder, &name));
    let script = format!(
        "if [ -e {to} ]; then echo {} >&2; exit 1; fi; set -C; cat > {to}",
        quote(&format!("{name} is already there"))
    );
    run(term, &script, file.into(), Stdio::piped()).map(|_| ())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn files_are_listed_read_and_copied_both_ways() {
        let there = tempfile::tempdir().unwrap();
        let here = tempfile::tempdir().unwrap();
        let term = Term::local(there.path().to_path_buf()).unwrap();
        std::fs::create_dir(there.path().join("Zoo")).unwrap();
        std::fs::write(there.path().join("it's b"), "text").unwrap();
        std::fs::write(there.path().join("a.bin"), [1, 0, 2]).unwrap();
        std::os::unix::fs::symlink("Zoo", there.path().join("link")).unwrap();
        let folder = there.path().display().to_string();

        let (at, names) = list(&term, &folder).unwrap();
        assert!(at.ends_with(&folder), "{at}");
        assert_eq!(names, ["link/", "Zoo/", "a.bin", "it's b"]);
        assert_eq!(join("/", "x"), "/x");
        assert!(!list(&term, "").unwrap().0.is_empty(), "the home folder");
        assert!(list(&term, "/no/such").unwrap_err().contains("/no/such"));
        assert!(read(&term, "/no/such").is_err());

        let file = |name: &str| join(&folder, name);
        assert_eq!(read(&term, &file("it's b")).unwrap(), "text");
        assert!(
            read(&term, &file("a.bin"))
                .unwrap_err()
                .contains("not a text")
        );

        let got = download(&term, &file("a.bin"), here.path()).unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), [1, 0, 2]);
        let again = download(&term, &file("a.bin"), here.path()).unwrap();
        assert_eq!(again, here.path().join("1 a.bin"));
        let third = download(&term, &file("a.bin"), here.path()).unwrap();
        assert_eq!(third, here.path().join("2 a.bin"));
        assert!(download(&term, &file("gone"), here.path()).is_err());
        assert!(!here.path().join("gone").exists(), "no empty file is left");
        assert!(
            download(&term, "/", here.path())
                .unwrap_err()
                .contains("no name")
        );
        let error = download(&term, &file("a.bin"), Path::new("/no/such")).unwrap_err();
        assert!(error.contains("cannot write"), "{error}");

        upload(&term, &got, &file("Zoo")).unwrap();
        assert_eq!(
            std::fs::read(there.path().join("Zoo/a.bin")).unwrap(),
            [1, 0, 2]
        );
        let error = upload(&term, &got, &folder).unwrap_err();
        assert_eq!(error, "a.bin is already there");
        assert!(
            upload(&term, Path::new("/no/such"), &folder)
                .unwrap_err()
                .contains("cannot read")
        );
        let odd = run(&term, "\0", Stdio::null(), Stdio::null()).unwrap_err();
        assert!(odd.contains("cannot reach"), "{odd}");
        let silent = run(&term, "exit 3", Stdio::null(), Stdio::null()).unwrap_err();
        assert!(silent.contains("it failed"), "{silent}");
    }
}
