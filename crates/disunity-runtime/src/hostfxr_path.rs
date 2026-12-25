use std::ffi::c_void;
use std::path::PathBuf;

use netcorehost::hostfxr::Hostfxr;

use crate::HostError;

#[cfg(windows)]
type PdUChar = u16;
#[cfg(not(windows))]
type PdUChar = std::os::raw::c_char;

// SDK nethost.h uses __stdcall on Windows and the C ABI elsewhere.
unsafe extern "system" {
    fn get_hostfxr_path(
        buffer: *mut PdUChar,
        buffer_size: *mut usize,
        parameters: *const c_void,
    ) -> i32;
}

const HOST_API_BUFFER_TOO_SMALL: u32 = 0x8000_8098;

pub(crate) fn load_hostfxr() -> Result<Hostfxr, HostError> {
    let mut buffer = vec![0 as PdUChar; 1024];
    let mut length = buffer.len();
    // SAFETY: the buffer holds `length` writable native characters. Null selects default lookup.
    let status = unsafe { get_hostfxr_path(buffer.as_mut_ptr(), &mut length, std::ptr::null()) };
    if status as u32 == HOST_API_BUFFER_TOO_SMALL {
        if length == 0 || length > 32_768 {
            return Err(HostError::Hostfxr(format!(
                "nethost returned invalid hostfxr path length {length}"
            )));
        }
        buffer.resize(length, 0);
        let mut capacity = buffer.len();
        let retry =
            // SAFETY: the resized buffer holds `capacity` writable native characters.
            unsafe { get_hostfxr_path(buffer.as_mut_ptr(), &mut capacity, std::ptr::null()) };
        if retry != 0 {
            return Err(HostError::Hostfxr(format!(
                "get_hostfxr_path failed with 0x{:08x}",
                retry as u32
            )));
        }
        length = capacity;
    } else if status != 0 {
        return Err(HostError::Hostfxr(format!(
            "get_hostfxr_path failed with 0x{:08x}",
            status as u32
        )));
    }
    let path = decode_path(&buffer, length)?;
    Hostfxr::load_from_path(path).map_err(|error| HostError::Hostfxr(error.to_string()))
}

fn decode_path(buffer: &[PdUChar], length: usize) -> Result<PathBuf, HostError> {
    if length == 0 || length > buffer.len() || buffer[length - 1] != 0 {
        return Err(HostError::Hostfxr(
            "nethost returned an invalid hostfxr path buffer".into(),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        Ok(PathBuf::from(std::ffi::OsString::from_wide(
            &buffer[..length - 1],
        )))
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;
        let bytes = buffer[..length - 1]
            .iter()
            .map(|unit| *unit as u8)
            .collect::<Vec<_>>();
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(&bytes)))
    }
}
