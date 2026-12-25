//! The `GraphicsSettings` layout: the render pipeline asset a player starts with.
//!
//! This is the layout of Unity 6000.3 players, whose type trees are stripped. The decoder
//! reads the fields before the pipeline reference, skips the quality and tier settings after
//! it and reads the global settings reference that follows them, so the values those
//! settings stand for are not decoded.

use crate::{
    ClassId, SerializedError,
    object::{Layout, ObjectReader, PPtr},
};

/// Built-in shader settings before the shader lists: a mode and a shader reference each.
const BUILTIN_SHADER_SETTINGS: usize = 7;
const BUILTIN_SHADER_SETTING_LEN: usize = 4 + 12;

/// Bytes between the default rendering paths and the per-API settings.
const SETTINGS_BEFORE_APIS_LEN: usize = 40;

/// Lists of four-byte values in the settings of one graphics API, after the API's number.
const API_LISTS: usize = 3;
const API_MIN_LEN: usize = 4 + API_LISTS * 4;

/// Bytes between the per-API settings and the global settings reference.
const SETTINGS_AFTER_APIS_LEN: usize = 8;

/// Bytes after the global settings reference, all zero in the Old World player.
const TRAILER_LEN: usize = 12;

/// The render pipeline assets and the always included shaders `GraphicsSettings` names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphicsSettings {
    /// The shaders every build keeps, which `Shader.Find` can return by name.
    pub always_included_shaders: Vec<PPtr>,
    /// The render pipeline asset used when no quality level names one, or null.
    pub render_pipeline: PPtr,
    /// The settings asset of the pipeline package, or null.
    pub global_settings: PPtr,
}

impl Layout for GraphicsSettings {
    const CLASS: ClassId = ClassId::GRAPHICS_SETTINGS;

    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        for _ in 0..BUILTIN_SHADER_SETTINGS {
            r.bytes::<BUILTIN_SHADER_SETTING_LEN>()?;
        }
        // The video shaders include mode.
        r.i32()?;
        let always_included_shaders = r.pptrs("always included shader")?;
        r.pptrs("preloaded shader")?;
        r.i32()?;
        let _sprites_default_material = r.pptr()?;
        let render_pipeline = r.pptr()?;
        // The transparency sort mode and axis, then the two default rendering paths.
        r.i32()?;
        r.floats::<3>()?;
        r.i32()?;
        r.i32()?;
        r.bytes::<SETTINGS_BEFORE_APIS_LEN>()?;
        r.array("graphics API settings", API_MIN_LEN, skip_api_settings)?;
        r.bytes::<SETTINGS_AFTER_APIS_LEN>()?;
        let global_settings = r.pptr()?;
        r.bytes::<TRAILER_LEN>()?;
        Ok(Self {
            always_included_shaders,
            render_pipeline,
            global_settings,
        })
    }
}

/// Skips the settings of one graphics API. A player has one entry for each API it was built
/// for, so the length of the whole list differs between platforms.
fn skip_api_settings(r: &mut ObjectReader<'_>) -> Result<(), SerializedError> {
    r.i32()?;
    for _ in 0..API_LISTS {
        r.array("graphics API setting", 4, ObjectReader::i32)?;
    }
    Ok(())
}
