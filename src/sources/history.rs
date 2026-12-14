//! Incremental index of older Fish commands. The most recent 20 still feed
//! the normal model. Prefix lookups visit a bounded part of the ordered map.
use super::command_ok;
use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
pub struct History {
    stamps: BTreeMap<String, u64>,
    order: VecDeque<(String, u64)>,
    clock: u64,
    recent: Vec<String>,
}
impl History {
    fn push(&mut self, s: &str, cap: usize) {
        self.clock += 1;
        if command_ok(s) {
            self.stamps.insert(s.to_owned(), self.clock);
            self.order.push_back((s.to_owned(), self.clock));
        }
        while self
            .order
            .front()
            .is_some_and(|(_, stamp)| self.clock - stamp >= cap as u64)
        {
            let (cmd, stamp) = self.order.pop_front().unwrap();
            if self.stamps.get(&cmd) == Some(&stamp) {
                self.stamps.remove(&cmd);
            }
        }
    }

    pub fn refresh(&mut self, recent: &[String], seed: Option<&[String]>, cap: usize) {
        if let Some(older) = seed {
            *self = Self::default();
            for cmd in older.iter().take(cap.saturating_sub(20)).rev() {
                self.push(cmd, cap)
            }
        } else if recent == self.recent {
            return;
        } else if recent.is_empty() || recent.len() < self.recent.len() {
            *self = Self::default();
        }
        // Fish moves repeated commands to the front. Avoid re-inserting
        // the unchanged tail or inflating the age of all prior entries.
        let added = if seed.is_some() {
            recent.len()
        } else {
            recent
                .iter()
                .position(|s| self.recent.first() == Some(s))
                .unwrap_or(recent.len())
        };
        for cmd in recent.iter().take(added).rev() {
            self.push(cmd, cap)
        }
        self.recent = recent.to_vec();
    }

    pub(super) fn matches(&self, line: &str) -> Vec<(&str, u64)> {
        if line.len() < 5 || !line.contains(' ') || self.stamps.contains_key(line) {
            return vec![];
        }
        let mut hits = Vec::new();
        for (cmd, n) in self
            .stamps
            .range::<str, _>((std::ops::Bound::Included(line), std::ops::Bound::Unbounded))
        {
            if !cmd.starts_with(line) {
                break;
            }
            if hits.len() == 128 {
                return vec![];
            }
            if !self.recent.contains(cmd) {
                hits.push((cmd.as_str(), self.clock - n));
            }
        }
        hits.sort_unstable_by_key(|x| x.1);
        hits.truncate(20);
        hits
    }
}
