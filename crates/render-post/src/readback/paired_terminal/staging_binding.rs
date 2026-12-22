pub(super) fn same_staging<T: PartialEq>(claimed: &T, selected: &T) -> bool {
    claimed == selected
}
