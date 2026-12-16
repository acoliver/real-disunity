mod args;
mod capture;
mod desktop;
mod input;
mod script;

pub use args::{Options, parse};

pub fn run(
    application: &mut dyn crate::desktop::Application,
    title: &str,
    options: Options,
) -> Result<(), String> {
    args::validate(&options)?;
    if options.capture.is_some() {
        capture::run(application, title, options)
    } else {
        desktop::run(application, title, &options)
    }
}
