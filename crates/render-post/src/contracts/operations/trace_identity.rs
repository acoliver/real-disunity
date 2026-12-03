pub(super) fn exact_item<T>(
    owner: &[T],
    expected_owner: usize,
    index: usize,
    expected_item: usize,
) -> Option<&T> {
    let item = owner.get(index)?;
    (owner.as_ptr().addr() == expected_owner && std::ptr::from_ref(item).addr() == expected_item)
        .then_some(item)
}

#[cfg(test)]
mod tests {
    use super::exact_item;

    #[test]
    fn exact_owner_item_round_trips_without_cloning() {
        let packet = [String::from("typed operation")];
        let owner = packet.as_ptr().addr();
        let item = std::ptr::from_ref(&packet[0]).addr();

        let observed = exact_item(&packet, owner, 0, item).unwrap();

        assert!(std::ptr::eq(observed, &raw const packet[0]));
        assert_eq!(observed, "typed operation");
    }

    #[test]
    fn rejects_another_owner_and_replaced_same_index_item() {
        let packet = [String::from("original")];
        let clone = packet.clone();
        let owner = packet.as_ptr().addr();
        let item = std::ptr::from_ref(&packet[0]).addr();

        assert!(exact_item(&clone, owner, 0, item).is_none());

        let replacement = [String::from("replacement")];
        assert!(exact_item(&replacement, replacement.as_ptr().addr(), 0, item).is_none());
        assert!(exact_item(&packet, owner, 1, item).is_none());
    }
}
