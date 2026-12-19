//! A small record store, in memory or saved to a JSON file.
//!
//! Rattle has no database drivers yet, so this is what a CRUD application
//! starts with. Every record gets an id and timestamps, and a store opened
//! with a path rewrites its file after each change.
//!
//! ```ignore
//! let posts: Arc<Store<Post>> = Arc::new(Store::open("data/posts.json")?);
//! let record = posts.insert(post)?;
//! ```

use crate::json::{FromJson, JsonError, ToJson, Value};
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

/// A stored value with its id and timestamps, in Unix seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Record<T> {
    pub id: u64,
    pub created_at: u64,
    pub updated_at: u64,
    pub data: T,
}

impl<T: ToJson> ToJson for Record<T> {
    /// The data's fields, after `id` and followed by the timestamps in ISO
    /// 8601. Data that isn't an object is under `"data"`.
    fn to_json(&self) -> Value {
        let mut entries = vec![("id".to_string(), Value::Int(self.id as i64))];
        match self.data.to_json() {
            Value::Object(fields) => {
                for (key, value) in fields {
                    if key.as_str() != "id"
                        && key.as_str() != "created_at"
                        && key.as_str() != "updated_at"
                    {
                        entries.push((key, value));
                    }
                }
            }
            other => entries.push(("data".to_string(), other)),
        }
        entries.push((
            "created_at".to_string(),
            Value::String(crate::time::iso_date(self.created_at)),
        ));
        entries.push((
            "updated_at".to_string(),
            Value::String(crate::time::iso_date(self.updated_at)),
        ));
        Value::Object(entries)
    }
}

/// One page of records.
#[derive(Clone, Debug, PartialEq)]
pub struct Page<T> {
    pub items: Vec<Record<T>>,
    pub total: usize,
    pub page: usize,
    pub per_page: usize,
    pub pages: usize,
}

impl<T: ToJson> ToJson for Page<T> {
    fn to_json(&self) -> Value {
        Value::Object(vec![
            (
                "items".to_string(),
                Value::Array(self.items.iter().map(|item| item.to_json()).collect()),
            ),
            ("total".to_string(), Value::Int(self.total as i64)),
            ("page".to_string(), Value::Int(self.page as i64)),
            ("per_page".to_string(), Value::Int(self.per_page as i64)),
            ("pages".to_string(), Value::Int(self.pages as i64)),
        ])
    }
}

struct Inner<T> {
    next_id: u64,
    records: BTreeMap<u64, Record<T>>,
}

/// Records of one type, safe to share between threads in an `Arc`.
pub struct Store<T> {
    inner: Mutex<Inner<T>>,
    path: Option<PathBuf>,
}

fn invalid(error: JsonError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

impl<T: ToJson + FromJson + Clone> Store<T> {
    /// A store that lives only in memory.
    pub fn memory() -> Store<T> {
        Store {
            inner: Mutex::new(Inner {
                next_id: 1,
                records: BTreeMap::new(),
            }),
            path: None,
        }
    }

    /// A store saved to a JSON file, which it reads if it exists.
    pub fn open(path: &str) -> io::Result<Store<T>> {
        let path_buf = PathBuf::from(path);
        let mut inner = Inner {
            next_id: 1,
            records: BTreeMap::new(),
        };
        if path_buf.exists() {
            let text = std::fs::read_to_string(&path_buf)?;
            let value = crate::json::parse(text.as_str()).map_err(invalid)?;
            inner.next_id = value.field::<u64>("next_id").map_err(invalid)?;
            let records: Vec<Value> = value.field("records").map_err(invalid)?;
            for record in records {
                let id: u64 = record.field("id").map_err(invalid)?;
                let created_at: u64 = record.field("created_at").map_err(invalid)?;
                let updated_at: u64 = record.field("updated_at").map_err(invalid)?;
                let data: T = record.field("data").map_err(invalid)?;
                if id >= inner.next_id {
                    inner.next_id = id.saturating_add(1);
                }
                inner.records.insert(
                    id,
                    Record {
                        id,
                        created_at,
                        updated_at,
                        data,
                    },
                );
            }
        }
        Ok(Store {
            inner: Mutex::new(inner),
            path: Some(path_buf),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner<T>> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Writes the file, if any, to a temporary file and renames it over the
    /// old one, so a crash leaves either the old or the new contents.
    fn save(&self, inner: &Inner<T>) -> io::Result<()> {
        let path = match &self.path {
            Some(path) => path,
            None => return Ok(()),
        };
        let records: Vec<Value> = inner
            .records
            .values()
            .map(|record| {
                Value::Object(vec![
                    ("id".to_string(), Value::Int(record.id as i64)),
                    (
                        "created_at".to_string(),
                        Value::Int(record.created_at as i64),
                    ),
                    (
                        "updated_at".to_string(),
                        Value::Int(record.updated_at as i64),
                    ),
                    ("data".to_string(), record.data.to_json()),
                ])
            })
            .collect();
        let document = Value::Object(vec![
            ("next_id".to_string(), Value::Int(inner.next_id as i64)),
            ("records".to_string(), Value::Array(records)),
        ]);
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut temporary = path.clone().into_os_string();
        temporary.push(format!(".tmp-{}", std::process::id()));
        let temporary = PathBuf::from(temporary);
        std::fs::write(&temporary, document.to_string_pretty().as_bytes())?;
        std::fs::rename(&temporary, path)
    }

    /// Stores a value under a new id.
    pub fn insert(&self, data: T) -> io::Result<Record<T>> {
        let mut inner = self.lock();
        let id = inner.next_id;
        let now = crate::time::unix_now();
        let record = Record {
            id,
            created_at: now,
            updated_at: now,
            data,
        };
        inner.next_id = id.saturating_add(1);
        inner.records.insert(id, record.clone());
        if let Err(error) = self.save(&inner) {
            inner.records.remove(&id);
            inner.next_id = id;
            return Err(error);
        }
        Ok(record)
    }

    pub fn get(&self, id: u64) -> Option<Record<T>> {
        self.lock().records.get(&id).cloned()
    }

    /// Every record, by id.
    pub fn list(&self) -> Vec<Record<T>> {
        self.lock().records.values().cloned().collect()
    }

    pub fn count(&self) -> usize {
        self.lock().records.len()
    }

    /// The records whose data satisfies `predicate`.
    pub fn find<P: Fn(&T) -> bool>(&self, predicate: P) -> Vec<Record<T>> {
        self.lock()
            .records
            .values()
            .filter(|record| predicate(&record.data))
            .cloned()
            .collect()
    }

    /// The first record whose data satisfies `predicate`.
    pub fn find_one<P: Fn(&T) -> bool>(&self, predicate: P) -> Option<Record<T>> {
        self.lock()
            .records
            .values()
            .find(|record| predicate(&record.data))
            .cloned()
    }

    /// Replaces a record's data. `None` if there is no such record.
    pub fn update(&self, id: u64, data: T) -> io::Result<Option<Record<T>>> {
        self.modify(id, move |current| *current = data)
    }

    /// Changes a record's data in place. `None` if there is no such record.
    pub fn modify<F: FnOnce(&mut T)>(&self, id: u64, change: F) -> io::Result<Option<Record<T>>> {
        let mut inner = self.lock();
        let previous = match inner.records.get(&id) {
            Some(record) => record.clone(),
            None => return Ok(None),
        };
        let mut next = previous.clone();
        change(&mut next.data);
        next.updated_at = crate::time::unix_now();
        inner.records.insert(id, next.clone());
        if let Err(error) = self.save(&inner) {
            inner.records.insert(id, previous);
            return Err(error);
        }
        Ok(Some(next))
    }

    /// Removes a record. `false` if there was no such record.
    pub fn delete(&self, id: u64) -> io::Result<bool> {
        let mut inner = self.lock();
        let removed = match inner.records.remove(&id) {
            Some(removed) => removed,
            None => return Ok(false),
        };
        if let Err(error) = self.save(&inner) {
            inner.records.insert(id, removed);
            return Err(error);
        }
        Ok(true)
    }

    /// One page of records by id, counting pages from 1. `per_page` is kept
    /// between 1 and 1000.
    pub fn page(&self, page: usize, per_page: usize) -> Page<T> {
        let per_page = per_page.clamp(1, 1000);
        let page = page.max(1);
        let inner = self.lock();
        let total = inner.records.len();
        let pages = if total == 0 {
            1
        } else {
            (total - 1) / per_page + 1
        };
        let skip = (page - 1).saturating_mul(per_page);
        let items = inner
            .records
            .values()
            .skip(skip)
            .take(per_page)
            .cloned()
            .collect();
        Page {
            items,
            total,
            page,
            per_page,
            pages,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    crate::json_struct! {
        #[derive(Clone, Debug, PartialEq)]
        struct Note {
            text: String,
            done: bool,
        }
    }

    fn note(text: &str) -> Note {
        Note {
            text: text.to_string(),
            done: false,
        }
    }

    #[test]
    fn crud_in_memory() {
        let store: Store<Note> = Store::memory();
        let a = store.insert(note("a")).unwrap();
        let b = store.insert(note("b")).unwrap();
        assert_eq!((a.id, b.id), (1, 2));
        assert_eq!(store.get(2).unwrap().data.text, "b");
        assert_eq!(store.count(), 2);
        let changed = store.modify(1, |n| n.done = true).unwrap().unwrap();
        assert!(changed.data.done);
        assert!(store.update(9, note("x")).unwrap().is_none());
        assert_eq!(store.find(|n| n.done).len(), 1);
        assert!(store.delete(1).unwrap());
        assert!(!store.delete(1).unwrap());
        assert_eq!(store.insert(note("c")).unwrap().id, 3);
        let json = store.get(3).unwrap().to_json();
        assert_eq!(json.get("id"), Some(&Value::Int(3)));
        assert_eq!(json.get("text").and_then(|v| v.as_str()), Some("c"));
        assert!(json
            .get("created_at")
            .and_then(|v| v.as_str())
            .unwrap()
            .ends_with('Z'));
    }

    #[test]
    fn pages() {
        let store: Store<Note> = Store::memory();
        for i in 0..5 {
            store.insert(note(format!("n{}", i).as_str())).unwrap();
        }
        let page = store.page(2, 2);
        assert_eq!((page.total, page.pages, page.items.len()), (5, 3, 2));
        assert_eq!(page.items[0].id, 3);
        assert!(store.page(10, 2).items.is_empty());
        assert_eq!(store.page(0, 0).per_page, 1);
        let json = page.to_json();
        assert_eq!(json.get("pages"), Some(&Value::Int(3)));
    }

    #[test]
    fn persists_to_a_file() {
        let dir = std::env::temp_dir().join(format!("rattle-web-store-{}", std::process::id()));
        let path = dir.join("notes.json");
        let path_text = path.to_str().unwrap().to_string();
        {
            let store: Store<Note> = Store::open(path_text.as_str()).unwrap();
            store.insert(note("kept")).unwrap();
            store.insert(note("gone")).unwrap();
            store.delete(2).unwrap();
        }
        let store: Store<Note> = Store::open(path_text.as_str()).unwrap();
        assert_eq!(store.list().len(), 1);
        assert_eq!(store.get(1).unwrap().data.text, "kept");
        assert_eq!(store.insert(note("new")).unwrap().id, 3);
        std::fs::write(&path, "{broken").unwrap();
        assert!(Store::<Note>::open(path_text.as_str()).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shares_between_threads() {
        let store: std::sync::Arc<Store<Note>> = std::sync::Arc::new(Store::memory());
        let mut threads = Vec::new();
        for _ in 0..4 {
            let store = store.clone();
            threads.push(std::thread::spawn(move || {
                for _ in 0..25 {
                    store.insert(note("x")).unwrap();
                }
            }));
        }
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(store.count(), 100);
    }
}
