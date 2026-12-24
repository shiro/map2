//! A trie over reversed character sequences: finds the longest mapped suffix of a text buffer.

use std::collections::HashMap;

#[derive(Clone)]
struct Node<V> {
    value: Option<V>,
    children: HashMap<char, Node<V>>,
}

impl<V> Default for Node<V> {
    fn default() -> Self {
        Self { value: None, children: HashMap::new() }
    }
}

#[derive(Clone)]
pub struct SuffixTree<V> {
    root: Node<V>,
}

impl<V> Default for SuffixTree<V> {
    fn default() -> Self {
        Self { root: Node::default() }
    }
}

impl<V> SuffixTree<V> {
    pub fn insert(&mut self, key: &[char], value: V) {
        let mut node = &mut self.root;
        for c in key.iter().rev() {
            node = node.children.entry(*c).or_default();
        }
        node.value = Some(value);
    }

    /// The longest key that is a suffix of `text`, as (length in chars, value).
    pub fn longest_suffix(&self, text: &[char]) -> Option<(usize, &V)> {
        let mut node = &self.root;
        let mut best = None;
        for (i, c) in text.iter().rev().enumerate() {
            match node.children.get(c) {
                Some(n) => node = n,
                None => break,
            }
            if let Some(v) = &node.value {
                best = Some((i + 1, v));
            }
        }
        best
    }

    pub fn clear(&mut self) {
        self.root = Node::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn longest_suffix() {
        let mut t = SuffixTree::default();
        t.insert(&chars("lo"), 1);
        t.insert(&chars("hello"), 2);
        t.insert(&chars("café"), 3);
        assert_eq!(t.longest_suffix(&chars("say hello")), Some((5, &2)));
        assert_eq!(t.longest_suffix(&chars("yolo")), Some((2, &1)));
        assert_eq!(t.longest_suffix(&chars("hell")), None);
        assert_eq!(t.longest_suffix(&chars("un café")), Some((4, &3)));
        t.clear();
        assert_eq!(t.longest_suffix(&chars("hello")), None);
    }
}
