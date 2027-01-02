//! Recipe schedules, stored as one JSON list in `kv_settings`. Local only, never synced.

use crate::StorageEngine;
use anyhow::Result;
use backtext_core::RecipeSchedule;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};

const KEY: &str = "recipe_schedules";

pub(crate) fn read_recipe_schedules(conn: &Connection) -> Result<Vec<RecipeSchedule>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value_json FROM kv_settings WHERE key = ?1",
            params![KEY],
            |row| row.get(0),
        )
        .optional()?;
    // An unreadable list must not keep the app from starting.
    Ok(raw
        .map(|s| {
            serde_json::from_str(&s).unwrap_or_else(|err| {
                eprintln!("[backtext-storage] Failed to parse recipe_schedules JSON, using an empty list: {err}");
                Vec::new()
            })
        })
        .unwrap_or_default())
}

pub(crate) fn write_recipe_schedules(conn: &Connection, list: &[RecipeSchedule]) -> Result<()> {
    conn.execute(
        "INSERT INTO kv_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
        params![KEY, serde_json::to_string(list)?, Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

impl StorageEngine {
    pub fn list_recipe_schedules(&self) -> Result<Vec<RecipeSchedule>> {
        read_recipe_schedules(&self.conn.lock())
    }

    /// Reads, changes and writes the list under one lock, so that the daemon and the user
    /// cannot overwrite each other. Nothing is written if `change` fails or changes nothing.
    pub fn update_recipe_schedules<T>(
        &self,
        change: impl FnOnce(&mut Vec<RecipeSchedule>) -> Result<T>,
    ) -> Result<T> {
        let conn = self.conn.lock();
        let mut list = read_recipe_schedules(&conn)?;
        let before = list.clone();
        let out = change(&mut list)?;
        if list != before {
            write_recipe_schedules(&conn, &list)?;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backtext_core::{Recipe, RecipeScope};

    fn schedule(id: &str, recipe_id: &str) -> RecipeSchedule {
        RecipeSchedule {
            id: id.into(),
            recipe_id: recipe_id.into(),
            time: "08:00".into(),
            weekdays: vec![1],
            enabled: true,
            created_at: Utc::now(),
            last_run_at: None,
            last_status: None,
            last_error: None,
            last_thread_id: None,
        }
    }

    #[test]
    fn list_survives_a_round_trip_and_corrupt_json() {
        let storage = StorageEngine::open_in_memory().unwrap();
        assert!(storage.list_recipe_schedules().unwrap().is_empty());
        let s = schedule("s1", "r1");
        storage
            .update_recipe_schedules(|list| {
                list.push(s.clone());
                Ok(())
            })
            .unwrap();
        assert_eq!(storage.list_recipe_schedules().unwrap(), vec![s]);

        storage
            .conn
            .lock()
            .execute(
                "UPDATE kv_settings SET value_json = '{not json' WHERE key = 'recipe_schedules'",
                [],
            )
            .unwrap();
        assert!(storage.list_recipe_schedules().unwrap().is_empty());
    }

    #[test]
    fn deleting_a_recipe_deletes_its_schedules() {
        let storage = StorageEngine::open_in_memory().unwrap();
        let mine = Recipe {
            id: "rec_mine".into(),
            slug: "/mine".into(),
            name_de: "Meins".into(),
            name_en: "Mine".into(),
            description_de: String::new(),
            description_en: String::new(),
            icon_key: "sparkles".into(),
            scope: RecipeScope::MultiMeeting,
            prompt_template: "x".into(),
            preferred_model: None,
            is_builtin: false,
            is_favorite: false,
            usage_count: 0,
        };
        storage.upsert_recipe(&mine).unwrap();
        storage
            .update_recipe_schedules(|list| {
                list.push(schedule("s1", "rec_mine"));
                list.push(schedule("s2", "other"));
                Ok(())
            })
            .unwrap();

        storage.delete_recipe("rec_mine").unwrap();
        let left = storage.list_recipe_schedules().unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, "s2");
    }
}
