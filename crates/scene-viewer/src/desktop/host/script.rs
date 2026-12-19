use super::input::normalize_key;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
struct KeyHold {
    start: u64,
    end: u64,
    mask: i32,
}

#[derive(Default)]
pub(super) struct InputScript {
    holds: Vec<KeyHold>,
}

impl InputScript {
    pub(super) fn parse(source: &str, keys: &BTreeMap<String, i32>) -> Result<Self, String> {
        let keys: BTreeMap<_, _> = keys
            .iter()
            .map(|(name, mask)| (normalize_key(name), *mask))
            .collect();
        let mut holds = Vec::new();
        for (index, raw_line) in source.lines().enumerate() {
            let line = raw_line.split('#').next().unwrap_or_default().trim();
            if !line.is_empty() {
                holds.push(parse_hold(line, index + 1, &keys)?);
            }
        }
        Ok(Self { holds })
    }

    pub(super) fn input_at(&self, tick: u64) -> (i32, i32) {
        let held = self.held_at(tick);
        let previous = tick.checked_sub(1).map_or(0, |prior| self.held_at(prior));
        (held, held & !previous)
    }

    fn held_at(&self, tick: u64) -> i32 {
        self.holds
            .iter()
            .filter(|hold| hold.start <= tick && tick < hold.end)
            .fold(0, |held, hold| held | hold.mask)
    }
}

fn parse_hold(
    line: &str,
    line_number: usize,
    keys: &BTreeMap<String, i32>,
) -> Result<KeyHold, String> {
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
        .filter(|end| i32::try_from(*end).is_ok())
        .ok_or_else(|| format!("script line {line_number}: tick range is too large"))?;
    let mask = keys
        .get(&normalize_key(fields[2]))
        .ok_or_else(|| format!("script line {line_number}: unknown key {}", fields[2]))?;
    Ok(KeyHold {
        start,
        end,
        mask: *mask,
    })
}

#[cfg(test)]
mod tests {
    use super::InputScript;
    use std::collections::BTreeMap;

    #[test]
    fn script_uses_configured_keys_and_tracks_exact_ranges_and_edges() {
        let keys = BTreeMap::from([("up".into(), 8), ("left".into(), 32)]);
        let script =
            InputScript::parse("# scheduled inputs\n0 2 arrowup\n1 2 left\n", &keys).unwrap();
        assert_eq!(script.input_at(0), (8, 8));
        assert_eq!(script.input_at(1), (40, 32));
        assert_eq!(script.input_at(2), (32, 0));
        assert_eq!(script.input_at(3), (0, 0));
    }

    #[test]
    fn script_rejects_unmapped_keys_zero_duration_and_out_of_range_ticks() {
        let keys = BTreeMap::from([("enter".into(), 2)]);
        assert!(InputScript::parse("0 1 jump\n", &keys).is_err());
        assert!(InputScript::parse("0 0 enter\n", &keys).is_err());
        assert!(InputScript::parse("0 1 enter extra\n", &keys).is_err());
        assert!(InputScript::parse("2147483646 2 enter\n", &keys).is_err());
    }

    #[test]
    fn overlapping_holds_do_not_repeat_press_edges() {
        let keys = BTreeMap::from([("enter".into(), 2)]);
        let script = InputScript::parse("0 3 enter\n1 2 enter\n", &keys).unwrap();
        assert_eq!(script.input_at(1), (2, 0));
        assert_eq!(script.input_at(2), (2, 0));
    }
}
