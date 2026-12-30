use std::hint::black_box;

fn main() {
    let mut acc: i64 = black_box(1);
    let mut i: i64 = black_box(0);
    let n: i64 = black_box(50_000_000);
    while i < n {
        acc = acc.checked_add(3).expect("overflow");
        acc = acc.checked_sub(2).expect("overflow");
        acc = acc.checked_mul(1).expect("overflow");
        i = i.checked_add(1).expect("overflow");
    }
    println!("{}", acc);
}
