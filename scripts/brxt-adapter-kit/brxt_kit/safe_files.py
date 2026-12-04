"""The safe file writer kit downloads use (kit 1.2.0).

A file a service sends is written:

* inside the one folder the extension's setting declares, or a folder inside it
  named by plain segments (no absolute path, no drive, no ``.`` or ``..``, no
  empty segment, no backslash), each opened relative to the one before without
  following a link, so a link inside the folder never leads out of it;
* under a name reduced to a plain base name (no path, no control or invisible
  character, no leading dot, no Windows reserved device name, at most 120
  characters with the extension kept);
* as a new file only: ``O_CREAT | O_EXCL | O_NOFOLLOW`` relative to a directory
  opened without following a link, so an existing file is never overwritten and a
  planted link is never followed (a taken name gets `` (n)`` instead);
* with mode 0600;
* up to a byte cap, past which nothing is kept;
* with the platform's quarantine mark (``com.apple.quarantine`` on macOS, the
  ``Zone.Identifier`` stream on Windows), so opening it goes through the
  system's own check for downloaded files.
"""

from __future__ import annotations

import ctypes
import ctypes.util
import errno
import hashlib
import os
import stat
import sys
import time
import unicodedata
from typing import Any, Iterable, Optional, Union

from .results import is_invisible_formatting

MAX_NAME_LENGTH = 120
MAX_EXTENSION_LENGTH = 16
MAX_COLLISIONS = 999
MAX_FOLDER_DEPTH = 8
_KEEP = frozenset("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._- ()")
_RESERVED = frozenset(
    ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
    + [f"COM{i}" for i in range(1, 10)]
    + [f"LPT{i}" for i in range(1, 10)]
)


class UnsafeFile(Exception):
    """The destination or the name cannot be written safely."""


class TooLarge(Exception):
    """The file passed its byte cap; nothing was kept."""


def sanitize_filename(name: Any) -> str:
    """Reduce a name a service chose to a safe base name."""

    if not isinstance(name, str):
        return "download"
    text = unicodedata.normalize("NFKC", name).replace("\\", "/")
    text = text.rsplit("/", 1)[-1]
    kept: list[str] = []
    for ch in text:
        category = unicodedata.category(ch)
        if category in ("Cc", "Cf", "Cs", "Co", "Cn", "Zl", "Zp") or is_invisible_formatting(ch):
            continue
        kept.append(ch if ch in _KEEP else "_")
    text = "".join(kept).lstrip(". ").rstrip(". ")
    if not text:
        return "download"
    stem, dot, extension = text.rpartition(".")
    if not dot or not stem or len(extension) > MAX_EXTENSION_LENGTH:
        stem, extension = text, ""
    if stem.split(".", 1)[0].rstrip(" ").upper() in _RESERVED:
        stem = "_" + stem
    suffix = f".{extension}" if extension else ""
    stem = stem[: MAX_NAME_LENGTH - len(suffix)].rstrip(". ")
    return (stem + suffix) if stem else "download"


def _numbered(name: str, n: int) -> str:
    stem, dot, extension = name.rpartition(".")
    if not dot or not stem:
        stem, extension = name, ""
    suffix = f" ({n})" + (f".{extension}" if extension else "")
    return stem[: MAX_NAME_LENGTH - len(suffix)].rstrip(". ") + suffix


class Destination:
    """A directory held open without following a link, written into by name only."""

    def __init__(self, directory: Union[str, os.PathLike[str]]) -> None:
        path = os.path.abspath(os.fspath(directory))
        self.path = path
        self._fd: Optional[int] = None
        if os.name == "posix":
            flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_CLOEXEC", 0)
            try:
                fd = os.open(path, flags)
            except OSError as exc:
                if exc.errno in (errno.ELOOP, errno.ENOTDIR, errno.EMLINK):
                    raise UnsafeFile("the destination is a link or not a folder, so nothing was saved.") from None
                raise UnsafeFile(f"the destination folder cannot be opened ({errno.errorcode.get(exc.errno, 'error')}).") from None
            if not stat.S_ISDIR(os.fstat(fd).st_mode):
                os.close(fd)
                raise UnsafeFile("the destination is not a folder, so nothing was saved.")
            self._fd = fd
        else:
            try:
                info = os.lstat(path)
            except OSError:
                raise UnsafeFile("the destination folder cannot be opened.") from None
            if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode) or _is_reparse_point(info):
                raise UnsafeFile("the destination is a link or not a folder, so nothing was saved.")

    def close(self) -> None:
        if self._fd is not None:
            os.close(self._fd)
            self._fd = None

    def enter(self, name: str) -> None:
        """Move into the folder ``name`` inside this one, made if missing, never through a link."""

        if self._fd is not None:
            try:
                os.mkdir(name, 0o700, dir_fd=self._fd)
            except FileExistsError:
                pass
            except OSError as exc:
                raise UnsafeFile(f"a folder cannot be made inside the declared folder ({errno.errorcode.get(exc.errno, 'error')}).") from None
            flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_CLOEXEC", 0)
            try:
                fd = os.open(name, flags, dir_fd=self._fd)
            except OSError as exc:
                if exc.errno in (errno.ELOOP, errno.ENOTDIR, errno.EMLINK):
                    raise UnsafeFile("a folder inside the declared folder is a link or not a folder, so nothing was saved.") from None
                raise UnsafeFile(f"a folder inside the declared folder cannot be opened ({errno.errorcode.get(exc.errno, 'error')}).") from None
            if not stat.S_ISDIR(os.fstat(fd).st_mode):
                os.close(fd)
                raise UnsafeFile("a folder inside the declared folder is not a folder, so nothing was saved.")
            os.close(self._fd)
            self._fd = fd
            self.path = os.path.join(self.path, name)
            return
        path = os.path.join(self.path, name)
        try:
            os.mkdir(path, 0o700)
        except FileExistsError:
            pass
        except OSError:
            raise UnsafeFile("a folder cannot be made inside the declared folder.") from None
        try:
            info = os.lstat(path)
        except OSError:
            raise UnsafeFile("a folder inside the declared folder cannot be opened.") from None
        if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode) or _is_reparse_point(info):
            raise UnsafeFile("a folder inside the declared folder is a link or not a folder, so nothing was saved.")
        self.path = path

    def __enter__(self) -> "Destination":
        return self

    def __exit__(self, *exc: Any) -> None:
        self.close()

    def create(self, name: str) -> int:
        """Open ``name`` as a new file, never following a link and never replacing a file."""

        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_BINARY", 0)
        if self._fd is not None:
            return os.open(name, flags, 0o600, dir_fd=self._fd)
        return os.open(os.path.join(self.path, name), flags, 0o600)

    def remove(self, name: str) -> None:
        try:
            if self._fd is not None:
                os.unlink(name, dir_fd=self._fd)
            else:
                os.unlink(os.path.join(self.path, name))
        except OSError:
            pass


def folder_segments(folder: Any) -> list[str]:
    """Read a folder named relative to the declared folder as its plain segments.

    ``""`` is the declared folder itself. Each segment must already be a safe
    base name (``sanitize_filename`` leaves it unchanged), which refuses an
    absolute path, a drive, ``.``, ``..``, an empty segment, a backslash, a
    leading dot, a control character and a reserved device name.
    """

    if not isinstance(folder, str):
        raise UnsafeFile("the folder must be text naming a folder inside the declared folder, so nothing was saved.")
    if folder == "":
        return []
    segments = folder.split("/")
    if len(segments) > MAX_FOLDER_DEPTH or any(sanitize_filename(segment) != segment for segment in segments):
        raise UnsafeFile(
            "the folder must name a folder inside the declared folder: plain names joined by /, with no absolute "
            f"path, no . or .. and at most {MAX_FOLDER_DEPTH} levels, so nothing was saved."
        )
    return segments


def declared_folder(root: Any, folder: Any = "") -> Destination:
    """Open ``folder`` inside the declared folder ``root`` as a :class:`Destination`.

    ``root`` is the folder the person's setting names: a full path, opened without
    following a link. ``folder`` is read by :func:`folder_segments`; each of its
    segments is made if missing and opened relative to the one before without
    following a link.
    """

    segments = folder_segments(folder)
    if not isinstance(root, str) or not os.path.isabs(os.path.expanduser(root.strip())):
        raise UnsafeFile("the declared folder must be a full path, so nothing was saved.")
    destination = Destination(os.path.expanduser(root.strip()))
    try:
        for segment in segments:
            destination.enter(segment)
    except BaseException:
        destination.close()
        raise
    return destination


def _is_reparse_point(info: os.stat_result) -> bool:
    attributes = getattr(info, "st_file_attributes", 0)
    return bool(attributes & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400))


def _quarantine(destination: Destination, name: str, fd: int) -> bool:
    """Mark a downloaded file the way the platform's own browsers do. False when it could not be."""

    if sys.platform == "darwin":
        try:
            libc = ctypes.CDLL(ctypes.util.find_library("c") or "libc.dylib", use_errno=True)
            fsetxattr = libc.fsetxattr
            fsetxattr.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_uint32, ctypes.c_int]
            fsetxattr.restype = ctypes.c_int
            value = f"0081;{int(time.time()):08x};Biorouter;".encode()
            return fsetxattr(fd, b"com.apple.quarantine", value, len(value), 0, 0) == 0
        except (OSError, AttributeError):
            return False
    if os.name == "nt":
        try:
            with open(os.path.join(destination.path, name) + ":Zone.Identifier", "x", encoding="ascii") as stream:
                stream.write("[ZoneTransfer]\r\nZoneId=3\r\n")
            return True
        except OSError:
            return False
    return False


def save_stream(destination: Destination, name: str, chunks: Iterable[bytes], *, max_bytes: int) -> dict[str, Any]:
    """Write ``chunks`` to a new file named ``name`` (or ``name (n)``) in ``destination``.

    Raises :class:`TooLarge` past ``max_bytes`` and removes what was written; any
    other failure removes it too.
    """

    safe = sanitize_filename(name)
    fd = -1
    chosen = safe
    for n in range(MAX_COLLISIONS + 1):
        chosen = safe if n == 0 else _numbered(safe, n)
        try:
            fd = destination.create(chosen)
            break
        except FileExistsError:
            continue
        except OSError as exc:
            if exc.errno == errno.ELOOP:
                continue  # a link under that name: never followed, so try the next name
            raise UnsafeFile(f"the file cannot be created ({errno.errorcode.get(exc.errno, 'error')}).") from None
    if fd < 0:
        raise UnsafeFile("every name for this file is taken, so nothing was saved.")
    digest = hashlib.sha256()
    size = 0
    try:
        if os.name == "posix":
            os.fchmod(fd, 0o600)
        for chunk in chunks:
            size += len(chunk)
            if size > max_bytes:
                raise TooLarge()
            digest.update(chunk)
            view = memoryview(chunk)
            while view:
                written = os.write(fd, view)
                view = view[written:]
        os.fsync(fd)
        quarantined = _quarantine(destination, chosen, fd)
    except BaseException:
        os.close(fd)
        destination.remove(chosen)
        raise
    os.close(fd)
    return {
        "path": os.path.join(destination.path, chosen),
        "name": chosen,
        "bytes": size,
        "sha256": digest.hexdigest(),
        "quarantined": quarantined,
    }


__all__ = [
    "Destination",
    "TooLarge",
    "UnsafeFile",
    "declared_folder",
    "folder_segments",
    "sanitize_filename",
    "save_stream",
]
