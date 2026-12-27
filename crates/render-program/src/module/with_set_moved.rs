use super::{ModuleError, StageModule};

impl StageModule {
    pub fn with_set_moved(&self, _from: u32, _to: u32) -> Result<Self, ModuleError> {
        Err(ModuleError::Parse("set movement is not implemented".into()))
    }
}
