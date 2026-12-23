//! Files a client attaches to a prompt as links. Biorouter reads them itself, before the model
//! runs, so the checks its file tools make are made here as well.

use biorouter_mcp::secret_guard::SecretGuard;
use sacp::schema::ResourceLink;
use std::io::Read;
use std::path::Path;
use url::Url;

/// The largest file the text editor tool opens whole.
const MAX_BYTES: u64 = 400 * 1024;

pub(crate) enum Attached {
    /// The file, as the turn carries it.
    Text(String),
    /// Why the file is not in the turn. The model and the person both read it.
    LeftOut(String),
}

/// The file `link` names. `folder` is the chat's working folder, whose rules protect files beside
/// the built-in ones. A link that is not to a file is not Biorouter's to open.
pub(crate) fn read(link: &ResourceLink, folder: &Path) -> Option<Attached> {
    let url = Url::parse(&link.uri).ok()?;
    if url.scheme() != "file" {
        return None;
    }
    let path = url.to_file_path().ok()?;
    let shown = path.to_string_lossy();
    Some(match text(&path, folder) {
        Ok(contents) => Attached::Text(format!("\n\n# {shown}\n```\n{contents}\n```")),
        Err(reason) => Attached::LeftOut(format!(
            "(Biorouter left out the attached file {shown}: {reason})"
        )),
    })
}

fn text(path: &Path, folder: &Path) -> Result<String, &'static str> {
    const PROTECTED: &str = "it is a protected file.";
    const UNREADABLE: &str = "it could not be read as text.";
    let protected = |path: &Path| {
        let beside = path.parent().unwrap_or(folder);
        SecretGuard::cached_for_dir(folder).is_denied_resolved(path)
            || SecretGuard::cached_for_dir(beside).is_denied_resolved(path)
    };
    if protected(path) {
        return Err(PROTECTED);
    }
    // From here on the file itself, so a link that changes cannot lead to another one.
    let file = path.canonicalize().map_err(|_| UNREADABLE)?;
    if protected(&file) {
        return Err(PROTECTED);
    }
    if !file.is_file() {
        return Err(UNREADABLE);
    }
    let mut contents = Vec::new();
    fs_err::File::open(&file)
        .and_then(|open| open.take(MAX_BYTES + 1).read_to_end(&mut contents))
        .map_err(|_| UNREADABLE)?;
    if contents.len() as u64 > MAX_BYTES {
        return Err("it is larger than 400 KB. Ask for the part you need instead.");
    }
    String::from_utf8(contents).map_err(|_| UNREADABLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn attach(folder: &Path, name: &str, contents: &[u8]) -> (PathBuf, Attached) {
        let path = folder.join(name);
        std::fs::write(&path, contents).unwrap();
        let read = link(folder, &path);
        (path, read)
    }

    fn link(folder: &Path, path: &Path) -> Attached {
        let uri = Url::from_file_path(path).unwrap().to_string();
        read(&ResourceLink::new("file", uri), folder).unwrap()
    }

    fn left_out(attached: Attached) -> String {
        match attached {
            Attached::LeftOut(reason) => reason,
            Attached::Text(text) => panic!("the file was read: {} bytes", text.len()),
        }
    }

    #[test]
    fn a_text_file_is_read_whole() {
        let folder = tempfile::tempdir().unwrap();
        let (path, read) = attach(folder.path(), "notes.md", b"two groups");
        let Attached::Text(text) = read else {
            panic!("the file was left out");
        };
        assert_eq!(
            text,
            format!("\n\n# {}\n```\ntwo groups\n```", path.display())
        );
    }

    #[test]
    fn a_protected_file_is_left_out_with_a_note() {
        let folder = tempfile::tempdir().unwrap();
        let (path, read) = attach(folder.path(), ".env", b"NAME=invented");
        let note = left_out(read);
        assert!(note.contains("protected"), "{note}");
        assert!(note.contains(path.to_str().unwrap()));
        assert!(!note.contains("invented"));

        std::fs::write(folder.path().join(".biorouterignore"), "private/\n*.raw\n").unwrap();
        let (_, read) = attach(folder.path(), "run.raw", b"invented");
        assert!(left_out(read).contains("protected"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_protected_file_is_left_out() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join(".env"), "NAME=invented").unwrap();
        let alias = folder.path().join("notes.md");
        std::os::unix::fs::symlink(folder.path().join(".env"), &alias).unwrap();
        assert!(left_out(link(folder.path(), &alias)).contains("protected"));
    }

    #[test]
    fn a_large_or_unreadable_file_is_left_out_with_a_note() {
        let folder = tempfile::tempdir().unwrap();
        let limit = usize::try_from(MAX_BYTES).unwrap();
        let (_, whole) = attach(folder.path(), "whole.csv", &vec![b'a'; limit]);
        assert!(matches!(whole, Attached::Text(_)));
        let (_, large) = attach(folder.path(), "large.csv", &vec![b'a'; limit + 1]);
        assert!(left_out(large).contains("larger than 400 KB"));
        let (_, binary) = attach(folder.path(), "image.bin", &[0xff, 0xfe, 0x00]);
        assert!(left_out(binary).contains("could not be read as text"));
        for missing in [folder.path().join("missing.txt"), folder.path().to_owned()] {
            assert!(left_out(link(folder.path(), &missing)).contains("could not be read"));
        }
    }

    #[test]
    fn a_web_link_is_not_opened() {
        let folder = tempfile::tempdir().unwrap();
        let link = ResourceLink::new("page", "https://example.org/page");
        assert!(read(&link, folder.path()).is_none());
    }
}
