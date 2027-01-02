mod common;

use self::common::*;
use sparsey::entity::{Entity, SparseVec, SparseVecSlot, Version};
use sparsey::World;
use std::collections::HashMap;

#[test]
fn test_extend_grouped_and_nested_groups() {
    let mut world = World::builder()
        .add_group::<(A, B)>()
        .add_group::<(A, B, C)>()
        .add_group::<(D, E)>()
        .build();

    // 1. Aligned fast path for (A, B), skip incomplete child (A, B, C).
    let pair_entities: Vec<Entity> = world
        .extend((0..32u32).map(|i| (A(i), B(i + 100))))
        .to_vec();
    assert_eq!(pair_entities.len(), 32);

    {
        let mut q_pair = world.query_all::<(Entity, &A, &B)>();
        assert!(q_pair.iter().is_dense());
        assert_eq!(q_pair.iter().count(), 32);

        let mut q_triple = world.query_all::<(Entity, &A, &B, &C)>();
        assert!(q_triple.iter().is_dense());
        assert_eq!(q_triple.iter().count(), 0);
    }

    // 2. Extend with (A, B, C): (A, B) is aligned, (A, B, C) is unaligned (fallback).
    let triple_entities: Vec<Entity> = world
        .extend((100..148u32).map(|i| (A(i), B(i + 100), C(i + 200))))
        .to_vec();
    assert_eq!(triple_entities.len(), 48);

    {
        let mut q_pair = world.query_all::<(Entity, &A, &B)>();
        assert!(q_pair.iter().is_dense());
        let pair_map: HashMap<Entity, (A, B)> =
            q_pair.iter().map(|(e, &a, &b)| (e, (a, b))).collect();
        assert_eq!(pair_map.len(), 80);

        let mut q_triple = world.query_all::<(Entity, &A, &B, &C)>();
        assert!(q_triple.iter().is_dense());
        let triple_map: HashMap<Entity, (A, B, C)> =
            q_triple.iter().map(|(e, &a, &b, &c)| (e, (a, b, c))).collect();
        assert_eq!(triple_map.len(), 48);

        for (idx, &e) in pair_entities.iter().enumerate() {
            let i = idx as u32;
            assert_eq!(pair_map.get(&e), Some(&(A(i), B(i + 100))));
            assert!(!triple_map.contains_key(&e));
        }

        for (idx, &e) in triple_entities.iter().enumerate() {
            let i = 100 + idx as u32;
            assert_eq!(triple_map.get(&e), Some(&(A(i), B(i + 100), C(i + 200))));
        }
    }

    // 3. Extend with (C,) only: incomplete for root group (A, B), must skip child (A, B, C).
    let c_only: Vec<Entity> = world.extend((0..16u32).map(|i| (C(i),))).to_vec();
    assert_eq!(c_only.len(), 16);
    assert_eq!(world.query_all::<(&A, &B, &C)>().iter().count(), 48);
    assert_eq!(world.query_all::<&C>().iter().count(), 64);

    // 4. Disjoint family (D, E) remains aligned and grouped independently.
    let de_entities: Vec<Entity> = world
        .extend((0..20u32).map(|i| (D(i), E(i * 2))))
        .to_vec();
    assert_eq!(de_entities.len(), 20);
    let mut q_de = world.query_all::<(&D, &E)>();
    assert!(q_de.iter().is_dense());
    assert_eq!(q_de.iter().count(), 20);
}

#[test]
fn test_extend_unaligned_root_group_fallback() {
    let mut world = World::builder().add_group::<(A, B)>().build();

    // Pre-populate ungrouped A components so A.len() != group.len.
    let a_only: Vec<Entity> = world.extend((0..10u32).map(|i| (A(i),))).to_vec();
    assert_eq!(a_only.len(), 10);
    assert_eq!(world.query_all::<(&A, &B)>().iter().count(), 0);

    // Extend with (A, B) must fall back to per-entity grouping and preserve all values.
    let ab: Vec<Entity> = world
        .extend((10..35u32).map(|i| (A(i), B(i + 1000))))
        .to_vec();
    assert_eq!(ab.len(), 25);

    let mut q_ab = world.query_all::<(Entity, &A, &B)>();
    assert!(q_ab.iter().is_dense());
    let grouped: HashMap<Entity, (A, B)> = q_ab.iter().map(|(e, &a, &b)| (e, (a, b))).collect();
    assert_eq!(grouped.len(), 25);

    for (idx, &e) in ab.iter().enumerate() {
        let i = 10 + idx as u32;
        assert_eq!(grouped.get(&e), Some(&(A(i), B(i + 1000))));
    }

    let mut q_a = world.query_one::<&A>();
    for (idx, &e) in a_only.iter().enumerate() {
        assert_eq!(q_a.get(e), Some(&A(idx as u32)));
        assert!(!grouped.contains_key(&e));
    }
}

#[test]
fn test_extend_unsized_empty_recycled_atomic_and_duplicates() {
    let mut world = World::builder()
        .add_group::<(A, B)>()
        .register::<C>()
        .build();

    // Empty extend on grouped world.
    assert_eq!(world.extend(core::iter::empty::<(A, B)>()), []);

    // Unsized iterator (size_hint().0 == 0).
    let mut count = 0u32;
    let unsized_iter = core::iter::from_fn(|| {
        if count < 100 {
            let i = count;
            count += 1;
            Some((A(i), B(i * 3), C(i + 1)))
        } else {
            None
        }
    });
    assert_eq!(unsized_iter.size_hint(), (0, None));
    let initial: Vec<Entity> = world.extend(unsized_iter).to_vec();
    assert_eq!(initial.len(), 100);

    // Destroy 60 entities so recycled queue has 60 entries.
    for &e in initial.iter().take(60) {
        assert!(world.destroy(e));
    }

    // Queue 5 recycled entities atomically so maintain_recycled() must run before extend.
    let atomic_entities: Vec<Entity> = (0..5).map(|_| world.create_atomic()).collect();

    // Extend with 150 entities (55 recycled + 95 fresh).
    let extended: Vec<Entity> = world
        .extend((1000..1150u32).map(|i| (A(i), B(i * 2), C(i + 5))))
        .to_vec();
    assert_eq!(extended.len(), 150);

    for &e in &atomic_entities {
        assert!(world.contains_entity(e));
        assert!(!extended.contains(&e));
        assert!(!world.contains::<&A>(e));
    }

    {
        let mut q_ab = world.query_all::<(&A, &B)>();
        assert!(q_ab.iter().is_dense());
        assert_eq!(q_ab.iter().count(), 40 + 150);

        let mut q_one = world.query_one::<(&A, &B, &C)>();
        for (idx, &e) in extended.iter().enumerate() {
            let i = 1000 + idx as u32;
            assert_eq!(q_one.get(e), Some((&A(i), &B(i * 2), &C(i + 5))));
        }
    }

    // Duplicate component types in one ComponentSet tuple on grouped world.
    let dup_entities: Vec<Entity> = world
        .extend((0..16u32).map(|i| (A(i), A(i + 500), B(i + 900))))
        .to_vec();
    assert_eq!(dup_entities.len(), 16);
    assert_eq!(world.query_all::<(&A, &B)>().iter().count(), 40 + 150 + 16);

    {
        let mut q_ab_one = world.query_one::<(&A, &B)>();
        for (idx, &e) in dup_entities.iter().enumerate() {
            let i = idx as u32;
            assert_eq!(q_ab_one.get(e), Some((&A(i + 500), &B(i + 900))));
        }
    }

    // Zero-component extend.
    let empty_comp_entities: Vec<Entity> = world.extend(core::iter::repeat_n((), 12)).to_vec();
    assert_eq!(empty_comp_entities.len(), 12);
    for &e in &empty_comp_entities {
        assert!(world.contains_entity(e));
    }
}

#[test]
fn test_sparse_vec_power_of_two_boundaries() {
    let mut seq = SparseVec::new();
    for i in 0..1_025usize {
        *seq.get_mut_or_allocate_at(i) = Some(SparseVecSlot {
            index: i as u32,
            version: Version::FIRST,
        });
    }
    for i in 0..1_025usize {
        let entity = Entity::with_index(i as u32);
        assert_eq!(seq.get(entity), Some(i as u32));
        assert_eq!(seq.get_sparse(i), Some(i as u32));
        assert!(seq.contains_sparse(i));
    }
    assert!(!seq.contains_sparse(1_025));
    assert_eq!(seq.get_sparse(1_025), None);

    let mut jumped = SparseVec::new();
    let boundaries = [
        0usize, 1, 2, 3, 4, 7, 8, 9, 15, 16, 17, 65_535, 65_536, 65_537, 131_071, 131_072,
    ];
    for &idx in &boundaries {
        *jumped.get_mut_or_allocate_at(idx) = Some(SparseVecSlot {
            index: idx as u32,
            version: Version::FIRST,
        });
        assert_eq!(jumped.get_sparse(idx), Some(idx as u32));
    }
    assert!(!jumped.contains_sparse(5));
    assert!(!jumped.contains_sparse(65_534));
    assert!(!jumped.contains_sparse(131_073));

    for &idx in &boundaries {
        let entity = Entity::with_index(idx as u32);
        assert_eq!(jumped.remove(entity), Some(idx as u32));
        assert!(!jumped.contains(entity));
    }
}
