use super::common::shader_with_tags;

pub fn tagged_shader(
    name: &str,
    tags: &[(&str, &str)],
    fallback: &str,
    sub_shaders: &[&[&str]],
) -> Vec<u8> {
    shader_with_tags(name, tags, fallback, sub_shaders, &[], &[], &[])
}
