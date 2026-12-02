use std::fs::File;
use std::io;
use std::mem::{offset_of, size_of};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FileDispositionInformation, FileFsDeviceInformation, FileRenameInformation, NtCreateFile,
    NtQueryVolumeInformationFile, NtSetInformationFile, FILE_DIRECTORY_FILE,
    FILE_DISPOSITION_INFORMATION, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
    FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION, FILE_SYNCHRONOUS_IO_NONALERT,
};
use windows_sys::Win32::Foundation::{
    RtlNtStatusToDosError, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, STATUS_SUCCESS, UNICODE_STRING,
};
use windows_sys::Win32::Security::SECURITY_DESCRIPTOR;
use windows_sys::Win32::Storage::FileSystem::{
    FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    GetVolumeInformationByHandleW, BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ADD_FILE,
    FILE_ADD_SUBDIRECTORY, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_DEVICE_DISK, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_ID_INFO, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_TRAVERSE,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

use super::{reopen_with_access, validate, DirectoryLease, PinnedDir};
use crate::bounded_fs::{open_root, refused, RootIdentity};
use crate::owner_private::windows_export_acl::ExportAcl;

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ExportFileId {
    pub volume: u64,
    pub id: [u8; 16],
    pub created_ticks: u64,
}

/// Holds a delete-denying lease for direct-child export I/O.
pub struct ExportDirectory {
    lease: DirectoryLease,
    identity: ExportFileId,
    private: bool,
    writable: bool,
}

pub struct ExportFile {
    file: File,
    parent: ExportFileId,
}

impl ExportDirectory {
    pub fn open_verified(path: &Path, approved: RootIdentity) -> io::Result<Self> {
        Self::open_workspace(path, approved, true)
    }

    pub fn open_verified_read(path: &Path, approved: RootIdentity) -> io::Result<Self> {
        Self::open_workspace(path, approved, false)
    }

    fn open_workspace(path: &Path, approved: RootIdentity, writable: bool) -> io::Result<Self> {
        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return Err(refused(
                "Exports require an absolute local Windows workspace",
            ));
        };
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            || components.next() != Some(Component::RootDir)
        {
            return Err(refused(
                "Exports require an absolute local Windows workspace",
            ));
        }
        let mut drive = PathBuf::from(prefix.as_os_str());
        drive.push(Path::new("\\"));
        let mut current = open_root(&drive)?.lease()?;
        for component in components {
            let Component::Normal(name) = component else {
                return Err(refused("Invalid export workspace component"));
            };
            let name = name
                .to_str()
                .ok_or_else(|| refused("Invalid export workspace component"))?;
            let file = open_relative(
                current.directory.as_raw_handle(),
                name,
                FILE_GENERIC_READ | FILE_TRAVERSE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                FILE_OPEN,
                FILE_DIRECTORY_FILE,
                null(),
            )?;
            validate(&file, super::identity(&file)?)?;
            current = DirectoryLease {
                directory: cap_std::fs::Dir::from_std_file(file),
            };
        }
        let pinned = PinnedDir::capture(current.directory.into_std_file())?;
        if pinned.identity() != approved {
            return Err(refused("Export workspace identity changed"));
        }
        let directory = Self::lease(&pinned, false, writable)?;
        require_local_ntfs(directory.handle())?;
        Ok(directory)
    }

    pub fn private_stage(&self, name: &str) -> io::Result<Self> {
        self.open_private_stage(name, true)
    }

    pub fn existing_private_stage(&self, name: &str) -> io::Result<Self> {
        self.open_private_stage(name, false)
    }

    fn open_private_stage(&self, name: &str, create: bool) -> io::Result<Self> {
        if self.private || !self.writable {
            return Err(refused("Export staging must be a direct workspace child"));
        }
        self.verify()?;
        let acl = ExportAcl::new()?;
        let file = open_relative(
            self.handle(),
            name,
            FILE_GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            if create { FILE_OPEN_IF } else { FILE_OPEN },
            FILE_DIRECTORY_FILE,
            acl.descriptor(),
        )?;
        validate(&file, super::identity(&file)?)?;
        let identity = file_id(file.as_raw_handle())?;
        if identity.volume != self.identity.volume {
            return Err(refused("Export staging must be on the workspace volume"));
        }
        acl.verify(&file)?;
        let stage = Self::lease(&PinnedDir::capture(file)?, true, true)?;
        if stage.identity != identity {
            return Err(refused("Export staging directory identity changed"));
        }
        Ok(stage)
    }

    pub fn identity(&self) -> ExportFileId {
        self.identity
    }

    pub fn read_file(&self, name: &str) -> io::Result<ExportFile> {
        self.open_file(name, FILE_GENERIC_READ, FILE_SHARE_READ, FILE_OPEN)
    }

    pub fn edit_file(&self, name: &str, create: bool) -> io::Result<ExportFile> {
        if !self.private {
            return Err(refused("Export edits require owner-private staging"));
        }
        self.open_file(
            name,
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE,
            0,
            if create { FILE_OPEN_IF } else { FILE_OPEN },
        )
    }

    /// Replacement is only available for internal entries in the source directory.
    pub fn rename_file(&self, source: &ExportFile, name: &str, replace: bool) -> io::Result<()> {
        self.verify()?;
        if !self.writable
            || source.identity()?.volume != self.identity.volume
            || (replace && (!self.private || source.parent != self.identity))
        {
            return Err(refused("Invalid export rename destination"));
        }
        let name = direct_name(name)?;
        let byte_length = name.len() * size_of::<u16>();
        let size = size_of::<FILE_RENAME_INFORMATION>() + byte_length;
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
        unsafe {
            (*info).Anonymous.Flags = u32::from(replace);
            (*info).RootDirectory = self.handle();
            (*info).FileNameLength = byte_length as u32;
            std::ptr::copy_nonoverlapping(
                name.as_ptr(),
                buffer
                    .as_mut_ptr()
                    .cast::<u8>()
                    .add(offset_of!(FILE_RENAME_INFORMATION, FileName))
                    .cast::<u16>(),
                name.len(),
            );
        }
        let mut status = IO_STATUS_BLOCK::default();
        nt_result(unsafe {
            NtSetInformationFile(
                source.file.as_raw_handle(),
                &mut status,
                info.cast(),
                size as u32,
                FileRenameInformation,
            )
        })
    }

    pub fn remove_private_file(&self, name: &str) -> io::Result<()> {
        let file = match self.edit_file(name, false) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        self.remove_open_private_file(file)
    }

    pub fn remove_open_private_file(&self, file: ExportFile) -> io::Result<()> {
        self.verify()?;
        if !self.private || !self.writable || file.parent != self.identity {
            return Err(refused(
                "Deletion requires a file opened in this export staging directory",
            ));
        }
        file.identity()?;
        let disposition = FILE_DISPOSITION_INFORMATION { DeleteFile: true };
        let mut status = IO_STATUS_BLOCK::default();
        nt_result(unsafe {
            NtSetInformationFile(
                file.file.as_raw_handle(),
                &mut status,
                (&disposition as *const FILE_DISPOSITION_INFORMATION).cast(),
                size_of::<FILE_DISPOSITION_INFORMATION>() as u32,
                FileDispositionInformation,
            )
        })
    }

    fn lease(pinned: &PinnedDir, private: bool, writable: bool) -> io::Result<Self> {
        let mut access = FILE_GENERIC_READ | FILE_TRAVERSE;
        if writable {
            access |= FILE_ADD_FILE;
            if !private {
                access |= FILE_ADD_SUBDIRECTORY;
            }
        }
        let file = reopen_with_access(&pinned.file, false, access)?;
        validate(&file, pinned.identity())?;
        let identity = file_id(file.as_raw_handle())?;
        let lease = DirectoryLease {
            directory: cap_std::fs::Dir::from_std_file(file),
        };
        Ok(Self {
            lease,
            identity,
            private,
            writable,
        })
    }

    fn handle(&self) -> RawHandle {
        self.lease.directory.as_raw_handle()
    }

    fn verify(&self) -> io::Result<()> {
        let attributes = basic_information(self.handle())?.dwFileAttributes;
        if attributes & FILE_ATTRIBUTE_DIRECTORY == 0
            || attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || file_id(self.handle())? != self.identity
        {
            return Err(refused("Export directory identity changed"));
        }
        Ok(())
    }

    fn open_file(
        &self,
        name: &str,
        access: u32,
        share: u32,
        disposition: u32,
    ) -> io::Result<ExportFile> {
        self.verify()?;
        let acl = self.private.then(ExportAcl::new).transpose()?;
        let file = open_relative(
            self.handle(),
            name,
            access,
            share,
            disposition,
            FILE_NON_DIRECTORY_FILE,
            acl.as_ref().map_or(null(), ExportAcl::descriptor),
        )?;
        let export = ExportFile {
            file,
            parent: self.identity,
        };
        if export.identity()?.volume != self.identity.volume {
            return Err(refused("Export file is on a different volume"));
        }
        if let Some(acl) = acl {
            acl.verify(&export.file)?;
        }
        Ok(export)
    }
}

impl ExportFile {
    pub fn file(&mut self) -> &mut File {
        &mut self.file
    }

    pub fn identity(&self) -> io::Result<ExportFileId> {
        let metadata = self.file.metadata()?;
        let info = basic_information(self.file.as_raw_handle())?;
        if !metadata.is_file()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || info.nNumberOfLinks != 1
        {
            return Err(refused(
                "Export requires an unaliased regular file without reparse points",
            ));
        }
        file_id(self.file.as_raw_handle())
    }
}

fn direct_name(name: &str) -> io::Result<Vec<u16>> {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.len() > 255
        || name.contains(['\0', '/', '\\', ':'])
    {
        return Err(refused("Export requires one direct filename"));
    }
    Ok(name.encode_utf16().collect())
}

fn open_relative(
    parent: RawHandle,
    name: &str,
    access: u32,
    share: u32,
    disposition: u32,
    kind: u32,
    security: *const SECURITY_DESCRIPTOR,
) -> io::Result<File> {
    let mut name = direct_name(name)?;
    let length = (name.len() * size_of::<u16>()) as u16;
    let name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: name.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent,
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: security,
        ..OBJECT_ATTRIBUTES::default()
    };
    let mut status = IO_STATUS_BLOCK::default();
    let mut handle = null_mut();
    nt_result(unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &attributes,
            &mut status,
            null(),
            0,
            share,
            disposition,
            kind | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
            null(),
            0,
        )
    })?;
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn basic_information(handle: RawHandle) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

fn file_id(handle: RawHandle) -> io::Result<ExportFileId> {
    let mut id = FILE_ID_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let created = basic_information(handle)?.ftCreationTime;
    let created_ticks =
        (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    if created_ticks == 0 {
        return Err(refused("Export creation identity is unavailable"));
    }
    Ok(ExportFileId {
        volume: id.VolumeSerialNumber,
        id: id.FileId.Identifier,
        created_ticks,
    })
}

fn require_local_ntfs(handle: RawHandle) -> io::Result<()> {
    #[repr(C)]
    struct DeviceInformation {
        device_type: u32,
        characteristics: u32,
    }
    const FILE_REMOTE_DEVICE: u32 = 0x10;
    let mut device = DeviceInformation {
        device_type: 0,
        characteristics: 0,
    };
    let mut status = IO_STATUS_BLOCK::default();
    nt_result(unsafe {
        NtQueryVolumeInformationFile(
            handle,
            &mut status,
            (&mut device as *mut DeviceInformation).cast(),
            size_of::<DeviceInformation>() as u32,
            FileFsDeviceInformation,
        )
    })?;
    let mut filesystem = [0u16; 16];
    if unsafe {
        GetVolumeInformationByHandleW(
            handle,
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            filesystem.as_mut_ptr(),
            filesystem.len() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if device.device_type != FILE_DEVICE_DISK
        || device.characteristics & FILE_REMOTE_DEVICE != 0
        || !filesystem[..5].iter().copied().eq("NTFS\0".encode_utf16())
    {
        return Err(refused("Exports require a local NTFS volume"));
    }
    Ok(())
}

fn nt_result(status: i32) -> io::Result<()> {
    if status == STATUS_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ))
    }
}
