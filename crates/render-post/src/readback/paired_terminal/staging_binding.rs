pub(super) fn same_staging<T: PartialEq>(claimed: &T, selected: &T) -> bool {
    claimed == selected
}

#[cfg(test)]
mod tests {
    use super::same_staging;

    #[derive(PartialEq)]
    struct SyntheticBuffer {
        id: u64,
        size: u64,
    }

    #[test]
    fn exact_staging_identity_accepts_original_and_recycled_selection() {
        let frozen = SyntheticBuffer { id: 7, size: 4096 };
        let original_selection = SyntheticBuffer { id: 7, size: 4096 };
        let recycled_selection = SyntheticBuffer { id: 7, size: 4096 };

        assert!(same_staging(&frozen, &original_selection));
        assert!(same_staging(&frozen, &recycled_selection));
    }

    #[test]
    fn equal_shape_alternate_staging_is_rejected() {
        let frozen = SyntheticBuffer { id: 7, size: 4096 };
        let alternate = SyntheticBuffer { id: 8, size: 4096 };

        assert!(!same_staging(&frozen, &alternate));
    }
}
