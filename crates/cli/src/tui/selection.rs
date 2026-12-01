//! Selection queue for batch installs. Queues are kept per target instance
//! and survive searches, pages, filters and screen changes; with persistent
//! selections on (the default) they also survive restarts, saved in
//! `<data>/tui/selections.json`. Nothing is downloaded until the user starts
//! the batch, and a restored queue never starts one by itself.
//!
//! Saving is atomic and locked; another launcher process's edits to other
//! instances are merged (a per-file generation counter), never overwritten.
use super::i18n::{t, tf};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use tui_mc_core::{Error, Result, content::ContentKind};

/// Same bound as the core planner (`MAX_PLAN_ITEMS`).
pub const MAX_QUEUE: usize = tui_mc_core::content::MAX_PLAN_ITEMS;
const SCHEMA: u32 = 1;
pub const FILE: &str = "selections.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueItem {
    pub project_id: String,
    pub slug: String,
    pub title: String,
    pub kind: ContentKind,
    /// Exact version `(id, number)`; `None` = newest in the policy.
    pub version: Option<(String, String)>,
    /// When it was selected (Unix seconds; 0 when unknown).
    #[serde(default)]
    pub added: u64,
    /// Why a restored entry needs attention (deleted project, incompatible
    /// version, installed meanwhile). Never saved; set by the startup check.
    #[serde(skip)]
    pub stale: Option<String>,
}

#[derive(Debug, Default)]
pub struct Selection {
    queues: BTreeMap<String, Vec<QueueItem>>,
    /// Instances whose queue changed since the last save.
    changed: BTreeSet<String>,
    /// Generation of the file this state was last read from or saved to.
    generation: u64,
    /// Incremented by every change (a failed save is retried only after
    /// the next change, never on every event).
    revision: u64,
}

#[derive(Serialize, Deserialize)]
struct SelectionFile {
    schema: u32,
    generation: u64,
    queues: BTreeMap<String, Vec<QueueItem>>,
}

impl Selection {
    pub fn dirty(&self) -> bool {
        !self.changed.is_empty()
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn instances(&self) -> Vec<String> {
        self.queues.keys().cloned().collect()
    }
    pub fn mark_stale(&mut self, instance: &str, project: &str, why: Option<String>) {
        if let Some(i) = self
            .queues
            .get_mut(instance)
            .and_then(|q| q.iter_mut().find(|i| i.project_id == project))
        {
            i.stale = why;
        }
    }
    /// Drop the queues of instances that no longer exist; returns them.
    pub fn drop_missing(&mut self, existing: &BTreeSet<String>) -> Vec<String> {
        let gone: Vec<String> = self
            .queues
            .keys()
            .filter(|k| !existing.contains(*k))
            .cloned()
            .collect();
        for g in &gone {
            self.queues.remove(g);
            self.changed.insert(g.clone());
            self.revision += 1;
        }
        gone
    }
    /// Save every queue on the next save (persistence just turned on).
    pub fn mark_all_changed(&mut self) {
        self.changed.extend(self.queues.keys().cloned());
        self.revision += 1;
    }
    pub fn clear_all(&mut self) {
        self.changed.extend(self.queues.keys().cloned());
        self.revision += 1;
        self.queues.clear();
    }
    /// Load saved queues. A missing file is an empty selection; an invalid
    /// one is kept aside (reported in the returned warning), never deleted.
    pub fn load(path: &Path) -> (Self, Option<String>) {
        match super::persist::read(path) {
            Ok(None) => (Self::default(), None),
            Ok(Some(bytes)) => match serde_json::from_slice::<SelectionFile>(&bytes) {
                Ok(f) if f.schema == SCHEMA => {
                    let mut queues = f.queues;
                    for q in queues.values_mut() {
                        q.truncate(MAX_QUEUE);
                    }
                    queues.retain(|_, q| !q.is_empty());
                    (
                        Self {
                            queues,
                            changed: BTreeSet::new(),
                            generation: f.generation,
                            revision: 0,
                        },
                        None,
                    )
                }
                Ok(f) => (
                    Self::default(),
                    Some(tf(
                        "state.selections_schema",
                        &[("schema", &f.schema), ("supported", &SCHEMA)],
                    )),
                ),
                Err(_) => {
                    let w = match super::persist::keep_aside(path) {
                        Ok(a) => tf("state.selections_kept_aside", &[("path", &a.display())]),
                        Err(e) => tf("state.selections_unreadable", &[("error", &e)]),
                    };
                    (Self::default(), Some(w))
                }
            },
            Err(e) => (
                Self::default(),
                Some(tf("state.selections_not_loaded", &[("error", &e)])),
            ),
        }
    }
    /// Save the changed queues. Under the lock, a file saved meanwhile by
    /// another process is re-read: its queues are kept for every instance
    /// this process did not change, and adopted here.
    pub fn save(&mut self, path: &Path) -> Result<()> {
        if self.changed.is_empty() {
            return Ok(());
        }
        let lock = super::persist::lock(path)?;
        let result = (|| {
            let current = match super::persist::read(path) {
                Ok(Some(b)) => match serde_json::from_slice::<SelectionFile>(&b) {
                    Ok(f) if f.schema != SCHEMA => {
                        // Written by a newer version: never overwritten.
                        return Err(Error::Invalid(t("state.selections_newer").into()));
                    }
                    Ok(f) => Some(f),
                    Err(_) => {
                        super::persist::keep_aside(path)?;
                        None
                    }
                },
                Ok(None) => None,
                Err(Error::Document { .. }) => {
                    super::persist::keep_aside(path)?;
                    None
                }
                Err(e) => return Err(e),
            };
            let mut queues = match current {
                Some(f) if f.schema == SCHEMA && f.generation != self.generation => {
                    let mut merged = f.queues;
                    for inst in &self.changed {
                        match self.queues.get(inst) {
                            Some(q) if !q.is_empty() => {
                                merged.insert(inst.clone(), q.clone());
                            }
                            _ => {
                                merged.remove(inst);
                            }
                        }
                    }
                    merged
                }
                _ => self.queues.clone(),
            };
            queues.retain(|_, q| !q.is_empty());
            let generation = self.generation.max(current_generation(path)) + 1;
            let file = SelectionFile {
                schema: SCHEMA,
                generation,
                queues: queues.clone(),
            };
            let bytes = serde_json::to_vec_pretty(&file)
                .map_err(|_| Error::Unsupported("serialize selections"))?;
            super::persist::write(path, &bytes)?;
            // Keep stale marks of entries we already had.
            for (inst, q) in &mut queues {
                if let Some(old) = self.queues.get(inst) {
                    for i in q.iter_mut() {
                        i.stale = old
                            .iter()
                            .find(|o| o.project_id == i.project_id)
                            .and_then(|o| o.stale.clone());
                    }
                }
            }
            self.queues = queues;
            self.generation = generation;
            self.changed.clear();
            Ok(())
        })();
        lock.finish(result)
    }
    pub fn items(&self, instance: &str) -> &[QueueItem] {
        self.queues.get(instance).map_or(&[], Vec::as_slice)
    }
    pub fn count(&self, instance: &str) -> usize {
        self.items(instance).len()
    }
    pub fn contains(&self, instance: &str, project: &str) -> bool {
        self.items(instance).iter().any(|i| i.project_id == project)
    }
    /// Toggle; returns `Ok(true)` when added. Duplicates are impossible.
    pub fn toggle(
        &mut self,
        instance: &str,
        mut item: QueueItem,
    ) -> std::result::Result<bool, String> {
        self.changed.insert(instance.to_owned());
        self.revision += 1;
        if item.added == 0 {
            item.added = super::now_secs();
        }
        let q = self.queues.entry(instance.to_owned()).or_default();
        if let Some(i) = q.iter().position(|x| x.project_id == item.project_id) {
            q.remove(i);
            return Ok(false);
        }
        if q.len() >= MAX_QUEUE {
            return Err(tf("state.selection_limit", &[("n", &MAX_QUEUE)]));
        }
        q.push(item);
        Ok(true)
    }
    pub fn add(&mut self, instance: &str, item: QueueItem) -> std::result::Result<bool, String> {
        if self.contains(instance, &item.project_id) {
            return Ok(false);
        }
        self.toggle(instance, item)
    }
    pub fn remove(&mut self, instance: &str, project: &str) {
        self.changed.insert(instance.to_owned());
        self.revision += 1;
        if let Some(q) = self.queues.get_mut(instance) {
            q.retain(|i| i.project_id != project);
        }
    }
    pub fn clear(&mut self, instance: &str) {
        self.changed.insert(instance.to_owned());
        self.revision += 1;
        self.queues.remove(instance);
    }
    pub fn set_version(
        &mut self,
        instance: &str,
        project: &str,
        version: Option<(String, String)>,
    ) {
        self.changed.insert(instance.to_owned());
        self.revision += 1;
        if let Some(i) = self
            .queues
            .get_mut(instance)
            .and_then(|q| q.iter_mut().find(|i| i.project_id == project))
        {
            i.version = version;
        }
    }
    /// Content kinds present, in a fixed order (one plan per kind).
    pub fn kinds(&self, instance: &str) -> Vec<ContentKind> {
        let mut k: Vec<ContentKind> = self.items(instance).iter().map(|i| i.kind).collect();
        k.sort();
        k.dedup();
        k
    }
    pub fn requests(&self, instance: &str, kind: ContentKind) -> Vec<(String, Option<String>)> {
        self.items(instance)
            .iter()
            .filter(|i| i.kind == kind)
            .map(|i| {
                (
                    i.project_id.clone(),
                    i.version.as_ref().map(|v| v.0.clone()),
                )
            })
            .collect()
    }
    /// After a successful batch: drop what was installed, keep the rest.
    pub fn finish(&mut self, instance: &str, installed_or_skipped: &[String]) {
        self.changed.insert(instance.to_owned());
        self.revision += 1;
        if let Some(q) = self.queues.get_mut(instance) {
            q.retain(|i| !installed_or_skipped.contains(&i.project_id));
            if q.is_empty() {
                self.queues.remove(instance);
            }
        }
    }
}

fn current_generation(path: &Path) -> u64 {
    super::persist::read(path)
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice::<SelectionFile>(&b).ok())
        .map_or(0, |f| f.generation)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(p: &str, kind: ContentKind) -> QueueItem {
        QueueItem {
            project_id: p.into(),
            slug: p.to_lowercase(),
            title: p.into(),
            kind,
            version: None,
            added: 0,
            stale: None,
        }
    }
    #[test]
    fn queues_are_per_instance_deduplicated_and_bounded() {
        let mut s = Selection::default();
        assert_eq!(s.toggle("a", item("SODIUM", ContentKind::Mod)), Ok(true));
        assert_eq!(
            s.add("a", item("SODIUM", ContentKind::Mod)),
            Ok(false),
            "no duplicates"
        );
        assert_eq!(s.toggle("a", item("IRIS", ContentKind::Mod)), Ok(true));
        assert_eq!(s.toggle("a", item("COMP", ContentKind::Shader)), Ok(true));
        assert_eq!(s.count("a"), 3);
        assert_eq!(s.count("b"), 0, "queues belong to their instance");
        assert_eq!(s.kinds("a"), [ContentKind::Mod, ContentKind::Shader]);
        s.set_version("a", "IRIS", Some(("v1".into(), "1.7.6".into())));
        assert_eq!(
            s.requests("a", ContentKind::Mod),
            [("SODIUM".into(), None), ("IRIS".into(), Some("v1".into()))]
        );
        assert_eq!(
            s.toggle("a", item("SODIUM", ContentKind::Mod)),
            Ok(false),
            "toggle removes"
        );
        s.finish("a", &["IRIS".into()]);
        assert_eq!(s.items("a").len(), 1);
        for i in 0..MAX_QUEUE {
            let _ = s.add("b", item(&format!("P{i}"), ContentKind::Mod));
        }
        assert!(s.add("b", item("ONE-MORE", ContentKind::Mod)).is_err());
        s.clear("b");
        assert_eq!(s.count("b"), 0);
    }
}
