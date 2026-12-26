//! The material a canvas renderer draws with, as the UI presentation names it.
use crate::World;
use crate::graphics::{MaterialId, ShaderProperties, WorldShader};

/// The shader the engine supplies for the UI's own look.
pub const ENGINE_UI_SHADER: &str = "UI/Default";

/// A material whose shader the game supplies, as a UI draw names it. The generation is the
/// material's own, so a change to its properties shows in a plan comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UiMaterial {
    pub id: MaterialId,
    pub generation: u64,
}

/// Whether the engine draws a UI graphic with its own look. The engine's UI shader does unless
/// the material's `properties` use the stencil, which only a program's draw has. Another shader
/// does when it has no source; with one it is a game's program.
#[must_use]
pub fn draws_natively(shader: &WorldShader, properties: &ShaderProperties) -> bool {
    if shader.name == ENGINE_UI_SHADER {
        !uses_stencil(properties)
    } else {
        shader.source.is_none()
    }
}

/// Whether a draw tests the stencil or changes it. An unset property holds the default of the
/// managed default canvas material: compare Always, operation Keep, write mask 255.
fn uses_stencil(properties: &ShaderProperties) -> bool {
    let is = |name: &str, unset: f32, expected: f32| {
        let value = properties.float(name).or_else(|| {
            let whole = properties.int(name)?;
            i16::try_from(whole).ok().map(f32::from)
        });
        (value.unwrap_or(unset) - expected).abs() < 0.5
    };
    let tests = !is("_StencilComp", 8., 8.);
    let writes = !is("_StencilOp", 0., 0.) && !is("_StencilWriteMask", 255., 0.);
    tests || writes
}

impl UiMaterial {
    /// The material `id` names, when it is live and a program draws it. A missing, destroyed or
    /// natively drawn material gives none.
    pub(crate) fn of(world: &World, id: Option<MaterialId>) -> Option<Self> {
        let id = id?;
        let material = world.material(id).ok()?;
        let shader = world.shader(material.shader).ok()?;
        (!draws_natively(shader, &material.properties)).then_some(Self {
            id,
            generation: material.generation,
        })
    }

    /// The report line for a draw left out of the layers, with the reason it cannot be drawn.
    #[must_use]
    pub fn refusal(self, shader: &str, reason: &str) -> String {
        format!(
            "UI material {} (shader {shader}) is left out: {reason}",
            self.id.to_bits()
        )
    }
}
