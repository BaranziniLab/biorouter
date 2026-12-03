use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::mem::size_of;
use std::os::windows::io::AsRawHandle;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    GetAce, GetLengthSid, GetSecurityDescriptorControl, IsValidAcl, TokenOwner, TokenUser,
    ACCESS_ALLOWED_ACE, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, SECURITY_DESCRIPTOR,
    SE_DACL_PROTECTED, TOKEN_OWNER, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;

use super::{current_token_information, owner_is_current};

struct LocalAllocation(*mut c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

pub(crate) struct ExportAcl {
    descriptor: LocalAllocation,
    token: Vec<usize>,
}

impl ExportAcl {
    pub(crate) fn new() -> io::Result<Self> {
        let token = current_token_information(TokenUser, size_of::<TOKEN_USER>())?;
        let user = unsafe { (*token.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let mut text = null_mut();
        if unsafe { ConvertSidToStringSidW(user, &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let _text = LocalAllocation(text.cast());
        let len = (0..)
            .take_while(|length| unsafe { *text.add(*length) } != 0)
            .count();
        let sid = unsafe { std::slice::from_raw_parts(text, len) };
        let descriptor: Vec<u16> = "D:P(A;;FA;;;"
            .encode_utf16()
            .chain(sid.iter().copied())
            .chain(")\0".encode_utf16())
            .collect();
        let mut security = null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                descriptor.as_ptr(),
                SDDL_REVISION_1,
                &mut security,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            descriptor: LocalAllocation(security),
            token,
        })
    }

    pub(crate) fn descriptor(&self) -> *const SECURITY_DESCRIPTOR {
        self.descriptor.0.cast()
    }

    pub(crate) fn verify(&self, file: &File) -> io::Result<()> {
        let user = unsafe { (*self.token.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let default_owner = current_token_information(TokenOwner, size_of::<TOKEN_OWNER>())?;
        let default_owner = unsafe { (*default_owner.as_ptr().cast::<TOKEN_OWNER>()).Owner };
        let mut owner = null_mut();
        let mut acl = null_mut();
        let mut descriptor = null_mut();
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let descriptor = LocalAllocation(descriptor);
        let not_private = || {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Export storage ACL is not owner-private",
            )
        };
        let mut control = 0;
        let mut revision = 0;
        if !owner_is_current(owner, user, default_owner)
            || acl.is_null()
            || unsafe { IsValidAcl(acl) } == 0
            || unsafe { (*acl).AceCount } != 1
            || unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) }
                == 0
            || control & SE_DACL_PROTECTED == 0
        {
            return Err(not_private());
        }
        let mut entry = null_mut();
        if unsafe { GetAce(acl, 0, &mut entry) } == 0 {
            return Err(not_private());
        }
        let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
        const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
        let sid_length = unsafe { GetLengthSid(user) } as usize;
        let expected_size = std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart) + sid_length;
        // Only inspect the SID once the validated ACL proves that it fits.
        let header = unsafe { (*entry).Header };
        if header.AceType != ACCESS_ALLOWED_ACE_TYPE
            || header.AceFlags != 0
            || usize::from(header.AceSize) != expected_size
            || unsafe { (*entry).Mask } != FILE_ALL_ACCESS
        {
            return Err(not_private());
        }
        let sid_matches = unsafe {
            let entry_sid = std::ptr::addr_of!((*entry).SidStart).cast::<u8>();
            std::slice::from_raw_parts(entry_sid, sid_length)
                == std::slice::from_raw_parts(user.cast::<u8>(), sid_length)
        };
        if !sid_matches {
            return Err(not_private());
        }
        Ok(())
    }
}
