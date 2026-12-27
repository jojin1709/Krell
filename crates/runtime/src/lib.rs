//! Kestrel runtime.
//!
//! Small runtime library linked into compiled Kestrel programs. It provides
//! value construction, string concatenation, basic arithmetic/comparison, and
//! the built-in `say` function.
//!
//! Values are stored in a process-global table and referenced by opaque i64
//! handles. This is intentionally simple for Milestone 1.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug)]
enum Value {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
}

struct Store {
    values: HashMap<i64, Value>,
    next: i64,
}

impl Store {
    fn new() -> Self {
        Self {
            values: HashMap::new(),
            next: 1,
        }
    }

    fn insert(&mut self, v: Value) -> i64 {
        let id = self.next;
        self.next += 1;
        self.values.insert(id, v);
        id
    }

    fn get(&self, id: i64) -> Option<&Value> {
        self.values.get(&id)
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

fn read_value(id: i64) -> Option<Value> {
    with_store(|s| s.get(id).cloned())
}

#[no_mangle]
pub extern "C" fn kestrel_rt_new_int(v: i64) -> i64 {
    with_store(|s| s.insert(Value::Int(v)))
}

#[no_mangle]
pub extern "C" fn kestrel_rt_new_float(bits: i64) -> i64 {
    let v = f64::from_bits(bits as u64);
    with_store(|s| s.insert(Value::Float(v)))
}

#[no_mangle]
pub extern "C" fn kestrel_rt_new_bool(v: i64) -> i64 {
    with_store(|s| s.insert(Value::Bool(v != 0)))
}

#[no_mangle]
/// # Safety
/// `ptr` must point to `len` bytes of valid UTF-8 (or at least valid bytes)
/// for the duration of this call. The runtime copies the bytes.
pub unsafe extern "C" fn kestrel_rt_new_string(ptr: i64, len: i64) -> i64 {
    if ptr == 0 || len < 0 {
        return with_store(|s| s.insert(Value::Str(String::new())));
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let s = String::from_utf8_lossy(slice).into_owned();
    with_store(|st| st.insert(Value::Str(s)))
}

#[no_mangle]
pub extern "C" fn kestrel_rt_concat(a: i64, b: i64) -> i64 {
    let va = read_value(a);
    let vb = read_value(b);
    let sa = match va {
        Some(Value::Str(s)) => s,
        Some(other) => format_value(&other),
        None => String::new(),
    };
    let sb = match vb {
        Some(Value::Str(s)) => s,
        Some(other) => format_value(&other),
        None => String::new(),
    };
    with_store(|s| s.insert(Value::Str(format!("{}{}", sa, sb))))
}

fn as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
}

fn as_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Int(i) => Some(*i),
        _ => None,
    }
}

#[no_mangle]
pub extern "C" fn kestrel_rt_binop(op: i64, lhs: i64, rhs: i64) -> i64 {
    let lv = read_value(lhs);
    let rv = read_value(rhs);
    let (Some(lv), Some(rv)) = (lv, rv) else {
        return with_store(|s| s.insert(Value::Int(0)));
    };

    let result = match op {
        0 => {
            // add
            if let (Some(a), Some(b)) = (as_i64(&lv), as_i64(&rv)) {
                Value::Int(a.wrapping_add(b))
            } else if let (Some(a), Some(b)) = (as_f64(&lv), as_f64(&rv)) {
                Value::Float(a + b)
            } else {
                Value::Int(0)
            }
        }
        1 => {
            // sub
            if let (Some(a), Some(b)) = (as_i64(&lv), as_i64(&rv)) {
                Value::Int(a.wrapping_sub(b))
            } else if let (Some(a), Some(b)) = (as_f64(&lv), as_f64(&rv)) {
                Value::Float(a - b)
            } else {
                Value::Int(0)
            }
        }
        2 => {
            // mul
            if let (Some(a), Some(b)) = (as_i64(&lv), as_i64(&rv)) {
                Value::Int(a.wrapping_mul(b))
            } else if let (Some(a), Some(b)) = (as_f64(&lv), as_f64(&rv)) {
                Value::Float(a * b)
            } else {
                Value::Int(0)
            }
        }
        3 => {
            // div
            if let (Some(a), Some(b)) = (as_i64(&lv), as_i64(&rv)) {
                if b == 0 {
                    Value::Float(f64::NAN)
                } else {
                    Value::Float((a as f64) / (b as f64))
                }
            } else if let (Some(a), Some(b)) = (as_f64(&lv), as_f64(&rv)) {
                Value::Float(a / b)
            } else {
                Value::Int(0)
            }
        }
        4 => {
            // rem
            if let (Some(a), Some(b)) = (as_i64(&lv), as_i64(&rv)) {
                if b == 0 {
                    Value::Int(0)
                } else {
                    Value::Int(a % b)
                }
            } else {
                Value::Int(0)
            }
        }
        5 => {
            // eq
            Value::Bool(values_equal(&lv, &rv))
        }
        6 => {
            // ne
            Value::Bool(!values_equal(&lv, &rv))
        }
        7 => {
            // lt
            cmp_values(&lv, &rv, |o| o.is_lt())
        }
        8 => {
            // le
            cmp_values(&lv, &rv, |o| o.is_le())
        }
        9 => {
            // gt
            cmp_values(&lv, &rv, |o| o.is_gt())
        }
        10 => {
            // ge
            cmp_values(&lv, &rv, |o| o.is_ge())
        }
        _ => Value::Int(0),
    };

    with_store(|s| s.insert(result))
}

fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x.to_bits() == y.to_bits(),
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Str(x), Value::Str(y)) => x == y,
        _ => false,
    }
}

fn cmp_values(a: &Value, b: &Value, f: impl Fn(std::cmp::Ordering) -> bool) -> Value {
    let ord = match (a, b) {
        (Value::Int(x), Value::Int(y)) => Some(x.cmp(y)),
        (Value::Float(x), Value::Float(y)) => x.partial_cmp(y),
        _ => None,
    };
    Value::Bool(ord.map(f).unwrap_or(false))
}

#[no_mangle]
pub extern "C" fn kestrel_rt_neg(v: i64) -> i64 {
    let val = read_value(v);
    let result = match val {
        Some(Value::Int(i)) => Value::Int(-i),
        Some(Value::Float(f)) => Value::Float(-f),
        _ => Value::Int(0),
    };
    with_store(|s| s.insert(result))
}

#[no_mangle]
pub extern "C" fn kestrel_rt_not(v: i64) -> i64 {
    let val = read_value(v);
    let result = match val {
        Some(Value::Bool(b)) => Value::Bool(!b),
        _ => Value::Bool(false),
    };
    with_store(|s| s.insert(result))
}

/// Returns 1 if the value is truthy (Bool(true)), 0 otherwise.
/// Used by compiled code for conditional branches.
#[no_mangle]
pub extern "C" fn kestrel_rt_truthy(v: i64) -> i64 {
    let val = read_value(v);
    match val {
        Some(Value::Bool(b)) => {
            if b {
                1
            } else {
                0
            }
        }
        Some(Value::Int(i)) if i != 0 => 1,
        Some(Value::Int(_)) => 0,
        _ => 0,
    }
}

fn format_value(v: &Value) -> String {
    match v {
        Value::Int(i) => i.to_string(),
        Value::Float(f) => {
            if f.fract() == 0.0 && f.is_finite() {
                // Keep a friendly representation; 5.0 -> "5"
                // but we should preserve float-ness? Actually examples expect "5"?
                // hello example prints add(2,3) => 5 (int). float printing: show as float.
                format!("{}", f)
            } else {
                format!("{}", f)
            }
        }
        Value::Bool(b) => b.to_string(),
        Value::Str(s) => s.clone(),
    }
}

#[no_mangle]
pub extern "C" fn kestrel_rt_say(v: i64) {
    let val = read_value(v);
    if let Some(val) = val {
        println!("{}", format_value(&val));
    } else {
        println!("<unknown value>");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_round_trip_and_add() {
        let a = kestrel_rt_new_int(2);
        let b = kestrel_rt_new_int(3);
        let c = kestrel_rt_binop(0, a, b);
        match read_value(c) {
            Some(Value::Int(5)) => {}
            other => panic!("expected Int(5), got {:?}", other),
        }
    }

    #[test]
    fn string_concat_and_say_format() {
        let hello = b"Hello, ";
        let name = b"Jojin";
        let a = unsafe { kestrel_rt_new_string(hello.as_ptr() as i64, hello.len() as i64) };
        let b = unsafe { kestrel_rt_new_string(name.as_ptr() as i64, name.len() as i64) };
        let c = kestrel_rt_concat(a, b);
        match read_value(c) {
            Some(Value::Str(s)) => assert_eq!(s, "Hello, Jojin"),
            other => panic!("expected string, got {:?}", other),
        }
    }

    #[test]
    fn comparisons() {
        let a = kestrel_rt_new_int(2);
        let b = kestrel_rt_new_int(3);
        let lt = kestrel_rt_binop(7, a, b);
        let eq = kestrel_rt_binop(5, a, b);
        assert!(matches!(read_value(lt), Some(Value::Bool(true))));
        assert!(matches!(read_value(eq), Some(Value::Bool(false))));
    }

    #[test]
    fn truthy() {
        let t = kestrel_rt_new_bool(1);
        let f = kestrel_rt_new_bool(0);
        assert_eq!(kestrel_rt_truthy(t), 1);
        assert_eq!(kestrel_rt_truthy(f), 0);
    }
}
