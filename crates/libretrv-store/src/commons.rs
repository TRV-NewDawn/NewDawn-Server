//! What the hubs' Community Chest holds (schema version 91): one storage, which every hub's world
//! thread reads and writes on a connection of its own. So no thread keeps it, and a move is
//! written only over the slots as the mover's thread read them.

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::encoding::json_param;
use crate::items::{self, check_stack, chest_row_from_row};
use crate::{AccountId, ChestRow, ItemRow, ItemSource, Result, Store, StoreError};

/// The Community Chest of the hubs; obtained from [`Store::commons`].
pub struct Commons<'s> {
    pub(crate) store: &'s mut Store,
}

/// One slot a move changes: what was read there, and what it holds after.
#[derive(Clone, Debug, PartialEq)]
pub struct CommonsSlot {
    pub slot: u32,
    pub before: Option<ChestRow>,
    pub after: Option<ChestRow>,
}

/// A take, counted for its account: the game day it is on, and how many a day it may have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommonsTake {
    pub day: i64,
    pub most: u32,
}

const READ: &str = "SELECT slot, prefab, count, data_json FROM commons_items";

impl Commons<'_> {
    /// Every item it holds, by slot.
    pub fn load(&self) -> Result<Vec<ChestRow>> {
        let mut statement = (self.store.conn).prepare_cached(&format!("{READ} ORDER BY slot"))?;
        let rows = statement
            .query_map([], chest_row_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// A move between `account`'s player and the chest, in one transaction, all or none: the
    /// player's slots as [`crate::Items::write`] writes them, the chest's `slots`, and its `take`.
    /// It is [`StoreError::CommonsChanged`] when a slot no longer holds what was read there, and
    /// [`StoreError::CommonsTaken`] for a take beyond the day's.
    pub fn commit(
        &mut self,
        account: AccountId,
        (filled, emptied): (&[ItemRow], &[(u32, u32)]),
        slots: &[CommonsSlot],
        take: Option<CommonsTake>,
    ) -> Result<()> {
        // It reads before it writes: a write of another connection between the two is no option.
        let tx = (self.store.conn).transaction_with_behavior(TransactionBehavior::Immediate)?;
        for CommonsSlot {
            slot,
            before,
            after,
        } in slots
        {
            let held = tx
                .prepare_cached(&format!("{READ} WHERE slot = ?1"))?
                .query_row([slot], chest_row_from_row)
                .optional()?;
            if held != *before {
                return Err(StoreError::CommonsChanged);
            }
            match after {
                Some(row) => {
                    check_stack(&row.prefab, row.count)?;
                    tx.prepare_cached(
                        "INSERT INTO commons_items (slot, prefab, count, data_json)
                         VALUES (?1, ?2, ?3, ?4)
                         ON CONFLICT (slot) DO UPDATE SET prefab = excluded.prefab,
                             count = excluded.count, data_json = excluded.data_json",
                    )?
                    .execute(params![
                        slot,
                        row.prefab,
                        row.count,
                        json_param(row.data.as_ref())
                    ])?
                }
                None => tx
                    .prepare_cached("DELETE FROM commons_items WHERE slot = ?1")?
                    .execute([slot])?,
            };
        }
        if let Some(CommonsTake { day, most }) = take {
            let taken: u32 = tx
                .prepare_cached(
                    "INSERT INTO commons_takes (account_id, day, taken) VALUES (?1, ?2, 1)
                     ON CONFLICT (account_id) DO UPDATE SET day = excluded.day,
                         taken = CASE WHEN day = excluded.day THEN taken + 1 ELSE 1 END
                     RETURNING taken",
                )?
                .query_row(params![account, day], |row| row.get(0))?;
            if taken > most {
                return Err(StoreError::CommonsTaken);
            }
        }
        items::write(&tx, account, filled, emptied, ItemSource::World)?;
        tx.commit()?;
        Ok(())
    }
}
