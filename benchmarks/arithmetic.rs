fn input() -> i64 {
    std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(0)
}

fn main() {
    let mut seed: i64 = input();
    let mut sum: i64 = 0;
    for _ in 0..200_000_000 {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        sum += seed % 1000;
    }
    println!("{sum}");
}
