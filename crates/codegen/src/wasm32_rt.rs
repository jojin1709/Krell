//! Internal WebAssembly 1.0 MVP runtime helper function encoders for `wasm32` / `wasi`.
//!
//! Layout constants:
//! - Linear memory `0..64`: reserved null guard / WASI `iovec` + decimal formatting scratch.
//! - Strings: `[len: u32][utf8 bytes...]`.
//! - Arrays:  `[len: i64][elem 0: 8B][elem 1: 8B]...`.
//! - Maps:    header `[count: i64 @0][cap: i64 @8][buckets_ptr: i64 @16]` (24B);
//!   bucket `[state: i64 @0 (0=empty, 1=occupied, 2=tombstone)][key: i64 @8][val: i64 @16]` (24B).

pub const VAL_I32: u8 = 0x7F;
pub const VAL_I64: u8 = 0x7E;
pub const BLOCK_EMPTY: u8 = 0x40;
pub const MAX_WASM_PAGES: i64 = 1024;
pub const GLOBAL_HEAP_PTR: u32 = 0;
pub const GLOBAL_ERR_SLOT: u32 = 1;
pub const WASI_RESERVED_BYTES: u32 = 64;

pub fn push_uleb128(out: &mut Vec<u8>, mut val: u64) {
    loop {
        let mut byte = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if val == 0 {
            break;
        }
    }
}

pub fn push_sleb128(out: &mut Vec<u8>, mut val: i64) {
    loop {
        let byte = (val & 0x7F) as u8;
        val >>= 7;
        let done = (val == 0 && (byte & 0x40) == 0) || (val == -1 && (byte & 0x40) != 0);
        if done {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

fn push_locals(b: &mut Vec<u8>, locals: &[(u32, u8)]) {
    push_uleb128(b, locals.len() as u64);
    for &(cnt, ty) in locals {
        push_uleb128(b, cnt as u64);
        b.push(ty);
    }
}

fn lget(b: &mut Vec<u8>, idx: u32) {
    b.push(0x20);
    push_uleb128(b, idx as u64);
}
fn lset(b: &mut Vec<u8>, idx: u32) {
    b.push(0x21);
    push_uleb128(b, idx as u64);
}
fn gget(b: &mut Vec<u8>, idx: u32) {
    b.push(0x23);
    push_uleb128(b, idx as u64);
}
fn gset(b: &mut Vec<u8>, idx: u32) {
    b.push(0x24);
    push_uleb128(b, idx as u64);
}
fn i32c(b: &mut Vec<u8>, v: i64) {
    b.push(0x41);
    push_sleb128(b, v);
}
fn i64c(b: &mut Vec<u8>, v: i64) {
    b.push(0x42);
    push_sleb128(b, v);
}
fn call(b: &mut Vec<u8>, fidx: u32) {
    b.push(0x10);
    push_uleb128(b, fidx as u64);
}

/// `__krell_alloc(size: i32) -> i32`
/// - Rejects `size < 0` (trap `unreachable`).
/// - Checks `(size + 7)` and `ptr + aligned` overflow (unsigned wrap check).
/// - Enforces `MAX_WASM_PAGES` (1,024 pages = 64 MiB).
/// - Calls `memory.grow(need_pages)` and traps cleanly on `-1` failure.
pub fn encode_bump_alloc_body() -> Vec<u8> {
    // param 0: size (i32)
    // local 1: ptr (i32)
    // local 2: aligned (i32)
    // local 3: end (i32)
    // local 4: cur_pages (i32)
    // local 5: avail (i32)
    // local 6: need_pages (i32)
    let mut b = Vec::new();
    push_locals(&mut b, &[(6, VAL_I32)]);

    // if (size < 0) unreachable
    lget(&mut b, 0);
    i32c(&mut b, 0);
    b.push(0x48); // i32.lt_s
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    b.push(0x00); // unreachable
    b.push(0x0B);

    // if (size > i32::MAX - 7) unreachable
    lget(&mut b, 0);
    i32c(&mut b, (i32::MAX - 7) as i64);
    b.push(0x4A); // i32.gt_s
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    b.push(0x00);
    b.push(0x0B);

    // aligned = (size + 7) & -8
    lget(&mut b, 0);
    i32c(&mut b, 7);
    b.push(0x6A); // i32.add
    i32c(&mut b, -8);
    b.push(0x71); // i32.and
    lset(&mut b, 2);

    // ptr = $heap_ptr
    gget(&mut b, GLOBAL_HEAP_PTR);
    lset(&mut b, 1);

    // end = ptr + aligned; if (end <u ptr) unreachable (overflow)
    lget(&mut b, 1);
    lget(&mut b, 2);
    b.push(0x6A);
    lset(&mut b, 3);
    lget(&mut b, 3);
    lget(&mut b, 1);
    b.push(0x49); // i32.lt_u
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    b.push(0x00);
    b.push(0x0B);

    // cur_pages = memory.size(0)
    b.push(0x3F);
    b.push(0x00);
    lset(&mut b, 4);

    // avail = cur_pages * 65536
    lget(&mut b, 4);
    i32c(&mut b, 16);
    b.push(0x74); // i32.shl
    lset(&mut b, 5);

    // if (end >u avail) { grow }
    lget(&mut b, 3);
    lget(&mut b, 5);
    b.push(0x4B); // i32.gt_u
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    // need_pages = ((end - avail) + 65535) >> 16
    lget(&mut b, 3);
    lget(&mut b, 5);
    b.push(0x6B); // i32.sub
    i32c(&mut b, 65535);
    b.push(0x6A); // i32.add
    i32c(&mut b, 16);
    b.push(0x76); // i32.shr_u
    lset(&mut b, 6);
    // if (cur_pages + need_pages >u MAX_WASM_PAGES) unreachable
    lget(&mut b, 4);
    lget(&mut b, 6);
    b.push(0x6A);
    i32c(&mut b, MAX_WASM_PAGES);
    b.push(0x4B); // i32.gt_u
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    b.push(0x00);
    b.push(0x0B);
    // if (memory.grow(need_pages) == -1) unreachable
    lget(&mut b, 6);
    b.push(0x40);
    b.push(0x00);
    i32c(&mut b, -1);
    b.push(0x46); // i32.eq
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    b.push(0x00);
    b.push(0x0B);
    b.push(0x0B); // end if grow

    // $heap_ptr = end; return ptr
    lget(&mut b, 3);
    gset(&mut b, GLOBAL_HEAP_PTR);
    lget(&mut b, 1);
    b.push(0x0B);
    b
}

/// `__krell_str_concat(a: i64, b: i64) -> i64`
pub fn encode_str_concat_body(alloc_fn: u32) -> Vec<u8> {
    // params: 0=a(i64), 1=b(i64)
    // locals: 2=pa(i32), 3=pb(i32), 4=la(i32), 5=lb(i32), 6=dst(i32), 7=i(i32)
    let mut b = Vec::new();
    push_locals(&mut b, &[(6, VAL_I32)]);

    lget(&mut b, 0);
    b.push(0xA7);
    lset(&mut b, 2); // pa
    lget(&mut b, 1);
    b.push(0xA7);
    lset(&mut b, 3); // pb
    lget(&mut b, 2);
    b.push(0x28);
    b.push(0x02);
    push_uleb128(&mut b, 0);
    lset(&mut b, 4); // la
    lget(&mut b, 3);
    b.push(0x28);
    b.push(0x02);
    push_uleb128(&mut b, 0);
    lset(&mut b, 5); // lb

    // Explicit overflow guard before computing (4 + la + lb):
    // if (la >u (i32::MAX - 4)) unreachable
    lget(&mut b, 4);
    i32c(&mut b, (i32::MAX - 4) as i64);
    b.push(0x4B); // i32.gt_u
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    b.push(0x00); // unreachable
    b.push(0x0B);
    // if (lb >u ((i32::MAX - 4) - la)) unreachable
    lget(&mut b, 5);
    i32c(&mut b, (i32::MAX - 4) as i64);
    lget(&mut b, 4);
    b.push(0x6B); // i32.sub
    b.push(0x4B); // i32.gt_u
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    b.push(0x00); // unreachable
    b.push(0x0B);

    // dst = __krell_alloc(4 + la + lb)
    i32c(&mut b, 4);
    lget(&mut b, 4);
    b.push(0x6A);
    lget(&mut b, 5);
    b.push(0x6A);
    call(&mut b, alloc_fn);
    lset(&mut b, 6);

    // i32.store(dst, la + lb)
    lget(&mut b, 6);
    lget(&mut b, 4);
    lget(&mut b, 5);
    b.push(0x6A);
    b.push(0x36);
    b.push(0x02);
    push_uleb128(&mut b, 0);

    // copy a bytes: for i in 0..la
    i32c(&mut b, 0);
    lset(&mut b, 7);
    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 7);
    lget(&mut b, 4);
    b.push(0x4F); // i32.ge_u
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    // dst[4+i] = pa[4+i]
    lget(&mut b, 6);
    lget(&mut b, 7);
    b.push(0x6A);
    lget(&mut b, 2);
    lget(&mut b, 7);
    b.push(0x6A);
    b.push(0x2D); // i32.load8_u offset=4
    b.push(0x00);
    push_uleb128(&mut b, 4);
    b.push(0x3A); // i32.store8 offset=4
    b.push(0x00);
    push_uleb128(&mut b, 4);
    lget(&mut b, 7);
    i32c(&mut b, 1);
    b.push(0x6A);
    lset(&mut b, 7);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);

    // copy b bytes: for i in 0..lb
    i32c(&mut b, 0);
    lset(&mut b, 7);
    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 7);
    lget(&mut b, 5);
    b.push(0x4F);
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    // dst[4+la+i] = pb[4+i]
    lget(&mut b, 6);
    lget(&mut b, 4);
    b.push(0x6A);
    lget(&mut b, 7);
    b.push(0x6A);
    lget(&mut b, 3);
    lget(&mut b, 7);
    b.push(0x6A);
    b.push(0x2D);
    b.push(0x00);
    push_uleb128(&mut b, 4);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 4);
    lget(&mut b, 7);
    i32c(&mut b, 1);
    b.push(0x6A);
    lset(&mut b, 7);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);

    lget(&mut b, 6);
    b.push(0xAD); // i64.extend_i32_u
    b.push(0x0B);
    b
}

/// `__krell_str_eq(a: i64, b: i64) -> i32`
pub fn encode_str_eq_body() -> Vec<u8> {
    // params: 0=a(i64), 1=b(i64)
    // locals: 2=pa, 3=pb, 4=la, 5=lb, 6=i (all i32)
    let mut b = Vec::new();
    push_locals(&mut b, &[(5, VAL_I32)]);

    // fast path: a == b
    lget(&mut b, 0);
    lget(&mut b, 1);
    b.push(0x51); // i64.eq
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    i32c(&mut b, 1);
    b.push(0x0F);
    b.push(0x0B);

    lget(&mut b, 0);
    b.push(0xA7);
    lset(&mut b, 2);
    lget(&mut b, 1);
    b.push(0xA7);
    lset(&mut b, 3);
    lget(&mut b, 2);
    b.push(0x28);
    b.push(0x02);
    push_uleb128(&mut b, 0);
    lset(&mut b, 4);
    lget(&mut b, 3);
    b.push(0x28);
    b.push(0x02);
    push_uleb128(&mut b, 0);
    lset(&mut b, 5);

    lget(&mut b, 4);
    lget(&mut b, 5);
    b.push(0x47); // i32.ne
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    i32c(&mut b, 0);
    b.push(0x0F);
    b.push(0x0B);

    i32c(&mut b, 0);
    lset(&mut b, 6);
    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 6);
    lget(&mut b, 4);
    b.push(0x4F);
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 2);
    lget(&mut b, 6);
    b.push(0x6A);
    b.push(0x2D);
    b.push(0x00);
    push_uleb128(&mut b, 4);
    lget(&mut b, 3);
    lget(&mut b, 6);
    b.push(0x6A);
    b.push(0x2D);
    b.push(0x00);
    push_uleb128(&mut b, 4);
    b.push(0x47); // i32.ne
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    i32c(&mut b, 0);
    b.push(0x0F);
    b.push(0x0B);
    lget(&mut b, 6);
    i32c(&mut b, 1);
    b.push(0x6A);
    lset(&mut b, 6);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);

    i32c(&mut b, 1);
    b.push(0x0B);
    b
}

/// `__krell_hash_key(key: i64, is_str: i32) -> i64`
/// FNV-1a (64-bit) for strings; SplitMix64 finalizer for `int`/`bool`.
pub fn encode_hash_key_body() -> Vec<u8> {
    // params: 0=key(i64), 1=is_str(i32)
    // locals: 2=h(i64), 3=p(i32), 4=len(i32), 5=i(i32)
    let mut b = Vec::new();
    push_locals(&mut b, &[(1, VAL_I64), (3, VAL_I32)]);

    lget(&mut b, 1);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    // String FNV-1a
    i64c(&mut b, 0xCBF2_9CE4_8422_2325u64 as i64);
    lset(&mut b, 2);
    lget(&mut b, 0);
    b.push(0xA7);
    lset(&mut b, 3);
    lget(&mut b, 3);
    b.push(0x28);
    b.push(0x02);
    push_uleb128(&mut b, 0);
    lset(&mut b, 4);
    i32c(&mut b, 0);
    lset(&mut b, 5);
    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 5);
    lget(&mut b, 4);
    b.push(0x4F);
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 2);
    lget(&mut b, 3);
    lget(&mut b, 5);
    b.push(0x6A);
    b.push(0x2D);
    b.push(0x00);
    push_uleb128(&mut b, 4);
    b.push(0xAD);
    b.push(0x85); // i64.xor
    i64c(&mut b, 0x0000_0100_0000_01B3i64);
    b.push(0x7E); // i64.mul
    lset(&mut b, 2);
    lget(&mut b, 5);
    i32c(&mut b, 1);
    b.push(0x6A);
    lset(&mut b, 5);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);
    lget(&mut b, 2);
    b.push(0x0F);
    b.push(0x0B);

    // Int/Bool SplitMix64 mix
    lget(&mut b, 0);
    i64c(&mut b, 0x9E37_79B9_7F4A_7C15u64 as i64);
    b.push(0x7C);
    lset(&mut b, 2);
    lget(&mut b, 2);
    lget(&mut b, 2);
    i64c(&mut b, 30);
    b.push(0x88); // i64.shr_u
    b.push(0x85);
    i64c(&mut b, 0xBF58_476D_1CE4_E5B9u64 as i64);
    b.push(0x7E);
    b.push(0x0B);
    b
}

/// `__krell_map_new(cap: i32) -> i64`
pub fn encode_map_new_body(alloc_fn: u32) -> Vec<u8> {
    // param 0: cap (i32, power of 2 >= 8)
    // locals: 1=hdr(i32), 2=buckets(i32), 3=bytes(i32), 4=i(i32)
    let mut b = Vec::new();
    push_locals(&mut b, &[(4, VAL_I32)]);

    i32c(&mut b, 24);
    call(&mut b, alloc_fn);
    lset(&mut b, 1);

    lget(&mut b, 0);
    i32c(&mut b, 24);
    b.push(0x6C); // i32.mul
    lset(&mut b, 3);
    lget(&mut b, 3);
    call(&mut b, alloc_fn);
    lset(&mut b, 2);

    // Zero bucket state words (empty = 0).
    i32c(&mut b, 0);
    lset(&mut b, 4);
    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 4);
    lget(&mut b, 3);
    b.push(0x4F);
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 2);
    lget(&mut b, 4);
    b.push(0x6A);
    i64c(&mut b, 0);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    lget(&mut b, 4);
    i32c(&mut b, 8);
    b.push(0x6A);
    lset(&mut b, 4);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);

    // header: count=0 @0, cap @8, buckets_ptr @16
    lget(&mut b, 1);
    i64c(&mut b, 0);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    lget(&mut b, 1);
    lget(&mut b, 0);
    b.push(0xAD);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 8);
    lget(&mut b, 1);
    lget(&mut b, 2);
    b.push(0xAD);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 16);

    lget(&mut b, 1);
    b.push(0xAD);
    b.push(0x0B);
    b
}

/// `__krell_map_set(map: i64, key: i64, val: i64, is_str: i32)`
pub fn encode_map_set_body(alloc_fn: u32, hash_fn: u32, str_eq_fn: u32) -> Vec<u8> {
    // params: 0=map(i64), 1=key(i64), 2=val(i64), 3=is_str(i32)
    // locals: 4=mp(i32), 5=cap(i32), 6=buckets(i32), 7=idx(i32), 8=bptr(i32),
    //         9=tomb(i32), 10=new_cap(i32), 11=new_b(i32), 12=i(i32), 13=old_k(i64),
    //         14=old_v(i64), 15=j(i32), 16=nb(i32), 17=cnt(i32), 18=eq(i32)
    let mut b = Vec::new();
    push_locals(
        &mut b,
        &[
            (9, VAL_I32), // 4..12
            (2, VAL_I64), // 13..14
            (4, VAL_I32), // 15..18
        ],
    );

    lget(&mut b, 0);
    b.push(0xA7);
    lset(&mut b, 4);
    lget(&mut b, 4);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    b.push(0xA7);
    lset(&mut b, 17); // count
    lget(&mut b, 4);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 8);
    b.push(0xA7);
    lset(&mut b, 5); // cap
    lget(&mut b, 4);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 16);
    b.push(0xA7);
    lset(&mut b, 6); // buckets

    // Resize if (count + 1) * 10 >= cap * 7
    lget(&mut b, 17);
    i32c(&mut b, 1);
    b.push(0x6A);
    i32c(&mut b, 10);
    b.push(0x6C);
    lget(&mut b, 5);
    i32c(&mut b, 7);
    b.push(0x6C);
    b.push(0x4E); // i32.ge_s
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    // new_cap = cap * 2
    lget(&mut b, 5);
    i32c(&mut b, 2);
    b.push(0x6C);
    lset(&mut b, 10);
    lget(&mut b, 10);
    i32c(&mut b, 24);
    b.push(0x6C);
    call(&mut b, alloc_fn);
    lset(&mut b, 11);
    // Zero new buckets
    i32c(&mut b, 0);
    lset(&mut b, 12);
    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 12);
    lget(&mut b, 10);
    i32c(&mut b, 24);
    b.push(0x6C);
    b.push(0x4F);
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 11);
    lget(&mut b, 12);
    b.push(0x6A);
    i64c(&mut b, 0);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    lget(&mut b, 12);
    i32c(&mut b, 8);
    b.push(0x6A);
    lset(&mut b, 12);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);
    // Rehash occupied buckets into new_b
    i32c(&mut b, 0);
    lset(&mut b, 12);
    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 12);
    lget(&mut b, 5);
    b.push(0x4F);
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 6);
    lget(&mut b, 12);
    i32c(&mut b, 24);
    b.push(0x6C);
    b.push(0x6A);
    lset(&mut b, 8);
    lget(&mut b, 8);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    i64c(&mut b, 1);
    b.push(0x51); // occupied?
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 8);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 8);
    lset(&mut b, 13);
    lget(&mut b, 8);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 16);
    lset(&mut b, 14);
    lget(&mut b, 13);
    lget(&mut b, 3);
    call(&mut b, hash_fn);
    lget(&mut b, 10);
    i32c(&mut b, 1);
    b.push(0x6B);
    b.push(0xAD);
    b.push(0x83); // & (new_cap - 1)
    b.push(0xA7);
    lset(&mut b, 15);
    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 11);
    lget(&mut b, 15);
    i32c(&mut b, 24);
    b.push(0x6C);
    b.push(0x6A);
    lset(&mut b, 16);
    lget(&mut b, 16);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    b.push(0x50); // i64.eqz (empty)
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 15);
    i32c(&mut b, 1);
    b.push(0x6A);
    lget(&mut b, 10);
    i32c(&mut b, 1);
    b.push(0x6B);
    b.push(0x71);
    lset(&mut b, 15);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);
    // store occupied entry into nb
    lget(&mut b, 16);
    i64c(&mut b, 1);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    lget(&mut b, 16);
    lget(&mut b, 13);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 8);
    lget(&mut b, 16);
    lget(&mut b, 14);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 16);
    b.push(0x0B); // end if occupied
    lget(&mut b, 12);
    i32c(&mut b, 1);
    b.push(0x6A);
    lset(&mut b, 12);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);
    // update header cap and buckets
    lget(&mut b, 10);
    lset(&mut b, 5);
    lget(&mut b, 11);
    lset(&mut b, 6);
    lget(&mut b, 4);
    lget(&mut b, 5);
    b.push(0xAD);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 8);
    lget(&mut b, 4);
    lget(&mut b, 6);
    b.push(0xAD);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 16);
    b.push(0x0B); // end if resize

    // Linear probe for key (recording first tombstone = -1 initially)
    i32c(&mut b, -1);
    lset(&mut b, 9);
    lget(&mut b, 1);
    lget(&mut b, 3);
    call(&mut b, hash_fn);
    lget(&mut b, 5);
    i32c(&mut b, 1);
    b.push(0x6B);
    b.push(0xAD);
    b.push(0x83);
    b.push(0xA7);
    lset(&mut b, 7);

    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 6);
    lget(&mut b, 7);
    i32c(&mut b, 24);
    b.push(0x6C);
    b.push(0x6A);
    lset(&mut b, 8);
    // if state == 0 -> insert
    lget(&mut b, 8);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    b.push(0x50);
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    // if state == 2 (tombstone) && tomb == -1 -> remember
    lget(&mut b, 8);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    i64c(&mut b, 2);
    b.push(0x51);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 9);
    i32c(&mut b, -1);
    b.push(0x46);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 8);
    lset(&mut b, 9);
    b.push(0x0B);
    b.push(0x05); // else (occupied): check key eq
    lget(&mut b, 3);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 8);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 8);
    lget(&mut b, 1);
    call(&mut b, str_eq_fn);
    lset(&mut b, 18);
    b.push(0x05);
    lget(&mut b, 8);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 8);
    lget(&mut b, 1);
    b.push(0x51);
    lset(&mut b, 18);
    b.push(0x0B);
    lget(&mut b, 18);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    // overwrite existing value & return
    lget(&mut b, 8);
    lget(&mut b, 2);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 16);
    b.push(0x0F);
    b.push(0x0B);
    b.push(0x0B); // end if tomb/occupied

    lget(&mut b, 7);
    i32c(&mut b, 1);
    b.push(0x6A);
    lget(&mut b, 5);
    i32c(&mut b, 1);
    b.push(0x6B);
    b.push(0x71);
    lset(&mut b, 7);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);

    // Insert into tomb if found, else empty bptr.
    lget(&mut b, 9);
    i32c(&mut b, -1);
    b.push(0x47);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 9);
    lset(&mut b, 8);
    b.push(0x0B);

    lget(&mut b, 8);
    i64c(&mut b, 1);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    lget(&mut b, 8);
    lget(&mut b, 1);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 8);
    lget(&mut b, 8);
    lget(&mut b, 2);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 16);
    // count++
    lget(&mut b, 4);
    lget(&mut b, 17);
    i32c(&mut b, 1);
    b.push(0x6A);
    b.push(0xAD);
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b
}

/// `__krell_map_find(map: i64, key: i64, is_str: i32) -> i32`
/// Returns bucket pointer if found, or `0` on miss.
pub fn encode_map_find_body(hash_fn: u32, str_eq_fn: u32) -> Vec<u8> {
    // params: 0=map(i64), 1=key(i64), 2=is_str(i32)
    // locals: 3=mp, 4=cap, 5=buckets, 6=idx, 7=bptr, 8=eq, 9=steps (all i32)
    let mut b = Vec::new();
    push_locals(&mut b, &[(7, VAL_I32)]);

    lget(&mut b, 0);
    b.push(0xA7);
    lset(&mut b, 3);
    lget(&mut b, 3);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 8);
    b.push(0xA7);
    lset(&mut b, 4);
    lget(&mut b, 3);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 16);
    b.push(0xA7);
    lset(&mut b, 5);

    lget(&mut b, 1);
    lget(&mut b, 2);
    call(&mut b, hash_fn);
    lget(&mut b, 4);
    i32c(&mut b, 1);
    b.push(0x6B);
    b.push(0xAD);
    b.push(0x83);
    b.push(0xA7);
    lset(&mut b, 6);
    i32c(&mut b, 0);
    lset(&mut b, 9);

    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 9);
    lget(&mut b, 4);
    b.push(0x4F);
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 5);
    lget(&mut b, 6);
    i32c(&mut b, 24);
    b.push(0x6C);
    b.push(0x6A);
    lset(&mut b, 7);
    lget(&mut b, 7);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    b.push(0x50); // empty -> miss
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 7);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    i64c(&mut b, 1);
    b.push(0x51); // occupied?
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 2);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 7);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 8);
    lget(&mut b, 1);
    call(&mut b, str_eq_fn);
    lset(&mut b, 8);
    b.push(0x05);
    lget(&mut b, 7);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 8);
    lget(&mut b, 1);
    b.push(0x51);
    lset(&mut b, 8);
    b.push(0x0B);
    lget(&mut b, 8);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 7);
    b.push(0x0F);
    b.push(0x0B);
    b.push(0x0B);
    lget(&mut b, 6);
    i32c(&mut b, 1);
    b.push(0x6A);
    lget(&mut b, 4);
    i32c(&mut b, 1);
    b.push(0x6B);
    b.push(0x71);
    lset(&mut b, 6);
    lget(&mut b, 9);
    i32c(&mut b, 1);
    b.push(0x6A);
    lset(&mut b, 9);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);

    i32c(&mut b, 0);
    b.push(0x0B);
    b
}

/// `__krell_map_get(map: i64, key: i64, is_str: i32) -> i64`
/// Sets `GLOBAL_ERR_SLOT = 1` on miss.
pub fn encode_map_get_body(find_fn: u32) -> Vec<u8> {
    let mut b = Vec::new();
    push_locals(&mut b, &[(1, VAL_I32)]);
    lget(&mut b, 0);
    lget(&mut b, 1);
    lget(&mut b, 2);
    call(&mut b, find_fn);
    lset(&mut b, 3);
    lget(&mut b, 3);
    b.push(0x45); // i32.eqz
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    i64c(&mut b, 1);
    gset(&mut b, GLOBAL_ERR_SLOT);
    i64c(&mut b, 0);
    b.push(0x0F);
    b.push(0x0B);
    i64c(&mut b, 0);
    gset(&mut b, GLOBAL_ERR_SLOT);
    lget(&mut b, 3);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 16);
    b.push(0x0B);
    b
}

/// `__krell_map_has(map: i64, key: i64, is_str: i32) -> i64`
pub fn encode_map_has_body(find_fn: u32) -> Vec<u8> {
    let mut b = Vec::new();
    push_locals(&mut b, &[]);
    lget(&mut b, 0);
    lget(&mut b, 1);
    lget(&mut b, 2);
    call(&mut b, find_fn);
    i32c(&mut b, 0);
    b.push(0x47); // i32.ne
    b.push(0xAD);
    b.push(0x0B);
    b
}

/// `__krell_map_remove(map: i64, key: i64, is_str: i32) -> i64`
pub fn encode_map_remove_body(find_fn: u32) -> Vec<u8> {
    let mut b = Vec::new();
    push_locals(&mut b, &[(2, VAL_I32)]);
    lget(&mut b, 0);
    lget(&mut b, 1);
    lget(&mut b, 2);
    call(&mut b, find_fn);
    lset(&mut b, 3);
    lget(&mut b, 3);
    b.push(0x45);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    i64c(&mut b, 0);
    b.push(0x0F);
    b.push(0x0B);
    lget(&mut b, 3);
    i64c(&mut b, 2); // tombstone
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    lget(&mut b, 0);
    b.push(0xA7);
    lset(&mut b, 4);
    lget(&mut b, 4);
    lget(&mut b, 4);
    b.push(0x29);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    i64c(&mut b, 1);
    b.push(0x7D); // count - 1
    b.push(0x37);
    b.push(0x03);
    push_uleb128(&mut b, 0);
    i64c(&mut b, 1);
    b.push(0x0B);
    b
}

/// `__krell_wasi_say_str(s: i64)`
/// Uses reserved `0..16` for `iovec` (at 0: ptr, 4: len, 8: nwritten) and calls `fd_write`.
pub fn encode_wasi_say_str_body(fd_write_fn: u32) -> Vec<u8> {
    // param 0: s(i64), local 1: p(i32), local 2: len(i32)
    let mut b = Vec::new();
    push_locals(&mut b, &[(2, VAL_I32)]);
    lget(&mut b, 0);
    b.push(0xA7);
    lset(&mut b, 1);
    lget(&mut b, 1);
    b.push(0x28);
    b.push(0x02);
    push_uleb128(&mut b, 0);
    lset(&mut b, 2);
    // iovec[0] = { base: p+4, len: len }
    i32c(&mut b, 0);
    lget(&mut b, 1);
    i32c(&mut b, 4);
    b.push(0x6A);
    b.push(0x36);
    b.push(0x02);
    push_uleb128(&mut b, 0);
    i32c(&mut b, 4);
    lget(&mut b, 2);
    b.push(0x36);
    b.push(0x02);
    push_uleb128(&mut b, 0);
    i32c(&mut b, 1); // stdout
    i32c(&mut b, 0); // iovs
    i32c(&mut b, 1); // iovs_len
    i32c(&mut b, 8); // nwritten
    call(&mut b, fd_write_fn);
    b.push(0x1A); // drop errno
                  // Write trailing '\n' stored at offset 16.
    i32c(&mut b, 16);
    i32c(&mut b, b'\n' as i64);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    i32c(&mut b, 0);
    i32c(&mut b, 16);
    b.push(0x36);
    b.push(0x02);
    push_uleb128(&mut b, 0);
    i32c(&mut b, 4);
    i32c(&mut b, 1);
    b.push(0x36);
    b.push(0x02);
    push_uleb128(&mut b, 0);
    i32c(&mut b, 1);
    i32c(&mut b, 0);
    i32c(&mut b, 1);
    i32c(&mut b, 8);
    call(&mut b, fd_write_fn);
    b.push(0x1A);
    b.push(0x0B);
    b
}

/// Emit helper calls writing a single raw byte buffer `[base, base+len)` to WASI stdout.
fn emit_fd_write_stdout(b: &mut Vec<u8>, fd_write_fn: u32, base_local: u32, len_local: u32) {
    i32c(b, 0);
    lget(b, base_local);
    b.push(0x36); // i32.store
    b.push(0x02);
    push_uleb128(b, 0);
    i32c(b, 4);
    lget(b, len_local);
    b.push(0x36);
    b.push(0x02);
    push_uleb128(b, 0);
    i32c(b, 1); // stdout
    i32c(b, 0); // iovs
    i32c(b, 1); // iovs_len
    i32c(b, 8); // nwritten
    call(b, fd_write_fn);
    b.push(0x1A); // drop errno
}

/// `__krell_wasi_say_bool(v: i64)`
/// Writes `"true\n"` or `"false\n"` using reserved scratch bytes `16..24`.
pub fn encode_wasi_say_bool_body(fd_write_fn: u32) -> Vec<u8> {
    // param 0: v(i64), local 1: base(i32), local 2: len(i32)
    let mut b = Vec::new();
    push_locals(&mut b, &[(2, VAL_I32)]);
    i32c(&mut b, 16);
    lset(&mut b, 1);

    lget(&mut b, 0);
    b.push(0x42);
    push_sleb128(&mut b, 0);
    b.push(0x52); // i64.ne 0
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    // "true\n"
    for (i, ch) in b"true\n".iter().enumerate() {
        i32c(&mut b, 16 + i as i64);
        i32c(&mut b, *ch as i64);
        b.push(0x3A);
        b.push(0x00);
        push_uleb128(&mut b, 0);
    }
    i32c(&mut b, 5);
    lset(&mut b, 2);
    b.push(0x05); // else "false\n"
    for (i, ch) in b"false\n".iter().enumerate() {
        i32c(&mut b, 16 + i as i64);
        i32c(&mut b, *ch as i64);
        b.push(0x3A);
        b.push(0x00);
        push_uleb128(&mut b, 0);
    }
    i32c(&mut b, 6);
    lset(&mut b, 2);
    b.push(0x0B);

    emit_fd_write_stdout(&mut b, fd_write_fn, 1, 2);
    b.push(0x0B);
    b
}

/// `__krell_wasi_say_int(v: i64)`
/// Formats signed 64-bit integer (including `0`, negatives, `i64::MIN`) into
/// reserved bytes `16..48` followed by `'\n'`, then writes to WASI stdout.
pub fn encode_wasi_say_int_body(fd_write_fn: u32) -> Vec<u8> {
    // param 0: v(i64)
    // locals: 1=u(i64), 2=pos(i32), 3=neg(i32), 4=len(i32), 5=digit(i32)
    let mut b = Vec::new();
    push_locals(&mut b, &[(1, VAL_I64), (4, VAL_I32)]);

    // Place '\n' at byte 47; digits grow backward from 46.
    i32c(&mut b, 47);
    i32c(&mut b, b'\n' as i64);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    i32c(&mut b, 47);
    lset(&mut b, 2); // pos = 47

    // neg = v < 0
    lget(&mut b, 0);
    i64c(&mut b, 0);
    b.push(0x53); // i64.lt_s
    lset(&mut b, 3);
    // u = if neg { 0 - v } else { v }  (wrapping negation handles i64::MIN cleanly!)
    lget(&mut b, 3);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    i64c(&mut b, 0);
    lget(&mut b, 0);
    b.push(0x7D); // i64.sub
    lset(&mut b, 1);
    b.push(0x05);
    lget(&mut b, 0);
    lset(&mut b, 1);
    b.push(0x0B);

    // Special case u == 0
    lget(&mut b, 1);
    b.push(0x50); // i64.eqz
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 2);
    i32c(&mut b, 1);
    b.push(0x6B);
    lset(&mut b, 2);
    lget(&mut b, 2);
    i32c(&mut b, b'0' as i64);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    b.push(0x05);
    // Loop while u != 0
    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 1);
    b.push(0x50);
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 1);
    i64c(&mut b, 10);
    b.push(0x82); // i64.rem_u
    b.push(0xA7); // i32.wrap_i64
    i32c(&mut b, b'0' as i64);
    b.push(0x6A);
    lset(&mut b, 5);
    lget(&mut b, 2);
    i32c(&mut b, 1);
    b.push(0x6B);
    lset(&mut b, 2);
    lget(&mut b, 2);
    lget(&mut b, 5);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    lget(&mut b, 1);
    i64c(&mut b, 10);
    b.push(0x80); // i64.div_u
    lset(&mut b, 1);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);
    b.push(0x0B);

    // Prepend '-' if negative.
    lget(&mut b, 3);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 2);
    i32c(&mut b, 1);
    b.push(0x6B);
    lset(&mut b, 2);
    lget(&mut b, 2);
    i32c(&mut b, b'-' as i64);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    b.push(0x0B);

    // len = 48 - pos
    i32c(&mut b, 48);
    lget(&mut b, 2);
    b.push(0x6B);
    lset(&mut b, 4);
    emit_fd_write_stdout(&mut b, fd_write_fn, 2, 4);
    b.push(0x0B);
    b
}

/// `__krell_wasi_say_float(x: f64)`
/// Handles `NaN`, `inf`, `-inf`, sign, integer part, and up to 6 trimmed decimal digits
/// using reserved scratch bytes `16..63`.
pub fn encode_wasi_say_float_body(fd_write_fn: u32) -> Vec<u8> {
    const VAL_F64: u8 = 0x7C;
    // param 0: x(f64)
    // locals: 1=ax(f64), 2=frac(f64), 3=ipos(i32), 4=neg(i32), 5=len(i32),
    //         6=ipart(i64), 7=fpart(i64), 8=i(i32), 9=end(i32), 10=base(i32)
    let mut b = Vec::new();
    push_locals(
        &mut b,
        &[(2, VAL_F64), (3, VAL_I32), (2, VAL_I64), (3, VAL_I32)],
    );

    // NaN check: x != x
    lget(&mut b, 0);
    lget(&mut b, 0);
    b.push(0x62); // f64.ne
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    for (i, ch) in b"NaN\n".iter().enumerate() {
        i32c(&mut b, 16 + i as i64);
        i32c(&mut b, *ch as i64);
        b.push(0x3A);
        b.push(0x00);
        push_uleb128(&mut b, 0);
    }
    i32c(&mut b, 16);
    lset(&mut b, 10);
    i32c(&mut b, 4);
    lset(&mut b, 5);
    emit_fd_write_stdout(&mut b, fd_write_fn, 10, 5);
    b.push(0x0F);
    b.push(0x0B);

    // neg = x < 0.0; ax = abs(x)
    lget(&mut b, 0);
    b.push(0x44);
    b.extend_from_slice(&0.0f64.to_le_bytes());
    b.push(0x63); // f64.lt
    lset(&mut b, 4);
    lget(&mut b, 0);
    b.push(0x99); // f64.abs
    lset(&mut b, 1);

    // inf check: ax >= 1e18 (also catches Infinity cleanly without trapping trunc_f64_u)
    lget(&mut b, 1);
    b.push(0x44);
    b.extend_from_slice(&1.0e18f64.to_le_bytes());
    b.push(0x66); // f64.ge
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    i32c(&mut b, 16);
    lset(&mut b, 10);
    i32c(&mut b, 0);
    lset(&mut b, 5);
    lget(&mut b, 4);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    i32c(&mut b, 16);
    i32c(&mut b, b'-' as i64);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    i32c(&mut b, 1);
    lset(&mut b, 5);
    b.push(0x0B);
    for (i, ch) in b"inf\n".iter().enumerate() {
        lget(&mut b, 5);
        i32c(&mut b, 16 + i as i64);
        b.push(0x6A);
        i32c(&mut b, *ch as i64);
        b.push(0x3A);
        b.push(0x00);
        push_uleb128(&mut b, 0);
    }
    lget(&mut b, 5);
    i32c(&mut b, 4);
    b.push(0x6A);
    lset(&mut b, 5);
    emit_fd_write_stdout(&mut b, fd_write_fn, 10, 5);
    b.push(0x0F);
    b.push(0x0B);

    // ipart = i64.trunc_f64_u(ax)
    lget(&mut b, 1);
    b.push(0xB1); // i64.trunc_f64_u
    lset(&mut b, 6);
    // fpart = i64.trunc_f64_u((ax - floor(ax)) * 1_000_000.0 + 0.5)
    lget(&mut b, 1);
    lget(&mut b, 1);
    b.push(0x9C); // f64.floor
    b.push(0xA1); // f64.sub
    b.push(0x44);
    b.extend_from_slice(&1_000_000.0f64.to_le_bytes());
    b.push(0xA2); // f64.mul
    b.push(0x44);
    b.extend_from_slice(&0.5f64.to_le_bytes());
    b.push(0xA0); // f64.add
    b.push(0xB1); // i64.trunc_f64_u
    lset(&mut b, 7);
    // Handle carry when rounding pushes fpart to 1_000_000
    lget(&mut b, 7);
    i64c(&mut b, 1_000_000);
    b.push(0x5A); // i64.ge_u
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 6);
    i64c(&mut b, 1);
    b.push(0x7C);
    lset(&mut b, 6);
    i64c(&mut b, 0);
    lset(&mut b, 7);
    b.push(0x0B);

    // Format integer part backward ending at byte 40 (so 16..40 holds sign + digits).
    i32c(&mut b, 40);
    lset(&mut b, 3);
    lget(&mut b, 6);
    b.push(0x50);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 3);
    i32c(&mut b, 1);
    b.push(0x6B);
    lset(&mut b, 3);
    lget(&mut b, 3);
    i32c(&mut b, b'0' as i64);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    b.push(0x05);
    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 6);
    b.push(0x50);
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 3);
    i32c(&mut b, 1);
    b.push(0x6B);
    lset(&mut b, 3);
    lget(&mut b, 3);
    lget(&mut b, 6);
    i64c(&mut b, 10);
    b.push(0x82); // i64.rem_u
    b.push(0xA7);
    i32c(&mut b, b'0' as i64);
    b.push(0x6A);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    lget(&mut b, 6);
    i64c(&mut b, 10);
    b.push(0x80); // i64.div_u
    lset(&mut b, 6);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);
    b.push(0x0B);

    lget(&mut b, 4);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 3);
    i32c(&mut b, 1);
    b.push(0x6B);
    lset(&mut b, 3);
    lget(&mut b, 3);
    i32c(&mut b, b'-' as i64);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    b.push(0x0B);

    // If fpart == 0, append '\n' at 40 and write.
    lget(&mut b, 7);
    b.push(0x50);
    b.push(0x04);
    b.push(BLOCK_EMPTY);
    i32c(&mut b, 40);
    i32c(&mut b, b'\n' as i64);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    i32c(&mut b, 41);
    lget(&mut b, 3);
    b.push(0x6B);
    lset(&mut b, 5);
    emit_fd_write_stdout(&mut b, fd_write_fn, 3, 5);
    b.push(0x0F);
    b.push(0x0B);

    // Append '.' at 40 and 6 fractional digits at 41..47.
    i32c(&mut b, 40);
    i32c(&mut b, b'.' as i64);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    i32c(&mut b, 46);
    lset(&mut b, 8);
    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 8);
    i32c(&mut b, 41);
    b.push(0x48); // i32.lt_s
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 8);
    lget(&mut b, 7);
    i64c(&mut b, 10);
    b.push(0x82);
    b.push(0xA7);
    i32c(&mut b, b'0' as i64);
    b.push(0x6A);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    lget(&mut b, 7);
    i64c(&mut b, 10);
    b.push(0x80);
    lset(&mut b, 7);
    lget(&mut b, 8);
    i32c(&mut b, 1);
    b.push(0x6B);
    lset(&mut b, 8);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);

    // Trim trailing '0's from 46 downward.
    i32c(&mut b, 47);
    lset(&mut b, 9);
    b.push(0x02);
    b.push(BLOCK_EMPTY);
    b.push(0x03);
    b.push(BLOCK_EMPTY);
    lget(&mut b, 9);
    i32c(&mut b, 41);
    b.push(0x4C); // i32.le_s
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 9);
    i32c(&mut b, 1);
    b.push(0x6B);
    b.push(0x2D); // i32.load8_u
    b.push(0x00);
    push_uleb128(&mut b, 0);
    i32c(&mut b, b'0' as i64);
    b.push(0x47); // i32.ne
    b.push(0x0D);
    push_uleb128(&mut b, 1);
    lget(&mut b, 9);
    i32c(&mut b, 1);
    b.push(0x6B);
    lset(&mut b, 9);
    b.push(0x0C);
    push_uleb128(&mut b, 0);
    b.push(0x0B);
    b.push(0x0B);

    lget(&mut b, 9);
    i32c(&mut b, b'\n' as i64);
    b.push(0x3A);
    b.push(0x00);
    push_uleb128(&mut b, 0);
    lget(&mut b, 9);
    i32c(&mut b, 1);
    b.push(0x6A);
    lget(&mut b, 3);
    b.push(0x6B);
    lset(&mut b, 5);
    emit_fd_write_stdout(&mut b, fd_write_fn, 3, 5);
    b.push(0x0B);
    b
}
