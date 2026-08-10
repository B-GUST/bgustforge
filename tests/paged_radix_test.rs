use bgustforge::paged_kv_cache::PagedKvCache;
use bgustforge::radix_attention::RadixAttentionTree;

#[test]
fn test_paged_kv_cache_allocation() {
    let mut cache = PagedKvCache::new(100, 16);
    assert_eq!(cache.free_blocks_count(), 100);

    let blocks = cache.allocate_for_request("req_001", 35).unwrap();
    assert_eq!(blocks.len(), 3); // 35 tokens / 16 block_size = 3 blocks
    assert_eq!(cache.free_blocks_count(), 97);
    assert_eq!(cache.active_requests_count(), 1);

    cache.free_request("req_001");
    assert_eq!(cache.free_blocks_count(), 100);
}

#[test]
fn test_radix_attention_prefix_cache() {
    let mut tree = RadixAttentionTree::new();
    let system_prompt_tokens = vec![101, 2054, 2001, 2003]; // e.g. "System Prompt"
    let kv_blocks = vec![0, 1];

    tree.insert_prefix(&system_prompt_tokens, kv_blocks.clone());

    let (matched_len, cached_blocks) = tree.match_prefix(&system_prompt_tokens);
    assert_eq!(matched_len, 4);
    assert_eq!(cached_blocks, kv_blocks);
}
