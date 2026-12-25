use std::ffi::{CString, OsStr, c_char};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use netcorehost::hostfxr::{AssemblyDelegateLoader, Hostfxr};
use netcorehost::pdcstring::PdCString;

use crate::{HostError, ManagedHostConfig};

// CoreCLR cannot be unloaded. Keep its hosting library mapped across host lifetimes too.
static HOSTFXR: OnceLock<Hostfxr> = OnceLock::new();

fn pdcstring(value: &OsStr) -> Result<PdCString, HostError> {
    PdCString::from_os_str(value).map_err(|error| HostError::Hostfxr(error.to_string()))
}

pub(crate) fn managed_loader(
    config: &ManagedHostConfig,
) -> Result<AssemblyDelegateLoader, HostError> {
    let runtime_config = pdcstring(config.runtime_config.as_os_str())?;
    let assembly_path = pdcstring(config.assembly.as_os_str())?;
    let hostfxr = if let Some(hostfxr) = HOSTFXR.get() {
        hostfxr
    } else {
        let hostfxr = crate::hostfxr_path::load_hostfxr()?;
        HOSTFXR.get_or_init(|| hostfxr)
    };
    let context = hostfxr
        .initialize_for_runtime_config(&runtime_config)
        .map_err(|error| HostError::Hostfxr(error.to_string()))?;
    context
        .get_delegate_loader_for_assembly(assembly_path)
        .map_err(|error| HostError::Hostfxr(error.to_string()))
}

pub(crate) type BeginUpdateTimings = unsafe extern "system" fn(u64);
pub(crate) type EndUpdateTimings = unsafe extern "system" fn();

pub(crate) struct ManagedBridge {
    pub run_slice: unsafe extern "system" fn(*const c_char) -> i32,
    pub world_handle: unsafe extern "system" fn() -> u64,
    pub unload: unsafe extern "system" fn() -> i32,
    pub dispatch: unsafe extern "system" fn(u64, u32) -> i32,
    pub error: unsafe extern "system" fn(*mut u8, u32, *mut u32) -> i32,
    pub read_position: unsafe extern "system" fn(u64, *mut f32) -> i32,
    pub token_alloc: unsafe extern "system" fn() -> isize,
    pub token_free: unsafe extern "system" fn(isize),
    pub token_live: unsafe extern "system" fn() -> i32,
    /// Renders the frame just advanced; a bridge without the export renders nothing.
    pub render_frame: Option<unsafe extern "system" fn() -> i32>,
    pub update_timings: Option<(BeginUpdateTimings, EndUpdateTimings)>,
    pub set_screen: Option<unsafe extern "system" fn(u32, u32) -> i32>,
    /// Looks a name up in the main program's export table; a bridge without it cannot answer.
    pub main_program_export: Option<unsafe extern "system" fn(*const c_char) -> i32>,
    configure: unsafe extern "system" fn(*const c_char) -> i32,
}

impl ManagedBridge {
    pub fn load(config: &ManagedHostConfig) -> Result<(Self, Duration), HostError> {
        let start = Instant::now();
        let loader = managed_loader(config)?;
        let hostfxr = start.elapsed();
        Ok((Self::bind(config, &loader)?, hostfxr))
    }

    fn bind(
        config: &ManagedHostConfig,
        loader: &AssemblyDelegateLoader,
    ) -> Result<Self, HostError> {
        let bridge_type = pdcstring(OsStr::new(&config.bridge_type))?;
        macro_rules! bind {
            ($name:literal, $signature:ty) => {
                *loader
                    .get_function_with_unmanaged_callers_only::<$signature>(
                        &bridge_type,
                        &pdcstring(OsStr::new($name))?,
                    )
                    .map_err(|error| HostError::Hostfxr(error.to_string()))?
            };
        }
        Ok(Self {
            run_slice: bind!("Run", unsafe extern "system" fn(*const c_char) -> i32),
            world_handle: bind!("WorldHandle", unsafe extern "system" fn() -> u64),
            unload: bind!("Unload", unsafe extern "system" fn() -> i32),
            dispatch: bind!("Dispatch", unsafe extern "system" fn(u64, u32) -> i32),
            error: bind!(
                "Error",
                unsafe extern "system" fn(*mut u8, u32, *mut u32) -> i32
            ),
            read_position: bind!(
                "ReadPosition",
                unsafe extern "system" fn(u64, *mut f32) -> i32
            ),
            token_alloc: bind!("TokenAlloc", unsafe extern "system" fn() -> isize),
            token_free: bind!("TokenFree", unsafe extern "system" fn(isize)),
            token_live: bind!("TokenLive", unsafe extern "system" fn() -> i32),
            render_frame: loader
                .get_function_with_unmanaged_callers_only::<unsafe extern "system" fn() -> i32>(
                    &bridge_type,
                    &pdcstring(OsStr::new("RenderFrame"))?,
                )
                .ok()
                .map(|function| *function),
            update_timings: Self::bind_update_timings(loader, &bridge_type)?,
            set_screen: loader
                .get_function_with_unmanaged_callers_only::<unsafe extern "system" fn(u32, u32) -> i32>(
                    &bridge_type,
                    &pdcstring(OsStr::new("SetScreen"))?,
                )
                .ok()
                .map(|function| *function),
            main_program_export: loader
                .get_function_with_unmanaged_callers_only::<unsafe extern "system" fn(*const c_char) -> i32>(
                    &bridge_type,
                    &pdcstring(OsStr::new("MainProgramExport"))?,
                )
                .ok()
                .map(|function| *function),
            configure: bind!(
                "ConfigureNativeLibrary",
                unsafe extern "system" fn(*const c_char) -> i32
            ),
        })
    }

    fn bind_update_timings(
        loader: &AssemblyDelegateLoader,
        bridge_type: &PdCString,
    ) -> Result<Option<(BeginUpdateTimings, EndUpdateTimings)>, HostError> {
        let begin = loader.get_function_with_unmanaged_callers_only::<BeginUpdateTimings>(
            bridge_type,
            &pdcstring(OsStr::new("BeginUpdateTimings"))?,
        );
        let end = loader.get_function_with_unmanaged_callers_only::<EndUpdateTimings>(
            bridge_type,
            &pdcstring(OsStr::new("EndUpdateTimings"))?,
        );
        Ok(begin.ok().zip(end.ok()).map(|(begin, end)| (*begin, *end)))
    }

    /// Tells the managed engine which image holds the engine's exports: the running executable,
    /// whose own exports its imports bind to. Its directory is also where native plugin
    /// substitutes are looked up.
    pub fn configure(&self) -> Result<(), HostError> {
        let native_path = managed_engine_path(
            std::env::current_exe().map_err(|error| HostError::EngineImage(error.to_string()))?,
        )
        .map_err(|error| HostError::EngineImage(error.to_string()))?;
        let native_path = CString::new(native_path.to_string_lossy().as_bytes())
            .map_err(|error| HostError::EngineImage(error.to_string()))?;
        // SAFETY: native_path owns a nul-terminated string kept alive until configure returns.
        let code = unsafe { (self.configure)(native_path.as_ptr()) };
        if code != 0 {
            return Err(HostError::Abi(code));
        }
        Ok(())
    }
}

fn managed_engine_path(executable: std::path::PathBuf) -> std::io::Result<std::path::PathBuf> {
    #[cfg(windows)]
    {
        Ok(executable)
    }
    #[cfg(not(windows))]
    {
        executable.canonicalize()
    }
}

impl ManagedBridge {
    pub fn failure(&self) -> String {
        let mut length = 0;
        // SAFETY: null is the documented zero-capacity probe; length is one writable output.
        unsafe { (self.error)(std::ptr::null_mut(), 0, &mut length) };
        let mut bytes = vec![0; length as usize];
        // SAFETY: bytes owns length writable bytes and length remains a writable output word.
        unsafe { (self.error)(bytes.as_mut_ptr(), length, &mut length) };
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[cfg(test)]
mod managed_engine_path_tests {
    #[test]
    fn managed_engine_path_uses_the_platform_process_path_form() {
        let executable = std::env::current_exe().unwrap();
        let path = super::managed_engine_path(executable.clone()).unwrap();
        #[cfg(windows)]
        assert_eq!(path, executable);
        #[cfg(windows)]
        assert!(!path.to_string_lossy().starts_with(r"\\?\"));
        #[cfg(not(windows))]
        assert_eq!(path, executable.canonicalize().unwrap());
    }
}
