fn main() {
    let mut big = String::new();
    for _ in 0..5000 {
        big.push_str("row,val\n");
    }
    let rows: Vec<Vec<&str>> = big
        .lines()
        .map(|line| line.split(',').collect())
        .collect();
    println!("{}", rows.len());
}
