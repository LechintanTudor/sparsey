use crate::component::{ComponentSparseSet, GroupMask, QueryMask};
use crate::entity::Entity;
use atomic_refcell::AtomicRefCell;
use core::ops::Range;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Group {
    pub metadata: GroupMetadata,
    pub len: usize,
}

/// Example:
///
/// Say we have a family made of two groups:
/// - Group 0: (A, B)
/// - Group 1: (A, B, C, D)
///
/// For 'Group 1', we get such a `GroupMetadata` struct:
///
/// ```text
/// storages: A B C D
///           ^   ^   ^
///           |   |   +-- storage_end = storage_start + 4
///           |   +------ new_storage_start = storage_start + 2
///           +---------- storage_start
/// ```
#[derive(Clone, Copy, Debug)]
pub(crate) struct GroupMetadata {
    pub storage_start: usize,
    pub new_storage_start: usize,
    pub storage_end: usize,
    pub skip_mask: GroupMask,
    pub include_mask: QueryMask,
    pub exclude_mask: QueryMask,
}

impl GroupMetadata {
    #[inline]
    #[must_use]
    pub fn storage_range(&self) -> Range<usize> {
        self.storage_start..self.storage_end
    }

    #[inline]
    #[must_use]
    pub fn new_storage_range(&self) -> Range<usize> {
        self.new_storage_start..self.storage_end
    }
}

pub(crate) unsafe fn aligned_groups(
    components: &mut [AtomicRefCell<ComponentSparseSet>],
    groups: &[Group],
    group_mask: GroupMask,
) -> GroupMask {
    let mut aligned = 0u64;

    for group_index in group_mask.iter_bit_indexes() {
        let group = unsafe { groups.get_unchecked(group_index as usize) };
        let is_aligned = components[group.metadata.storage_range()]
            .iter_mut()
            .all(|sparse_set| sparse_set.get_mut().len() == group.len);

        if is_aligned {
            aligned |= 1u64 << group_index;
        }
    }

    GroupMask(aligned)
}

pub(crate) unsafe fn group_slice(
    components: &mut [AtomicRefCell<ComponentSparseSet>],
    groups: &mut [Group],
    group_mask: GroupMask,
    aligned_before: GroupMask,
    entities: &[Entity],
) {
    let Some(&first_entity) = entities.first() else {
        return;
    };

    let mut remaining_mask = GroupMask::EMPTY;
    let mut group_index_iter = group_mask.iter_bit_indexes();

    while let Some(group_index) = group_index_iter.next() {
        let group = unsafe { groups.get_unchecked_mut(group_index as usize) };

        let has_new_components = components[group.metadata.new_storage_range()]
            .iter_mut()
            .all(|sparse_set| sparse_set.get_mut().contains(first_entity));

        if !has_new_components {
            group_index_iter.0 &= group.metadata.skip_mask.0;
            continue;
        }

        let bit = 1u64 << group_index;
        if (aligned_before.0 & bit) != 0 {
            let old_len = group.len;
            let new_len = old_len + entities.len();

            debug_assert!(components[group.metadata.storage_range()]
                .iter_mut()
                .all(|sparse_set| {
                    let s = sparse_set.get_mut();
                    s.len() == new_len && s.entities()[old_len..new_len] == *entities
                }));

            group.len = new_len;
        } else {
            remaining_mask.0 |= bit;
        }
    }

    if remaining_mask != GroupMask::EMPTY {
        for &entity in entities {
            unsafe {
                group(components, groups, remaining_mask, entity);
            }
        }
    }
}

pub(crate) unsafe fn group(
    components: &mut [AtomicRefCell<ComponentSparseSet>],
    groups: &mut [Group],
    group_mask: GroupMask,
    entity: Entity,
) {
    let mut group_index_iter = group_mask.iter_bit_indexes();

    while let Some(group_index) = group_index_iter.next() {
        let group = groups.get_unchecked_mut(group_index as usize);

        let status = get_group_status(
            &mut components[group.metadata.new_storage_range()],
            group.len,
            entity,
        );

        match status {
            GroupStatus::Incomplete => {
                group_index_iter.0 &= group.metadata.skip_mask.0;
            }
            GroupStatus::Ungrouped => {
                group_components(
                    &mut components[group.metadata.storage_range()],
                    &mut group.len,
                    entity,
                );
            }
            GroupStatus::Grouped => (),
        }
    }
}

pub(crate) unsafe fn ungroup(
    components: &mut [AtomicRefCell<ComponentSparseSet>],
    groups: &mut [Group],
    group_mask: GroupMask,
    entity: Entity,
) {
    for group_index in group_mask.iter_bit_indexes().rev() {
        let group = groups.get_unchecked_mut(group_index as usize);

        let status = get_group_status(
            &mut components[group.metadata.new_storage_range()],
            group.len,
            entity,
        );

        if status == GroupStatus::Grouped {
            ungroup_components(
                &mut components[group.metadata.storage_range()],
                &mut group.len,
                entity,
            );
        }
    }
}

pub(crate) unsafe fn ungroup_all(
    components: &mut [AtomicRefCell<ComponentSparseSet>],
    groups: &mut [Group],
    entity: Entity,
) {
    for group in groups.iter_mut().rev() {
        let status = get_group_status(
            &mut components[group.metadata.new_storage_range()],
            group.len,
            entity,
        );

        if status == GroupStatus::Grouped {
            ungroup_components(
                &mut components[group.metadata.storage_range()],
                &mut group.len,
                entity,
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum GroupStatus {
    Incomplete,
    Ungrouped,
    Grouped,
}

unsafe fn get_group_status(
    components: &mut [AtomicRefCell<ComponentSparseSet>],
    group_len: usize,
    entity: Entity,
) -> GroupStatus {
    let (first, others) = components.split_first_mut().unwrap_unchecked();

    let status = match first.get_mut().sparse().get(entity) {
        Some(dense) => {
            if (dense as usize) < group_len {
                GroupStatus::Grouped
            } else {
                GroupStatus::Ungrouped
            }
        }
        None => return GroupStatus::Incomplete,
    };

    let sparse = entity.sparse();

    if others
        .iter_mut()
        .all(|sparse_set| sparse_set.get_mut().sparse().contains_sparse(sparse))
    {
        status
    } else {
        GroupStatus::Incomplete
    }
}

#[inline]
unsafe fn group_components(
    components: &mut [AtomicRefCell<ComponentSparseSet>],
    group_len: &mut usize,
    entity: Entity,
) {
    let swap_index = *group_len;
    let sparse = entity.sparse();

    components
        .iter_mut()
        .map(AtomicRefCell::get_mut)
        .for_each(|sparse_set| {
            let dense = sparse_set.sparse().get_sparse_unchecked(sparse);

            if dense != swap_index {
                sparse_set.swap(dense, swap_index);
            }
        });

    *group_len += 1;
}

#[inline]
unsafe fn ungroup_components(
    components: &mut [AtomicRefCell<ComponentSparseSet>],
    group_len: &mut usize,
    entity: Entity,
) {
    *group_len -= 1;
    let swap_index = *group_len;
    let sparse = entity.sparse();

    components
        .iter_mut()
        .map(AtomicRefCell::get_mut)
        .for_each(|sparse_set| {
            let dense = sparse_set.sparse().get_sparse_unchecked(sparse);

            if dense != swap_index {
                sparse_set.swap(dense, swap_index);
            }
        });
}
