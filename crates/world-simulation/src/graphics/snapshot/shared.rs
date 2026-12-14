use std::{ops::Deref, sync::Arc};

/// An immutable snapshot section shared by the producer, cache and readers.
/// Local edits are copy-on-write and cannot change a frozen take.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SharedSection<T>(Arc<T>);

impl<T> SharedSection<T> {
    pub(super) fn new(value: T) -> Self {
        Self(Arc::new(value))
    }
    /// Whether another snapshot or cache holds this section, so an edit would copy it.
    pub(super) fn is_shared(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }
    /// Whether both snapshots share this decoded section.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> From<T> for SharedSection<T> {
    fn from(value: T) -> Self {
        Self(Arc::new(value))
    }
}

impl<T> Deref for SharedSection<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> SharedSection<T> {
    /// Edits the section, cloning its contents if another snapshot shares them.
    pub fn make_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

impl<T> SharedSection<T> {
    pub fn iter<'a>(&'a self) -> <&'a T as IntoIterator>::IntoIter
    where
        &'a T: IntoIterator,
    {
        self.0.as_ref().into_iter()
    }
}

impl<'a, T> IntoIterator for &'a SharedSection<T>
where
    &'a T: IntoIterator,
{
    type Item = <&'a T as IntoIterator>::Item;
    type IntoIter = <&'a T as IntoIterator>::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: Clone + IntoIterator> IntoIterator for SharedSection<T> {
    type Item = T::Item;
    type IntoIter = T::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        Arc::unwrap_or_clone(self.0).into_iter()
    }
}

impl<A, T: FromIterator<A>> FromIterator<A> for SharedSection<T> {
    fn from_iter<I: IntoIterator<Item = A>>(iter: I) -> Self {
        T::from_iter(iter).into()
    }
}

impl<T: PartialEq> PartialEq<T> for SharedSection<T> {
    fn eq(&self, other: &T) -> bool {
        self.0.as_ref() == other
    }
}
