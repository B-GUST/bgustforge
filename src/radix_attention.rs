use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct RadixNode {
    pub prefix_tokens: Vec<u32>,
    pub physical_blocks: Vec<usize>,
    pub children: HashMap<u32, Arc<RadixNode>>,
}

pub struct RadixAttentionTree {
    root: Arc<RadixNode>,
}

impl RadixAttentionTree {
    pub fn new() -> Self {
        Self {
            root: Arc::new(RadixNode {
                prefix_tokens: Vec::new(),
                physical_blocks: Vec::new(),
                children: HashMap::new(),
            }),
        }
    }

    pub fn match_prefix(&self, tokens: &[u32]) -> (usize, Vec<usize>) {
        if tokens.is_empty() {
            return (0, Vec::new());
        }

        let mut current = &self.root;
        let mut matched_len = 0;
        let mut cached_blocks = Vec::new();

        while matched_len < tokens.len() {
            let next_token = tokens[matched_len];
            if let Some(child) = current.children.get(&next_token) {
                cached_blocks.extend_from_slice(&child.physical_blocks);
                matched_len += child.prefix_tokens.len();
                current = child;
            } else {
                break;
            }
        }

        (matched_len, cached_blocks)
    }

    pub fn insert_prefix(&mut self, tokens: &[u32], blocks: Vec<usize>) {
        if tokens.is_empty() {
            return;
        }

        let root_mut = Arc::make_mut(&mut self.root);
        let first_token = tokens[0];

        let node = RadixNode {
            prefix_tokens: tokens.to_vec(),
            physical_blocks: blocks,
            children: HashMap::new(),
        };

        root_mut.children.insert(first_token, Arc::new(node));
    }
}

impl Default for RadixAttentionTree {
    fn default() -> Self {
        Self::new()
    }
}
