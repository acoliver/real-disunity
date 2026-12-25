//! A consumer keeps its shaders while adopting checked execution and submission.

#[path = "bridge/run.rs"]
mod run;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    run::run(false)
}
