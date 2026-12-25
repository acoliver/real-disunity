use super::common::shader_with_tags;

pub fn lit() -> Vec<u8> {
    let tags = [("RenderType", "Opaque"), ("QUEUE", "Transparent")];
    shader_with_tags("Test/Lit", &tags, "", &[&["", ""]], &[], &[], &[])
}
