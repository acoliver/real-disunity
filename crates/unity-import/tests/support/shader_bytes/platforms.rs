use super::common::shader_with_tags;

pub fn shader_with_platforms(
    name: &str,
    queue: Option<(&str, &str)>,
    passes: &[usize],
    platforms: &[u32],
) -> Vec<u8> {
    let names: Vec<Vec<&str>> = passes.iter().map(|&count| vec![""; count]).collect();
    let names: Vec<&[&str]> = names.iter().map(Vec::as_slice).collect();
    let tags: Vec<(&str, &str)> = queue
        .map(|queue| vec![("RenderType", "Opaque"), queue])
        .unwrap_or_default();
    shader_with_tags(name, &tags, "", &names, platforms, &[], &[])
}
