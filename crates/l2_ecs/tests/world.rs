use std::{collections::HashMap, sync::Arc};

use l2_ecs::{Commands, Component, Entity, NoSuchEntity, With, Without, World};

#[derive(Clone, Copy, Debug, PartialEq)]
struct A(u32);
impl Component for A {}

#[derive(Clone, Debug, PartialEq)]
struct B(String);
impl Component for B {}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Marker;
impl Component for Marker {}

fn b(text: &str) -> B {
    B(text.into())
}

fn sorted<T: Ord>(items: impl Iterator<Item = T>) -> Vec<T> {
    let mut items: Vec<_> = items.collect();
    items.sort();
    items
}

#[test]
fn despawned_ids_stay_invalid_after_their_index_is_reused() {
    let mut world = World::new();
    let old = world.spawn(A(1));
    world.despawn(old).unwrap();
    let new = world.spawn(A(2));

    assert_ne!(old, new);
    assert!(!world.contains(old));
    assert!(world.get::<A>(old).is_none());
    assert_eq!(world.despawn(old), Err(NoSuchEntity(old)));
    assert_eq!(world.insert(old, A(3)), Err(NoSuchEntity(old)));
    assert_eq!(*world.get::<A>(new).unwrap(), A(2));
}

#[test]
fn insert_adds_and_replaces() {
    let mut world = World::new();
    let entity = world.spawn(A(1));
    world.insert(entity, (A(2), b("new"))).unwrap();
    assert_eq!(*world.get::<A>(entity).unwrap(), A(2));
    assert_eq!(*world.get::<B>(entity).unwrap(), b("new"));
}

#[test]
fn remove_returns_the_value_and_keeps_the_rest() {
    let mut world = World::new();
    let entity = world.spawn((A(1), b("one")));
    assert_eq!(world.remove::<B>(entity), Some(b("one")));
    assert_eq!(world.remove::<B>(entity), None);
    assert_eq!(*world.get::<A>(entity).unwrap(), A(1));
}

#[test]
fn bundle_order_does_not_matter_and_the_last_duplicate_wins() {
    let mut world = World::new();
    world.spawn((A(1), b("x")));
    world.spawn((b("y"), A(2)));
    let twice = world.spawn((A(3), A(4)));
    assert_eq!(world.query::<(&A, &B)>().iter().count(), 2);
    assert_eq!(*world.get::<A>(twice).unwrap(), A(4));
}

#[test]
fn queries_select_by_component_option_and_filter() {
    let mut world = World::new();
    world.spawn(A(1));
    world.spawn((A(2), Marker));
    world.spawn((A(3), b("three")));
    world.spawn(b("only b"));

    let all = |a: &A| a.0;
    assert_eq!(sorted(world.query::<&A>().iter().map(all)), [1, 2, 3]);
    let with = sorted(world.query_filtered::<&A, With<Marker>>().iter().map(all));
    assert_eq!(with, [2]);
    let neither = sorted(
        world
            .query_filtered::<&A, (Without<Marker>, Without<B>)>()
            .iter()
            .map(all),
    );
    assert_eq!(neither, [1]);
    let optional = sorted(
        world
            .query::<(&A, Option<&B>)>()
            .iter()
            .map(|(a, b)| (a.0, b.is_some())),
    );
    assert_eq!(optional, [(1, false), (2, false), (3, true)]);
}

#[test]
fn query_get_respects_the_filter() {
    let mut world = World::new();
    let plain = world.spawn(A(1));
    let marked = world.spawn((A(2), Marker));
    let mut query = world.query_filtered::<&mut A, With<Marker>>();
    assert!(query.get(plain).is_none());
    query.get(marked).unwrap().0 = 5;
    drop(query);
    assert_eq!(*world.get::<A>(marked).unwrap(), A(5));
}

#[test]
fn compatible_borrows_coexist() {
    let mut world = World::new();
    world.spawn((A(1), b("x")));
    world.spawn((A(2), Marker));
    let _write_b = world.query::<&mut B>();
    let _read_a = world.query::<&A>();
    let _also_read_a = world.query::<&A>();
    drop((_read_a, _also_read_a));
    // The same type can be written twice if the archetypes are disjoint.
    let _marked = world.query_filtered::<&mut A, With<Marker>>();
    let _unmarked = world.query_filtered::<&mut A, Without<Marker>>();
}

#[test]
#[should_panic(expected = "A: it is being written")]
fn reading_during_a_write_panics() {
    let mut world = World::new();
    let entity = world.spawn(A(1));
    let _write = world.query::<&mut A>();
    world.get::<A>(entity);
}

#[test]
#[should_panic(expected = "A: it is already in use")]
fn aliasing_within_one_query_panics() {
    let mut world = World::new();
    world.spawn(A(1));
    world.query::<(&A, &mut A)>();
}

#[test]
fn commands_run_in_order_and_skip_dead_entities() {
    let mut world = World::new();
    let keep = world.spawn(A(1));
    let kill = world.spawn(A(2));
    let mut commands = Commands::new();
    for (entity, a) in world.query::<(Entity, &A)>().iter() {
        if a.0 == 2 {
            commands.despawn(entity);
            commands.despawn(entity);
            commands.insert(entity, Marker);
        }
    }
    commands.insert(keep, (Marker, b("temporary")));
    commands.remove::<B>(keep);
    commands.spawn(A(3));
    commands.apply(&mut world);

    assert!(!world.contains(kill));
    assert!(world.get::<Marker>(keep).is_some());
    assert!(world.get::<B>(keep).is_none());
    assert_eq!(sorted(world.query::<&A>().iter().map(|a| a.0)), [1, 3]);
}

#[test]
fn every_component_is_dropped_exactly_once() {
    struct Counted(#[expect(dead_code)] Arc<()>);
    impl Component for Counted {}

    let counter = Arc::new(());
    let alive = || Arc::strong_count(&counter) - 1;
    let mut world = World::new();
    let first = world.spawn(Counted(counter.clone()));
    let second = world.spawn((Counted(counter.clone()), A(1)));
    world.spawn(Counted(counter.clone()));
    assert_eq!(alive(), 3);
    world.insert(first, Counted(counter.clone())).unwrap(); // Replaces.
    assert_eq!(alive(), 3);
    world.insert(first, A(1)).unwrap(); // Moves.
    assert_eq!(alive(), 3);
    drop(world.remove::<Counted>(second));
    assert_eq!(alive(), 2);
    world.despawn(first).unwrap();
    assert_eq!(alive(), 1);
    drop(world);
    assert_eq!(alive(), 0);
}

/// Runs random operations on a world and on a simple map, which must agree.
#[test]
fn random_operations_match_a_simple_model() {
    type Model = HashMap<Entity, (Option<A>, Option<B>, bool)>;

    fn check(world: &World, model: &Model) {
        let mut seen = 0;
        let mut query = world.query::<(Entity, Option<&A>, Option<&B>, Option<&Marker>)>();
        for (entity, a, b, marker) in query.iter() {
            let actual = (a.copied(), b.cloned(), marker.is_some());
            assert_eq!(actual, model[&entity]);
            seen += 1;
        }
        assert_eq!(seen, model.len());
        // Looking entities up by id must agree with iteration.
        for (&entity, (a, b, _)) in model {
            let (id, actual_a, actual_b, _) = query.get(entity).unwrap();
            assert_eq!(id, entity);
            assert_eq!((actual_a, actual_b), (a.as_ref(), b.as_ref()));
        }
    }

    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut random = |limit: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 32) as usize % limit
    };
    let mut world = World::new();
    let mut model = Model::new();
    let mut alive: Vec<Entity> = Vec::new();

    for step in 0..20_000 {
        let a = A(step);
        let b = B(step.to_string());
        if alive.len() < 5 || (alive.len() < 200 && random(4) == 0) {
            let (entity, expected) = match random(4) {
                0 => (world.spawn(()), (None, None, false)),
                1 => (world.spawn(a), (Some(a), None, false)),
                2 => (world.spawn((b.clone(), a)), (Some(a), Some(b), false)),
                _ => (world.spawn((Marker, b.clone())), (None, Some(b), true)),
            };
            alive.push(entity);
            assert!(model.insert(entity, expected).is_none(), "id was reused");
        } else {
            let index = random(alive.len());
            let entity = alive[index];
            let expected = model.get_mut(&entity).unwrap();
            match random(8) {
                0 => {
                    world.despawn(entity).unwrap();
                    model.remove(&entity);
                    alive.swap_remove(index);
                }
                1 => {
                    world.insert(entity, a).unwrap();
                    expected.0 = Some(a);
                }
                2 => {
                    world.insert(entity, (Marker, b.clone())).unwrap();
                    expected.1 = Some(b);
                    expected.2 = true;
                }
                3 => assert_eq!(world.remove::<A>(entity), expected.0.take()),
                4 => assert_eq!(world.remove::<B>(entity), expected.1.take()),
                5 => {
                    let removed = world.remove::<Marker>(entity).is_some();
                    assert_eq!(removed, std::mem::take(&mut expected.2));
                }
                _ => {
                    if let Some(mut value) = world.get_mut::<A>(entity) {
                        *value = a;
                        expected.0 = Some(a);
                    }
                }
            }
        }
        if step % 50 == 0 {
            check(&world, &model);
        }
    }
    check(&world, &model);
}
