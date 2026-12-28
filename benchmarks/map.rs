use std::collections::HashMap;

fn main() {
    let mut counts: HashMap<i64, i64> = HashMap::new();
    let mut seed: i64 = std::hint::black_box(1);
    for _ in 0..5_000_000 {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        *counts.entry(seed / 65536 % 10000).or_insert(0) += 1;
    }
    let total: i64 = counts.values().sum();
    println!("{} {}", counts.len(), total);
}
