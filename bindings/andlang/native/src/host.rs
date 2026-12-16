mod args;
mod capture;
mod desktop;
mod input;
mod script;

pub(crate) fn run(client: crate::Client, title: &str) -> Result<(), String> {
    let options = args::parse(std::env::args_os().skip(1))?;
    if options.capture.is_some() {
        capture::run(client, title, options)
    } else {
        desktop::run(client, title, options.size, options.ticks)
    }
}
