#[path = "player_object.rs"]
mod player_object;
#[path = "player_ptr.rs"]
mod player_ptr;
#[path = "player_write.rs"]
mod player_write;

pub use player_object::object;
pub use player_ptr::ptr;
pub use player_write::write_file;
