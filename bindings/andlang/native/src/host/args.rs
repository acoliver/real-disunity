use std::{ffi::OsStr, path::PathBuf};

pub(crate) struct Options {
    pub(crate) capture: Option<PathBuf>,
    pub(crate) wav: Option<PathBuf>,
    pub(crate) ticks: Option<u64>,
    pub(crate) script: Option<PathBuf>,
    pub(crate) size: [u32; 2],
}

impl Default for Options {
    fn default() -> Self {
        Self {
            capture: None,
            wav: None,
            ticks: None,
            script: None,
            size: [1280, 720],
        }
    }
}

pub(crate) fn parse<I, S>(args: I) -> Result<Options, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(argument) = args.next() {
        let flag = argument
            .as_ref()
            .to_str()
            .ok_or_else(|| "command-line flags must be valid UTF-8".to_owned())?;
        match flag {
            "--" => break,
            "--capture" => options.capture = Some(value(&mut args, flag)?),
            "--wav" => options.wav = Some(value(&mut args, flag)?),
            "--script" => options.script = Some(value(&mut args, flag)?),
            "--ticks" => options.ticks = Some(parse_ticks(value(&mut args, flag)?)?),
            "--size" => options.size = parse_size(value(&mut args, flag)?)?,
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    if options.script.is_some() && options.capture.is_none() {
        return Err("--script requires --capture".into());
    }
    if let Some(wav) = &options.wav
        && (options.capture.is_none()
            || options.capture.as_ref() == Some(wav)
            || !(1..=36000).contains(&options.ticks.unwrap_or(0)))
    {
        return Err("--wav requires a distinct --capture and 1..36000 ticks".into());
    }
    let paths = [
        options.script.as_ref(),
        options.capture.as_ref(),
        options.wav.as_ref(),
    ];
    for (i, path) in paths.iter().enumerate() {
        if let Some(a) = path {
            for b in paths[i + 1..].iter().flatten() {
                if a == b
                    || (a.exists()
                        && b.exists()
                        && same_file::is_same_file(a, b).map_err(|e| e.to_string())?)
                    || destination(a)? == destination(b)?
                {
                    return Err("script, image and audio must use separate files".into());
                }
            }
        }
    }
    Ok(options)
}

fn destination(path: &std::path::Path) -> Result<PathBuf, String> {
    if path.exists() {
        return path.canonicalize().map_err(|e| e.to_string());
    }
    let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
    let parent = absolute.parent().ok_or("missing parent directory")?;
    Ok(parent
        .canonicalize()
        .map_err(|e| e.to_string())?
        .join(absolute.file_name().ok_or("missing file name")?))
}

fn value<I, S>(args: &mut I, flag: &str) -> Result<PathBuf, String>
where
    I: Iterator<Item = S>,
    S: AsRef<OsStr>,
{
    let value = args
        .next()
        .ok_or_else(|| format!("{flag} requires a value"))?;
    let value = value.as_ref();
    if value.is_empty() {
        return Err(format!("{flag} requires a nonempty value"));
    }
    Ok(PathBuf::from(value))
}

fn parse_ticks(value: PathBuf) -> Result<u64, String> {
    value
        .to_str()
        .ok_or_else(|| "--ticks must be valid UTF-8".to_owned())?
        .parse::<u64>()
        .ok()
        .filter(|ticks| *ticks <= i32::MAX as u64)
        .ok_or_else(|| "--ticks must be an integer in 0..=2147483647".into())
}

fn parse_size(value: PathBuf) -> Result<[u32; 2], String> {
    let value = value
        .to_str()
        .ok_or_else(|| "--size must be valid UTF-8".to_owned())?;
    let (width, height) = value
        .split_once('x')
        .ok_or_else(|| "--size must be WIDTHxHEIGHT".to_owned())?;
    let width = parse_dimension(width)?;
    let height = parse_dimension(height)?;
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err("--size dimensions must be in 1..=4096".into());
    }
    Ok([width, height])
}

fn parse_dimension(value: &str) -> Result<u32, String> {
    value
        .parse::<u32>()
        .map_err(|_| "--size dimensions must be positive integers".into())
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn capture_defaults_to_zero_ticks_and_reference_size() {
        let options = parse(["--capture", "frame.png"]).unwrap();

        assert!(options.capture.is_some());
        assert_eq!(options.ticks, None);
        assert_eq!(options.size, [1280, 720]);
    }

    #[test]
    fn command_line_rejects_malformed_sizes_and_scripts_without_capture() {
        assert!(parse(["--size", "0x720"]).is_err());
        assert!(parse(["--ticks", "2147483648"]).is_err());
        assert!(parse(["--script", "keys.txt"]).is_err());
    }

    #[test]
    fn inputs_are_not_outputs_and_double_dash_ends_sdk_flags() {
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
                "events"
            ])
            .is_err()
        );
        assert!(parse(["--ticks", "1", "--", "--client"]).is_ok());
    }
}
