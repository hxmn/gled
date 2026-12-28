//! Jump labels: stable two-letter home-row labels for job and pipeline rows (PLAN-0015).

use std::collections::{HashMap, VecDeque};

const KEYS: &[u8] = b"asdfghjkl";
const CAPACITY: usize = KEYS.len() * KEYS.len();

fn nth(index: usize) -> String {
    let (a, b) = (KEYS[index / KEYS.len()], KEYS[index % KEYS.len()]);
    String::from_utf8(vec![a, b]).expect("ASCII")
}

/// Whether `key` can start or continue a label.
pub fn is_label_key(key: char) -> bool {
    key.is_ascii() && KEYS.contains(&(key as u8))
}

#[derive(Debug, Default)]
pub struct Labels {
    by_key: HashMap<String, String>,
    by_label: HashMap<String, String>,
    order: VecDeque<String>,
    free: Vec<String>,
    next: usize,
}

impl Labels {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.by_key.get(key).map(String::as_str)
    }

    /// The row key with this label.
    pub fn lookup(&self, label: &str) -> Option<&str> {
        self.by_label.get(label).map(String::as_str)
    }

    /// The label of `key`, assigning one if needed. When all 81 are taken, the oldest is reused.
    pub fn assign(&mut self, key: &str) -> String {
        if let Some(l) = self.by_key.get(key) {
            return l.clone();
        }
        let label = if let Some(l) = self.free.pop() {
            l
        } else if self.next < CAPACITY {
            self.next += 1;
            nth(self.next - 1)
        } else {
            let old = self.order.pop_front().expect("labels in use");
            let l = self.by_key.remove(&old).expect("assigned");
            self.by_label.remove(&l);
            l
        };
        self.by_key.insert(key.to_string(), label.clone());
        self.by_label.insert(label.clone(), key.to_string());
        self.order.push_back(key.to_string());
        label
    }

    /// Give the label of a dropped row back.
    pub fn release(&mut self, key: &str) {
        if let Some(l) = self.by_key.remove(key) {
            self.by_label.remove(&l);
            self.order.retain(|k| k != key);
            self.free.push(l);
        }
    }

    /// Whether any label starts with `prefix`.
    pub fn any_with_prefix(&self, prefix: &str) -> bool {
        self.by_label.keys().any(|l| l.starts_with(prefix))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_stable_and_reused_after_release() {
        let mut l = Labels::default();
        assert_eq!(l.assign("job:1"), "aa");
        assert_eq!(l.assign("job:2"), "as");
        assert_eq!(l.assign("job:1"), "aa", "stable");
        assert_eq!(l.lookup("as"), Some("job:2"));
        l.release("job:1");
        assert_eq!(l.lookup("aa"), None);
        assert_eq!(l.assign("job:3"), "aa", "released labels are reused first");
        assert!(l.any_with_prefix("a"));
        assert!(!l.any_with_prefix("s"));
        assert!(is_label_key('k') && !is_label_key('q'));
    }

    #[test]
    fn oldest_label_is_evicted_when_full() {
        let mut l = Labels::default();
        for i in 0..CAPACITY {
            l.assign(&format!("job:{i}"));
        }
        assert_eq!(l.get("job:80"), Some("ll"));
        assert_eq!(l.assign("job:new"), "aa");
        assert_eq!(l.get("job:0"), None);
        assert_eq!(l.lookup("aa"), Some("job:new"));
    }
}
