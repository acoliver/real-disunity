//! Asks the managed side whether the running executable exports a name.

use std::ffi::CString;

use crate::{DisunityHost, HostError};

impl DisunityHost {
    /// Whether the main program's export table holds `name`, looked up by the managed side with
    /// the same call its `DllImport`s bind through. A Windows executable exports a function only
    /// if the linker was told to, and a Unix executable only if it links with dynamic export, so
    /// this is the one lookup that tells the engine image's exports from its symbols.
    ///
    /// Fails when the bridge has no `MainProgramExport` method.
    pub fn main_program_exports(&self, name: &str) -> Result<bool, HostError> {
        let Some(lookup) = self.bridge.main_program_export else {
            return Err(HostError::Managed(
                "the managed bridge has no MainProgramExport method".to_owned(),
            ));
        };
        let name = CString::new(name).map_err(|error| HostError::Managed(error.to_string()))?;
        // SAFETY: the bridge follows the documented unmanaged contract and reads the C string
        // before it returns.
        match unsafe { lookup(name.as_ptr()) } {
            1 => Ok(true),
            0 => Ok(false),
            _ => Err(HostError::Managed(self.bridge.failure())),
        }
    }
}
