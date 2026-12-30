//! Decides what goes from where to where.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use ef_warehouse_world::inventory::item::Balance;
use ef_warehouse_world::variant::variant::VariantKey;

use crate::amount;
use crate::fleet::{Assembly, Contents, Storage};
use crate::items;
use crate::transfer::{Movement, Place};

/// The most stacks moved in one transaction, to stay well within the chain's
/// limits.
const MAX_STACKS: usize = 150;

/// An amount of an item type, in the chain's base units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Goods {
    pub type_id: u64,
    pub quantity: u64,
}

/// What to do, and what whoever asked for it should know.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    pub moves: Vec<Movement>,
    pub notes: Vec<String>,
}

/// An item type held, its stacks added up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub type_id: u64,
    pub quantity: u64,
    pub decimals: u8,
    /// In nano-m³.
    pub volume: u64,
}

/// What `storages` hold together, by item type, largest volume first.
pub fn lines<'a>(storages: impl IntoIterator<Item = &'a Storage>) -> Vec<Line> {
    let mut items: BTreeMap<u64, Line> = BTreeMap::new();
    for (k, b) in storages.into_iter().flat_map(|s| &s.contents) {
        let line = items.entry(k.type_id).or_insert(Line {
            type_id: k.type_id,
            quantity: 0,
            decimals: b.decimals,
            volume: 0,
        });
        line.quantity += b.quantity;
        line.volume += stack_volume(b.unit_volume, b.quantity, b.decimals);
    }
    let mut lines: Vec<Line> = items.into_values().collect();
    lines.sort_by_key(|l| std::cmp::Reverse(l.volume));
    lines
}

/// The storages of `a` that others cannot take from, by place.
fn closed(a: &Assembly) -> (Vec<Place>, Vec<&Storage>) {
    a.storages
        .iter()
        .filter(|(id, _)| !a.open.contains(id))
        .map(|(&storage, s)| {
            let assembly = a.id;
            (Place { assembly, storage }, s)
        })
        .unzip()
}

fn describe(type_id: u64, quantity: u64, decimals: u8) -> String {
    format!(
        "{} {}{}",
        amount::quantity(quantity, decimals),
        if decimals == 0 { "" } else { "kg " },
        items::name(type_id)
    )
}

/// The moves that take everything from the storages of `ship` to those of
/// `warehouse`.
pub fn store(ship: &Assembly, warehouse: &Assembly) -> Result<Plan> {
    let (places, rooms) = closed(warehouse);
    ensure!(
        !places.is_empty(),
        "others can take things out of all the storages of {}",
        warehouse.title()
    );
    let mut rooms: Vec<Storage> = rooms.into_iter().cloned().collect();
    let mut plan = Plan::default();
    let mut left = Contents::new();
    let (mut count, mut later) = (0, 0);
    for (&storage, s) in &ship.storages {
        let (placed, over) = place(&s.contents, &mut rooms);
        left.extend(over.into_iter().filter_map(|(k, quantity)| {
            let b = balance(&s.contents, &k)?.clone();
            Some((k, Balance { quantity, ..b }))
        }));
        for (to, mut stacks) in places.iter().zip(placed) {
            later += stacks.split_off(stacks.len().min(MAX_STACKS - count)).len();
            count += stacks.len();
            if !stacks.is_empty() {
                let assembly = ship.id;
                plan.moves.push(Movement {
                    from: Place { assembly, storage },
                    to: *to,
                    stacks,
                });
            }
        }
    }
    if !left.is_empty() {
        let left: Vec<String> = left
            .iter()
            .map(|(k, b)| describe(k.type_id, b.quantity, b.decimals))
            .collect();
        ensure!(
            !plan.moves.is_empty(),
            "there is no room for {}",
            left.join(", ")
        );
        plan.notes
            .push(format!("There is no room for {}.", left.join(", ")));
    }
    if later > 0 {
        plan.notes.push(format!(
            "Too many stacks for one transaction: store again to move the other {later}."
        ));
    }
    Ok(plan)
}

/// The moves that bring `wanted` from `warehouse` to storage `to` of `ship`.
pub fn withdraw(ship: &Assembly, to: u64, warehouse: &Assembly, wanted: &[Goods]) -> Result<Plan> {
    let to_place = Place {
        assembly: ship.id,
        storage: to,
    };
    ensure!(
        !ship.open.contains(&to),
        "others can take things out of storage {to} of {}",
        ship.title()
    );
    let Some(room) = ship.storages.get(&to) else {
        anyhow::bail!("{} has no storage {to}", ship.title());
    };
    let places: Vec<Place> = warehouse
        .storages
        .keys()
        .map(|&storage| Place {
            assembly: warehouse.id,
            storage,
        })
        .collect();
    let store: Vec<&Contents> = warehouse.storages.values().map(|s| &s.contents).collect();
    let decimals = |type_id| {
        store
            .iter()
            .flat_map(|c| c.iter())
            .find(|(k, _)| k.type_id == type_id)
            .map_or(0, |(_, b)| b.decimals)
    };
    for g in wanted {
        let has: u64 = store
            .iter()
            .flat_map(|c| c.iter())
            .filter(|(k, _)| k.type_id == g.type_id)
            .map(|(_, b)| b.quantity)
            .sum();
        ensure!(
            g.quantity <= has,
            "{} has only {}",
            warehouse.title(),
            describe(g.type_id, has, decimals(g.type_id))
        );
    }

    let (picked, later) = pick(&store, &room.contents, wanted);
    let count: usize = picked.iter().map(Vec::len).sum();
    ensure!(
        count <= MAX_STACKS,
        "that is {count} stacks, too many for one transaction ({MAX_STACKS}): ask for less at a \
         time"
    );
    let volume: u64 = picked
        .iter()
        .zip(&store)
        .flat_map(|(stacks, contents)| stacks.iter().map(move |s| (s, contents)))
        .map(|((key, n), contents)| {
            let b = balance(contents, key).expect("picked from this storage");
            stack_volume(b.unit_volume, *n, b.decimals)
        })
        .sum();
    ensure!(
        volume <= room.free(),
        "that takes {} m³, and there are {} m³ free on {}",
        amount::volume(volume),
        amount::volume(room.free()),
        ship.title()
    );

    let mut plan = Plan::default();
    if !later.is_empty() {
        let later: Vec<String> = later
            .iter()
            .map(|g| describe(g.type_id, g.quantity, decimals(g.type_id)))
            .collect();
        plan.notes.push(format!(
            "Not taken: {}. There would be two stacks of an item with the same quantity on the \
             ship, and then the game shows none of what is there. Take the rest off the ship \
             first, and withdraw again.",
            later.join(", ")
        ));
    }
    for g in wanted {
        let taken: u64 = picked
            .iter()
            .flatten()
            .filter(|(k, _)| k.type_id == g.type_id)
            .map(|(_, n)| n)
            .sum();
        // Units not taken are among those left for later.
        if decimals(g.type_id) > 0 && taken > 0 && taken < g.quantity {
            plan.notes.push(format!(
                "Took a little less {} than asked for, so that no two stacks have the same \
                 quantity.",
                items::name(g.type_id)
            ));
        }
    }
    plan.moves = places
        .into_iter()
        .zip(picked)
        .filter(|(_, stacks)| !stacks.is_empty())
        .map(|(from, stacks)| Movement {
            from,
            to: to_place,
            stacks,
        })
        .collect();
    Ok(plan)
}

/// The volume of a stack in nano-m³, rounded up as the contract does.
fn stack_volume(unit_volume: u64, quantity: u64, decimals: u8) -> u64 {
    let volume =
        (u128::from(unit_volume) * u128::from(quantity)).div_ceil(10u128.pow(u32::from(decimals)));
    u64::try_from(volume).expect("the contract keeps volumes within 64 bits")
}

/// The smallest amount that may be moved, or left behind, of something with
/// this many decimals: 0.01 kg, or 1 unit (the contract's `min_quantity`).
fn min_quantity(decimals: u8) -> u64 {
    10u64.pow(u32::from(decimals.saturating_sub(2)))
}

fn balance<'a>(contents: &'a Contents, key: &VariantKey) -> Option<&'a Balance> {
    contents.iter().find(|(k, _)| k == key).map(|(_, b)| b)
}

/// Whether two stacks of an item have the same quantity: the game's window
/// then lists nothing at all.
pub fn ties(contents: &Contents) -> bool {
    let mut seen = BTreeSet::new();
    contents
        .iter()
        .any(|(k, b)| !seen.insert((k.type_id, b.quantity)))
}

/// How much of a stack fits in a storage: all of it, or an amount that may be
/// moved and leaves one that may stay.
fn fitting(room: &Storage, b: &Balance, left: u64) -> u64 {
    let free = room.capacity.saturating_sub(room.used);
    if stack_volume(b.unit_volume, left, b.decimals) <= free {
        return left;
    }
    let min = min_quantity(b.decimals);
    let most = u128::from(free) * 10u128.pow(u32::from(b.decimals)) / u128::from(b.unit_volume);
    // Less than `left`, so it fits.
    let n = most as u64 / min * min;
    if left - n < min { n - min.min(n) } else { n }
}

/// Decides where in `rooms` the stacks of `source` go. Prefers a storage
/// that has the same variant (the stacks join), then one with the same item,
/// then the fullest, so that whole storages stay empty for big things; splits
/// a stack only if it fits nowhere whole. Returns the stacks for each room and
/// those left over, and leaves `rooms` as they will be.
#[allow(clippy::type_complexity)]
fn place(
    source: &Contents,
    rooms: &mut [Storage],
) -> (Vec<Vec<(VariantKey, u64)>>, Vec<(VariantKey, u64)>) {
    let mut out = vec![Vec::new(); rooms.len()];
    let mut over = Vec::new();
    let mut stacks: Vec<&(VariantKey, Balance)> = source.iter().collect();
    // Big ones first, while there is room to choose from.
    stacks.sort_by_key(|(k, b)| {
        (
            std::cmp::Reverse(stack_volume(b.unit_volume, b.quantity, b.decimals)),
            k.type_id,
            k.variant_id,
        )
    });
    for (key, b) in stacks {
        let mut order: Vec<usize> = (0..rooms.len()).collect();
        order.sort_by_key(|&i| {
            let r = &rooms[i];
            (
                fitting(r, b, b.quantity) < b.quantity,
                balance(&r.contents, key).is_none(),
                !r.contents.iter().any(|(k, _)| k.type_id == key.type_id),
                r.capacity.saturating_sub(r.used),
            )
        });
        let mut left = b.quantity;
        for i in order {
            let n = fitting(&rooms[i], b, left);
            if n == 0 {
                continue;
            }
            let r = &mut rooms[i];
            // The volume of a joined stack is at most the sum of both.
            r.used += stack_volume(b.unit_volume, n, b.decimals);
            match r.contents.iter_mut().find(|(k, _)| k == key) {
                Some((_, there)) => there.quantity += n,
                None => r.contents.push((
                    key.clone(),
                    Balance {
                        quantity: n,
                        ..b.clone()
                    },
                )),
            }
            out[i].push((key.clone(), n));
            left -= n;
            if left == 0 {
                break;
            }
        }
        if left > 0 {
            over.push((key.clone(), left));
        }
    }
    (out, over)
}

/// Splits taking `n` of a variant among the storages that have it, emptying
/// the smallest stacks first. Takes up to 0.01 kg more of a bulk material
/// where the contract does not allow the exact amount.
fn split(held: &[(usize, u64)], n: u64, min: u64) -> Vec<(usize, u64)> {
    let mut held = held.to_vec();
    held.sort_by_key(|(i, q)| (*q, *i));
    let mut left = n;
    let mut out = Vec::new();
    for (i, q) in held {
        if left == 0 {
            break;
        }
        let mut take = left.min(q);
        if take < q {
            take = take.next_multiple_of(min);
            if take > q || q - take < min {
                take = q;
            }
        }
        out.push((i, take));
        left = left.saturating_sub(take);
    }
    out
}

/// Picks `wanted` out of `store`, which has enough of everything, from the
/// variants there is most of. No two stacks of an item may end up with the
/// same quantity in `inbox`, which may have things already: to avoid it, this
/// takes a little more or less of a bulk material (steps of 0.01 kg), or
/// other variants. Returns the stacks from each storage and what had to be
/// left for another round.
fn pick(
    store: &[&Contents],
    inbox: &Contents,
    wanted: &[Goods],
) -> (Vec<Vec<(VariantKey, u64)>>, Vec<Goods>) {
    let mut out = vec![Vec::new(); store.len()];
    let mut later = Vec::new();
    for goods in wanted {
        let of_type = |c: &'_ Contents| -> Vec<(VariantKey, Balance)> {
            c.iter()
                .filter(|(k, _)| k.type_id == goods.type_id)
                .cloned()
                .collect()
        };
        let there = of_type(inbox);
        // Quantities of this item in `inbox`, by variant.
        let mut shown: BTreeMap<u64, u64> = there
            .iter()
            .map(|(k, b)| (k.variant_id, b.quantity))
            .collect();
        // What the store has of each variant, and where.
        let mut variants: BTreeMap<u64, (VariantKey, u64, Vec<_>)> = BTreeMap::new();
        for (i, contents) in store.iter().enumerate() {
            for (k, b) in of_type(contents) {
                let min = min_quantity(b.decimals);
                let (_, _, held) = variants
                    .entry(k.variant_id)
                    .or_insert_with(|| (k, min, Vec::new()));
                held.push((i, b.quantity));
            }
        }
        let mut variants: Vec<_> = variants.into_values().collect();
        let sum = |held: &[(usize, u64)]| held.iter().map(|(_, q)| q).sum::<u64>();
        variants.sort_by_key(|(k, _, held)| (std::cmp::Reverse(sum(held)), k.variant_id));

        let mut left = goods.quantity;
        for (key, min, held) in variants {
            if left == 0 {
                break;
            }
            let has = sum(&held);
            let bulk = min > 1;
            let most = left.min(has);
            // The amounts to try, best first: of a bulk material at most 2 kg
            // more or less, else any fewer units.
            let more = (1..=200)
                .map(|j| most + j * min)
                .take_while(|n| bulk && *n <= has);
            let less = (1..=if bulk { 200 } else { most })
                .map_while(|j| most.checked_sub(j * min))
                .take_while(|n| *n > 0);
            let tries = std::iter::once(most).chain(more).chain(less);
            let before = shown.get(&key.variant_id).copied().unwrap_or(0);
            let found = tries
                .map(|n| split(&held, n, min))
                .map(|parts| (sum(&parts), parts))
                .find(|(n, _)| {
                    !shown
                        .iter()
                        .any(|(v, q)| *v != key.variant_id && *q == before + n)
                });
            let Some((n, parts)) = found else {
                continue;
            };
            shown.insert(key.variant_id, before + n);
            for (i, q) in parts {
                out[i].push((key.clone(), q));
            }
            // The little that a bulk material is short of is not worth a stack.
            left = left.saturating_sub(if bulk { n.max(most) } else { n });
        }
        if left > 0 {
            later.push(Goods {
                quantity: left,
                ..*goods
            });
        }
    }
    (out, later)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::amount::KG;

    fn key(type_id: u64, variant_id: u64) -> VariantKey {
        VariantKey {
            tenant: "stillness".to_owned(),
            type_id,
            variant_id,
        }
    }

    /// Things of 1 m³ each.
    fn units_of(type_id: u64, variant_id: u64, quantity: u64) -> (VariantKey, Balance) {
        let b = Balance {
            quantity,
            unit_volume: 1_000_000_000,
            decimals: 0,
        };
        (key(type_id, variant_id), b)
    }

    /// A bulk material of 1 t/m³.
    fn kg_of(type_id: u64, variant_id: u64, kg: u64) -> (VariantKey, Balance) {
        let b = Balance {
            quantity: kg * KG,
            unit_volume: 1_000_000,
            decimals: 9,
        };
        (key(type_id, variant_id), b)
    }

    fn room(capacity: u64, contents: Contents) -> Storage {
        Storage {
            capacity: capacity * 1_000_000_000,
            used: contents
                .iter()
                .map(|(_, b)| stack_volume(b.unit_volume, b.quantity, b.decimals))
                .sum(),
            contents,
        }
    }

    fn goods(type_id: u64, quantity: u64) -> Goods {
        Goods { type_id, quantity }
    }

    #[test]
    fn places_with_the_same_things() {
        let mut rooms = vec![
            room(100, vec![]),
            room(100, vec![units_of(1, 1, 10)]),
            room(100, vec![units_of(1, 2, 5), units_of(9, 9, 30)]),
        ];
        // The same variant, the same item, and something new.
        let inbox = vec![units_of(1, 1, 3), units_of(1, 3, 20), units_of(2, 1, 1)];
        let (out, over) = place(&inbox, &mut rooms);
        assert!(over.is_empty());
        assert!(out[0].is_empty(), "{out:?}");
        assert_eq!(out[1], [(key(1, 1), 3)]);
        assert_eq!(out[2], [(key(1, 3), 20), (key(2, 1), 1)]);
    }

    #[test]
    fn splits_only_what_fits_nowhere_whole() {
        let rooms = || vec![room(10, vec![units_of(1, 1, 4)]), room(10, vec![])];
        // 8 fit whole in the empty one, though the other has the variant.
        let (out, over) = place(&vec![units_of(1, 1, 8)], &mut rooms());
        assert!(over.is_empty() && out[0].is_empty());
        assert_eq!(out[1], [(key(1, 1), 8)]);
        // 18 do not fit: 16 do, in both.
        let (out, over) = place(&vec![units_of(1, 1, 18)], &mut rooms());
        assert_eq!(out, [[(key(1, 1), 6)], [(key(1, 1), 10)]]);
        assert_eq!(over, [(key(1, 1), 2)]);
    }

    #[test]
    fn leaves_no_crumbs() {
        // Room for 1000 kg but for a thousandth of 0.01 kg.
        let mut r = room(1, vec![]);
        r.used = 10;
        let (_, b) = kg_of(1, 1, 1000);
        // Neither part may be under 0.01 kg.
        assert_eq!(fitting(&r, &b, b.quantity), 1000 * KG - KG / 100);
        r.used = 0;
        assert_eq!(fitting(&r, &b, b.quantity), 1000 * KG);
        r.used = r.capacity;
        assert_eq!(fitting(&r, &b, b.quantity), 0);

        // Likewise when taking: all rather than leaving 0.004 kg.
        let min = min_quantity(9);
        assert_eq!(min, KG / 100);
        let q = 5 * KG;
        assert_eq!(split(&[(0, q)], q - 4_000_000, min), [(0, q)]);
        assert_eq!(split(&[(0, q)], 3 * KG, min), [(0, 3 * KG)]);
        // The smallest stacks go first.
        assert_eq!(
            split(&[(0, q), (1, KG)], 3 * KG, min),
            [(1, KG), (0, 2 * KG)]
        );
    }

    #[test]
    fn picks_without_ties() {
        // Bulk: 10 of one variant and 10 of another would tie, so one gives
        // 0.01 kg more or less.
        let a = vec![kg_of(1, 1, 10), kg_of(1, 2, 10)];
        let (out, later) = pick(&[&a], &vec![], &[goods(1, 20 * KG)]);
        assert!(later.is_empty());
        let quantities: Vec<u64> = out[0].iter().map(|(_, n)| *n).collect();
        assert_eq!(quantities, [10 * KG, 10 * KG - KG / 100]);

        // Units: 3 + 3 tie, so 3 + 2 now and 1 later.
        let a = vec![units_of(2, 1, 3), units_of(2, 2, 3)];
        let (out, later) = pick(&[&a], &vec![], &[goods(2, 6)]);
        assert_eq!(out[0], [(key(2, 1), 3), (key(2, 2), 2)]);
        assert_eq!(later, [goods(2, 1)]);

        // Single items of different variants: one at a time, and none if
        // the inbox has one already.
        let a = vec![units_of(3, 1, 1), units_of(3, 2, 1)];
        let (out, later) = pick(&[&a], &vec![], &[goods(3, 2)]);
        assert_eq!((out[0].len(), later), (1, vec![goods(3, 1)]));
        let (out, later) = pick(&[&a], &vec![units_of(3, 9, 1)], &[goods(3, 1)]);
        assert!(out[0].is_empty());
        assert_eq!(later, [goods(3, 1)]);
    }

    #[test]
    fn picks_across_storages() {
        // The same variant in two storages joins in the inbox.
        let a = vec![units_of(1, 1, 3)];
        let b = vec![units_of(1, 1, 3), units_of(1, 2, 5), units_of(2, 1, 7)];
        let (out, later) = pick(&[&a, &b], &vec![], &[goods(1, 6), goods(2, 1)]);
        assert!(later.is_empty());
        assert_eq!(out[0], [(key(1, 1), 3)]);
        assert_eq!(out[1], [(key(1, 1), 3), (key(2, 1), 1)]);
    }

    #[test]
    fn sees_ties() {
        assert!(ties(&vec![units_of(1, 1, 3), units_of(1, 2, 3)]));
        assert!(!ties(&vec![units_of(1, 1, 3), units_of(2, 2, 3)]));
    }
}
