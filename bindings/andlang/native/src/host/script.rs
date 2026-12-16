#[derive(Clone, Copy)]
struct KeyHold {
    start: u64,
    end: u64,
    mask: i32,
}

#[derive(Default)]
pub(crate) struct InputScript {
    holds: Vec<KeyHold>,
}

impl InputScript {
    pub(crate) fn parse(source: &str) -> Result<Self, String> {
        let mut holds = Vec::new();
        for (line_index, raw_line) in source.lines().enumerate() {
            let line = raw_line.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            holds.push(parse_hold(line, line_index + 1)?);
        }
        Ok(Self { holds })
    }

    pub(crate) fn input_at(&self, tick: u64) -> (i32, i32) {
        let held = self.held_at(tick);
        let previous = tick.checked_sub(1).map_or(0, |tick| self.held_at(tick));
        (held, held & !previous)
    }

    fn held_at(&self, tick: u64) -> i32 {
        self.holds
            .iter()
            .filter(|hold| hold.start <= tick && tick < hold.end)
            .fold(0, |held, hold| held | hold.mask)
    }
}

fn parse_hold(line: &str, line_number: usize) -> Result<KeyHold, String> {
    let fields: Vec<_> = line.split_whitespace().collect();
    if fields.len() != 3 {
        return Err(format!(
            "script line {line_number}: expected START DURATION KEY"
        ));
    }
    let start = fields[0]
        .parse::<u64>()
        .map_err(|_| format!("script line {line_number}: invalid start tick"))?;
    let duration = fields[1]
        .parse::<u64>()
        .map_err(|_| format!("script line {line_number}: invalid duration"))?;
    if duration == 0 || start > i32::MAX as u64 {
        return Err(format!("script line {line_number}: tick range is invalid"));
    }
    let end = start
        .checked_add(duration)
        .filter(|end| *end <= i32::MAX as u64)
        .ok_or_else(|| format!("script line {line_number}: tick range is too large"))?;
    let mask = super::input::key_mask(fields[2])
        .ok_or_else(|| format!("script line {line_number}: unknown key {}", fields[2]))?;
    Ok(KeyHold { start, end, mask })
}

#[cfg(test)]
mod tests {
    use super::InputScript;

    #[test]
    fn script_holds_keys_for_exact_tick_ranges_and_reports_press_edges() {
        let script = InputScript::parse("# scheduled inputs\n0 2 enter\n1 2 left\n").unwrap();

        assert_eq!(script.input_at(0), (16, 16));
        assert_eq!(script.input_at(1), (20, 4));
        assert_eq!(script.input_at(2), (4, 0));
        assert_eq!(script.input_at(3), (0, 0));
    }

    #[test]
    fn script_rejects_unknown_keys_zero_duration_and_out_of_range_ticks() {
        assert!(InputScript::parse("0 1 jump\n").is_err());
        assert!(InputScript::parse("0 0 enter\n").is_err());
        assert!(InputScript::parse("0 1 enter extra\n").is_err());
        assert!(InputScript::parse("2147483646 2 enter\n").is_err());
    }

    #[test]
    fn overlapping_holds_do_not_create_repeated_press_edges() {
        let script = InputScript::parse("0 3 enter\n1 2 enter\n").unwrap();

        assert_eq!(script.input_at(1), (16, 0));
        assert_eq!(script.input_at(2), (16, 0));
    }
}
