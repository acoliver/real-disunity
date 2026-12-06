use super::Binding;

impl Binding {
    pub fn buffer(name: &str, binding: u32) -> Self {
        Self {
            name: name.to_owned(),
            slot: binding,
            sampler: None,
            dimension: None,
        }
    }
}
