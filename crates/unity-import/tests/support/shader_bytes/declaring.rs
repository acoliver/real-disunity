use super::common::shader_with_tags;

pub fn declaring(name: &str, properties: &[(&str, i32)]) -> Vec<u8> {
    let tags = [("RenderType", "Opaque"), ("QUEUE", "Transparent")];
    shader_with_tags(name, &tags, "", &[&[""]], &[], properties, &[])
}
