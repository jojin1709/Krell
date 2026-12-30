# `krell-runtime` Store Contention Benchmark

Measures multi-threaded slab allocator contention on `krell-runtime`'s heap `Store` across 8 worker threads × 20,000 `insert` / `retain` / `release` cycles (160,000 heap objects total, verified `live_count == 0`).

## Reproducing

```powershell
cargo test -p krell-runtime --release -- sharded::tests::multithreaded_sharded_alloc_retain_release_zero_leaks --nocapture
```

## Results (Windows x86_64, release profile)

| Implementation | Total time | Relative speedup | Live objects at exit |
| --- | ---: | ---: | ---: |
| Single `Mutex<Store>` | 491.96 ms | 1.00× | 0 |
| `ShardedStore` (16 shards, `h & 15`) | 68.24 ms | **7.21×** | 0 |

## Design guarantees preserved

- **Deadlock-free cross-shard `release()`**: iterative explicit work stack locks one shard per handle and releases it before visiting child handles (tested on a 100k-deep chain spanning all 16 shards).
- **Exact cross-shard `collect_cycles()`**: acquires all 16 shard mutexes in strict ascending order (`0..16`), subtracts internal and cross-shard edges, marks reachable objects from external roots, frees unreachable cycles, and refunds `@limit(memory)` bytes exactly once.
- **Lock-free `live_count()`**: O(1) `AtomicI64` counter.
