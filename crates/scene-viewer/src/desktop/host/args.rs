use std::{ffi::OsStr, path::PathBuf};

const MIN_HZ: u32 = 1;
const MAX_HZ: u32 = 1000;

#[derive(Clone, Debug)]
pub struct Options {
    pub capture: Option<PathBuf>,
    pub wav: Option<PathBuf>,
    pub ticks: Option<u64>,
    pub script: Option<PathBuf>,
    pub size: [u32; 2],
    pub hz: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            capture: None,
            wav: None,
            ticks: None,
            script: None,
            size: [1280, 720],
            hz: 60,
        }
    }
}

pub fn parse<I, S>(arguments: I) -> Result<Options, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut options = Options::default();
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        let flag = argument
            .as_ref()
            .to_str()
            .ok_or_else(|| "command-line flags must be valid UTF-8".to_owned())?;
        match flag {
            "--" => break,
            "--capture" => options.capture = Some(value(&mut arguments, flag)?),
            "--wav" => options.wav = Some(value(&mut arguments, flag)?),
            "--script" => options.script = Some(value(&mut arguments, flag)?),
            "--ticks" => options.ticks = Some(parse_ticks(&value(&mut arguments, flag)?)?),
            "--size" => options.size = parse_size(&value(&mut arguments, flag)?)?,
            "--hz" => options.hz = parse_hz(&value(&mut arguments, flag)?)?,
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    validate(&options)?;
    Ok(options)
}

pub(super) fn validate(options: &Options) -> Result<(), String> {
    if !(MIN_HZ..=MAX_HZ).contains(&options.hz) {
        return Err(format!("--hz must be in {MIN_HZ}..={MAX_HZ}"));
    }
    if options
        .size
        .iter()
        .any(|dimension| !(1..=4096).contains(dimension))
    {
        return Err("--size dimensions must be in 1..=4096".into());
    }
    if options.ticks.is_some_and(|ticks| ticks > i32::MAX as u64) {
        return Err("--ticks must be an integer in 0..=2147483647".into());
    }
    if options.script.is_some() && options.capture.is_none() {
        return Err("--script requires --capture".into());
    }
    if options.wav.is_some()
        && (options.capture.is_none()
            || options.capture == options.wav
            || !(1..=u64::from(options.hz) * 600).contains(&options.ticks.unwrap_or(0)))
    {
        return Err("--wav requires a distinct --capture and 1 tick to 10 minutes".into());
    }
    validate_distinct_paths([
        options.script.as_ref(),
        options.capture.as_ref(),
        options.wav.as_ref(),
    ])
}

fn validate_distinct_paths(paths: [Option<&PathBuf>; 3]) -> Result<(), String> {
    for (index, first) in paths.iter().enumerate() {
        if let Some(first) = first {
            for second in paths[index + 1..].iter().flatten() {
                if first == second
                    || (first.exists()
                        && second.exists()
                        && same_file::is_same_file(first, second).map_err(|e| e.to_string())?)
                    || destination(first)? == destination(second)?
                {
                    return Err("script, image and audio must use separate files".into());
                }
            }
        }
    }
    Ok(())
}

fn destination(path: &std::path::Path) -> Result<PathBuf, String> {
    if path.exists() {
        return path.canonicalize().map_err(|error| error.to_string());
    }
    let absolute = std::path::absolute(path).map_err(|error| error.to_string())?;
    let parent = absolute.parent().ok_or("missing parent directory")?;
    Ok(parent
        .canonicalize()
        .map_err(|error| error.to_string())?
        .join(absolute.file_name().ok_or("missing file name")?))
}

fn value<I, S>(arguments: &mut I, flag: &str) -> Result<PathBuf, String>
where
    I: Iterator<Item = S>,
    S: AsRef<OsStr>,
{
    let value = arguments
        .next()
        .ok_or_else(|| format!("{flag} requires a value"))?;
    let value = value.as_ref();
    if value.is_empty() {
        return Err(format!("{flag} requires a nonempty value"));
    }
    Ok(PathBuf::from(value))
}

fn parse_ticks(value: &std::path::Path) -> Result<u64, String> {
    value
        .to_str()
        .ok_or_else(|| "--ticks must be valid UTF-8".to_owned())?
        .parse::<u64>()
        .ok()
        .filter(|ticks| i32::try_from(*ticks).is_ok())
        .ok_or_else(|| "--ticks must be an integer in 0..=2147483647".into())
}

fn parse_size(value: &std::path::Path) -> Result<[u32; 2], String> {
    let value = value
        .to_str()
        .ok_or_else(|| "--size must be valid UTF-8".to_owned())?;
    let (width, height) = value
        .split_once('x')
        .ok_or_else(|| "--size must be WIDTHxHEIGHT".to_owned())?;
    let size = [parse_dimension(width)?, parse_dimension(height)?];
    if size.iter().any(|dimension| !(1..=4096).contains(dimension)) {
        return Err("--size dimensions must be in 1..=4096".into());
    }
    Ok(size)
}

fn parse_dimension(value: &str) -> Result<u32, String> {
    value
        .parse::<u32>()
        .map_err(|_| "--size dimensions must be positive integers".into())
}

fn parse_hz(value: &std::path::Path) -> Result<u32, String> {
    let hz = value
        .to_str()
        .ok_or_else(|| "--hz must be valid UTF-8".to_owned())?
        .parse::<u32>()
        .map_err(|_| "--hz must be an integer in 1..=1000".to_owned())?;
    if !(MIN_HZ..=MAX_HZ).contains(&hz) {
        return Err("--hz must be an integer in 1..=1000".into());
    }
    Ok(hz)
}

#[cfg(test)]
mod tests {
    use super::{Options, parse};

    #[test]
    fn capture_defaults_and_tick_rate_are_explicit_options() {
        let options = parse(["--capture", "frame.png", "--hz", "59"]).unwrap();
        assert_eq!(options.hz, 59);
        assert_eq!(options.ticks, None);
        assert_eq!(options.size, [1280, 720]);
        assert_eq!(Options::default().hz, 60);
    }

    #[test]
    fn parsing_rejects_invalid_dimensions_rates_and_non_capture_scripts() {
        assert!(parse(["--size", "0x720"]).is_err());
        assert!(parse(["--ticks", "2147483648"]).is_err());
        assert!(parse(["--script", "keys.txt"]).is_err());
        assert!(parse(["--hz", "0"]).is_err());
        assert!(parse(["--hz", "1001"]).is_err());
    }

    #[test]
    fn outputs_are_distinct_and_double_dash_ends_options() {
        assert!(parse(["--script", "events", "--capture", "./events"]).is_err());
        assert!(
            parse([
                "--capture",
                "image",
                "--ticks",
                "1",
                "--script",
                "events",
                "--wav",
                "events",
            ])
            .is_err()
        );
        assert!(parse(["--ticks", "1", "--", "--client"]).is_ok());
    }
}
