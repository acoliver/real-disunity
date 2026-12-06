#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Metadata<S, H, V> {
    pub generation: u64,
    pub frame: u64,
    pub time: std::time::Duration,
    pub scene: S,
    pub history: H,
    pub viewport: V,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Missing,
    Duplicate,
    Submission,
    Request,
    Product,
    Metadata,
    Extra,
}

pub(super) fn select<S: PartialEq, H: PartialEq, V: PartialEq, T>(
    id: u64,
    expected: &Metadata<S, H, V>,
    submitted: Option<u64>,
    outstanding: bool,
    rows: impl Iterator<Item = (u64, T)>,
    metadata: impl FnOnce(&T) -> Option<Metadata<S, H, V>>,
) -> Result<T, Failure> {
    let mut matches = rows.filter(|(row_id, _)| *row_id == id);
    let (_, row) = matches.next().ok_or(Failure::Missing)?;
    if matches.next().is_some() {
        return Err(Failure::Duplicate);
    }
    if submitted != Some(expected.frame) {
        return Err(Failure::Submission);
    }
    if !outstanding {
        return Err(Failure::Request);
    }
    if metadata(&row).ok_or(Failure::Product)? != *expected {
        return Err(Failure::Metadata);
    }
    Ok(row)
}

pub(super) fn select_exclusive<S: PartialEq, H: PartialEq, V: PartialEq, T>(
    id: u64,
    expected: &Metadata<S, H, V>,
    submitted: Option<u64>,
    outstanding: bool,
    rows: impl ExactSizeIterator<Item = (u64, T)>,
    metadata: impl FnOnce(&T) -> Option<Metadata<S, H, V>>,
) -> Result<T, Failure> {
    if rows.len() == 1 {
        return select(id, expected, submitted, outstanding, rows, metadata);
    }
    let matching = rows.filter(|(row_id, _)| *row_id == id).count();
    match matching {
        0 => Err(Failure::Missing),
        1 => Err(Failure::Extra),
        _ => Err(Failure::Duplicate),
    }
}

#[cfg(test)]
mod tests;
