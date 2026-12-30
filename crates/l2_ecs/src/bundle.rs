use crate::{
    Component,
    archetype::{Archetype, Column, new_column},
};

/// One or more components that are added to an entity together: any component,
/// or a tuple of bundles. If a type occurs twice, the last value wins.
pub trait Bundle: Send + 'static {
    #[doc(hidden)]
    fn columns(out: &mut Vec<Box<dyn Column>>);
    #[doc(hidden)]
    fn put(self, archetype: &mut Archetype, row: usize);
}

impl<T: Component> Bundle for T {
    fn columns(out: &mut Vec<Box<dyn Column>>) {
        out.push(new_column::<T>());
    }

    fn put(self, archetype: &mut Archetype, row: usize) {
        archetype.put(row, self);
    }
}

impl Bundle for () {
    fn columns(_: &mut Vec<Box<dyn Column>>) {}
    fn put(self, _: &mut Archetype, _: usize) {}
}

macro_rules! tuple_bundle {
    ($($B:ident $i:tt),*) => {
        impl<$($B: Bundle),*> Bundle for ($($B,)*) {
            fn columns(out: &mut Vec<Box<dyn Column>>) {
                $($B::columns(out);)*
            }

            fn put(self, archetype: &mut Archetype, row: usize) {
                $(self.$i.put(archetype, row);)*
            }
        }
    };
}

tuple_bundle!(A 0);
tuple_bundle!(A 0, B 1);
tuple_bundle!(A 0, B 1, C 2);
tuple_bundle!(A 0, B 1, C 2, D 3);
tuple_bundle!(A 0, B 1, C 2, D 3, E 4);
tuple_bundle!(A 0, B 1, C 2, D 3, E 4, F 5);
tuple_bundle!(A 0, B 1, C 2, D 3, E 4, F 5, G 6);
tuple_bundle!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);
