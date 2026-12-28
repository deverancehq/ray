use std::collections::HashMap;

fn input() -> i64 {
    std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(0)
}

fn main() {
    let mut counts: HashMap<i64, i64> = HashMap::new();
    let mut seed: i64 = input();
    for _ in 0..5_000_000 {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        *counts.entry(seed / 65536 % 10000).or_insert(0) += 1;
    }
    let total: i64 = counts.values().sum();
    println!("{} {}", counts.len(), total);
}
