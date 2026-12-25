use super::*;

fn grid(width: usize, height: usize, costs: &[u8]) -> NavGrid {
    NavGrid::new(1.0, [0, 0], width, height, costs).unwrap()
}

fn link(from: [i32; 2], to: [i32; 2], owner: u64) -> NavLink {
    NavLink {
        from,
        to,
        cost: 1,
        kind: 0,
        owner,
        blocked_ends: true,
    }
}

#[test]
fn links_are_indexed_by_start_and_preserve_insertion_order() {
    let mut grid = grid(4, 1, &[1; 4]);
    let first = link([0, 0], [2, 0], 1);
    let second = link([0, 0], [3, 0], 2);
    let other = link([1, 0], [3, 0], 3);
    grid.add_link(first.clone()).unwrap();
    grid.add_link(other.clone()).unwrap();
    assert_eq!(grid.links_from([0, 0]), std::slice::from_ref(&first));
    grid.add_link(second.clone()).unwrap();
    assert_eq!(grid.links_from([0, 0]), &[first, second]);
    grid.remove_owner(1);
    assert_eq!(grid.links_from([0, 0]), &[link([0, 0], [3, 0], 2)]);
    assert_eq!(grid.links_from([1, 0]), &[other]);
}
