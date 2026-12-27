//! Kestrel runtime.
//!
//! Runtime support for compiled Kestrel programs.
//! Int/float/bool are native Cranelift values; only strings are heap-managed
//! by this runtime. Strings are reference-counted and freed when released.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

struct StrEntry {
    s: String,
    refs: i64,
}

struct Store {
    strings: HashMap<i64, StrEntry>,
    next: i64,
    free: Vec<i64>,
}

impl Store {
    fn new() -> Self {
        Self {
            strings: HashMap::new(),
            next: 1,
            free: Vec::new(),
        }
    }
    fn insert(&mut self, s: String) -> i64 {
        let id = self.free.pop().unwrap_or_else(|| {
            let id = self.next;
            self.next += 1;
            id
        });
        self.strings.insert(id, StrEntry { s, refs: 1 });
        id
    }
    fn get(&self, id: i64) -> Option<String> {
        self.strings.get(&id).map(|e| e.s.clone())
    }
    fn retain(&mut self, id: i64) {
        if let Some(e) = self.strings.get_mut(&id) {
            e.refs += 1;
        }
    }
    fn release(&mut self, id: i64) {
        let mut should_remove = false;
        if let Some(e) = self.strings.get_mut(&id) {
            e.refs -= 1;
            if e.refs <= 0 {
                should_remove = true;
            }
        }
        if should_remove {
            self.strings.remove(&id);
            self.free.push(id);
        }
    }
}

fn store() -> &'static Mutex<Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(Store::new()))
}
fn with_store<T>(f: impl FnOnce(&mut Store) -> T) -> T {
    match store().lock() {
        Ok(mut g) => f(&mut g),
        Err(poisoned) => {
            let mut g = poisoned.into_inner();
            f(&mut g)
        }
    }
}

/// # Safety
/// ptr must point to len bytes.
#[no_mangle]
pub unsafe extern "C" fn kestrel_rt_new_string(ptr: i64, len: i64) -> i64 {
    if ptr == 0 || len <= 0 {
        return with_store(|s| s.insert(String::new()));
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let s = String::from_utf8_lossy(slice).into_owned();
    with_store(|st| st.insert(s))
}

#[no_mangle]
pub extern "C" fn kestrel_rt_str_retain(h: i64) {
    with_store(|s| s.retain(h));
}

#[no_mangle]
pub extern "C" fn kestrel_rt_str_release(h: i64) {
    with_store(|s| s.release(h));
}

#[no_mangle]
pub extern "C" fn kestrel_rt_concat(a: i64, b: i64) -> i64 {
    let sa = with_store(|s| s.get(a)).unwrap_or_default();
    let sb = with_store(|s| s.get(b)).unwrap_or_default();
    let out = with_store(|s| s.insert(format!("{}{}", sa, sb)));
    // consume inputs
    with_store(|s| s.release(a));
    with_store(|s| s.release(b));
    out
}

#[no_mangle]
pub extern "C" fn kestrel_rt_str_eq(a: i64, b: i64) -> i64 {
    let sa = with_store(|s| s.get(a));
    let sb = with_store(|s| s.get(b));
    if sa == sb {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn kestrel_rt_say_int(v: i64) {
    println!("{}", v);
}

#[no_mangle]
pub extern "C" fn kestrel_rt_say_float(v: f64) {
    if v.fract() == 0.0 && v.is_finite() {
        println!("{:.1}", v);
    } else {
        println!("{}", v);
    }
}

#[no_mangle]
pub extern "C" fn kestrel_rt_say_bool(v: i64) {
    println!("{}", if v != 0 { "true" } else { "false" });
}

#[no_mangle]
pub extern "C" fn kestrel_rt_say_string(h: i64) {
    let s = with_store(|s| s.get(h)).unwrap_or_else(|| "<bad string>".to_string());
    println!("{}", s);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_new_concat_release() {
        let a = unsafe { kestrel_rt_new_string(b"Hello, ".as_ptr() as i64, 7) };
        let b = unsafe { kestrel_rt_new_string(b"Jojin".as_ptr() as i64, 5) };
        let c = kestrel_rt_concat(a, b);
        let s = with_store(|st| st.get(c)).unwrap();
        assert_eq!(s, "Hello, Jojin");
        // concat consumed a and b
        assert!(with_store(|st| st.get(a)).is_none());
        assert!(with_store(|st| st.get(b)).is_none());
        kestrel_rt_str_release(c);
        assert!(with_store(|st| st.get(c)).is_none());
    }

    #[test]
    fn retain_keeps_string() {
        let a = unsafe { kestrel_rt_new_string(b"hi".as_ptr() as i64, 2) };
        kestrel_rt_str_retain(a);
        kestrel_rt_str_release(a);
        let still = with_store(|st| st.get(a));
        assert_eq!(still.as_deref(), Some("hi"));
        kestrel_rt_str_release(a);
        let gone = with_store(|st| st.get(a));
        assert!(gone.is_none());
    }

    #[test]
    fn str_eq_works() {
        let a = unsafe { kestrel_rt_new_string(b"abc".as_ptr() as i64, 3) };
        let b = unsafe { kestrel_rt_new_string(b"abc".as_ptr() as i64, 3) };
        let c = unsafe { kestrel_rt_new_string(b"def".as_ptr() as i64, 3) };
        assert_eq!(kestrel_rt_str_eq(a, b), 1);
        assert_eq!(kestrel_rt_str_eq(a, c), 0);
        kestrel_rt_str_release(a);
        kestrel_rt_str_release(b);
        kestrel_rt_str_release(c);
    }

    #[test]
    fn say_functions_do_not_panic() {
        kestrel_rt_say_int(42);
        kestrel_rt_say_bool(1);
        kestrel_rt_say_bool(0);
        kestrel_rt_say_float(3.5);
        let s = unsafe { kestrel_rt_new_string(b"ok".as_ptr() as i64, 2) };
        kestrel_rt_say_string(s);
        kestrel_rt_str_release(s);
    }
}
