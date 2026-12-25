use super::common::shader_with_tags;

pub fn named_shader_with_keywords(
    name: &str,
    queue: Option<(&str, &str)>,
    sub_shaders: &[&[&str]],
    platforms: &[u32],
    keywords: &[&str],
) -> Vec<u8> {
    let tags: Vec<(&str, &str)> = queue
        .map(|queue| vec![("RenderType", "Opaque"), queue])
        .unwrap_or_default();
    shader_with_tags(name, &tags, "", sub_shaders, platforms, &[], keywords)
}
