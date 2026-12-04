use super::Binding;

impl Binding {
    pub fn image(name: &str, binding: u32, dimension: i32) -> Self {
        Self {
            name: name.to_owned(),
            slot: (1 << 31) | (1 << 25) | (1 << 23) | binding,
            sampler: None,
            dimension: Some(dimension),
        }
    }
}
