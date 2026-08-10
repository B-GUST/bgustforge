use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct MemoryBlock {
    pub block_id: usize,
    pub token_capacity: usize,
    pub ref_count: usize,
}

#[derive(Debug)]
pub struct PagedKvCache {
    pub block_size: usize,
    pub total_blocks: usize,
    pub free_blocks: Vec<usize>,
    pub block_table: HashMap<String, Vec<usize>>,
}

impl PagedKvCache {
    pub fn new(total_blocks: usize, block_size: usize) -> Self {
        let free_blocks = (0..total_blocks).rev().collect();
        Self {
            block_size,
            total_blocks,
            free_blocks,
            block_table: HashMap::new(),
        }
    }

    pub fn allocate_for_request(&mut self, request_id: &str, num_tokens: usize) -> Result<Vec<usize>, String> {
        let needed_blocks = (num_tokens + self.block_size - 1) / self.block_size;
        if self.free_blocks.len() < needed_blocks {
            return Err(format!(
                "Insufficient VRAM/RAM blocks: requested {}, available {}",
                needed_blocks,
                self.free_blocks.len()
            ));
        }

        let mut allocated = Vec::new();
        for _ in 0..needed_blocks {
            allocated.push(self.free_blocks.pop().unwrap());
        }

        self.block_table.insert(request_id.to_string(), allocated.clone());
        Ok(allocated)
    }

    pub fn free_request(&mut self, request_id: &str) {
        if let Some(blocks) = self.block_table.remove(request_id) {
            for block in blocks {
                self.free_blocks.push(block);
            }
        }
    }

    pub fn active_requests_count(&self) -> usize {
        self.block_table.len()
    }

    pub fn free_blocks_count(&self) -> usize {
        self.free_blocks.len()
    }
}
