fn main() {
    let mut seed: i64 = std::hint::black_box(7);
    let mut numbers = Vec::new();
    for _ in 0..3_000_000 {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        numbers.push(seed);
    }
    let mut sorted = numbers.clone();
    sorted.sort();
    println!("{} {}", sorted[0], sorted[sorted.len() - 1]);
}
