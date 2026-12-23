use super::common::shader_with_tags;

pub fn named_shader(name: &str, queue: Option<(&str, &str)>, sub_shaders: &[&[&str]]) -> Vec<u8> {
    named_shader_with_platforms(name, queue, sub_shaders, &[])
}

pub fn named_shader_with_platforms(
    name: &str,
    queue: Option<(&str, &str)>,
    sub_shaders: &[&[&str]],
    platforms: &[u32],
) -> Vec<u8> {
    let tags: Vec<(&str, &str)> = queue
        .map(|queue| vec![("RenderType", "Opaque"), queue])
        .unwrap_or_default();
    shader_with_tags(name, &tags, "", sub_shaders, platforms, &[])
}
