#[path = "base.rs"]
mod base;
#[path = "common.rs"]
mod common;
pub use base::shader;
#[path = "named.rs"]
mod named;
pub use named::named_shader_with_keywords;
#[path = "tagged.rs"]
mod tagged;
pub use tagged::tagged_shader;
#[path = "lit.rs"]
mod lit;
pub use lit::lit;
