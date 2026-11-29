//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl Execution {
    pub fn surface(&self) -> &SurfaceExecution {
        match self {
            Self::Surface(surface) => surface,
            Self::Offscreen { .. } => panic!("expected surface execution"),
        }
    }
    pub fn surface_mut(&mut self) -> &mut SurfaceExecution {
        match self {
            Self::Surface(surface) => surface,
            Self::Offscreen { .. } => panic!("expected surface execution"),
        }
    }
}
