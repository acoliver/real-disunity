#[path = "architecture/graph.rs"]
mod graph;
use std::path::Path;

#[test]
fn runtime_links_the_one_native_image_it_runs_on() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    graph::assert_runtime_graph(&root);
}

#[test]
fn unity_consumer_has_only_the_engine_reference() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    graph::assert_managed_graph(&root);
}
