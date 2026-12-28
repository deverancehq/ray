fn input() -> i64 {
    std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(0)
}

fn main() {
    let numbers: Vec<i64> = (0..input()).collect();
    let mut total: i64 = 0;
    for round in 0..10 {
        // Collected at each step, as the Rose version does.
        let mapped: Vec<i64> = numbers.iter().map(|n| n * 3 + round).collect();
        let even: Vec<i64> = mapped.into_iter().filter(|n| n % 2 == 0).collect();
        total += even.iter().fold(0, |a, b| a + b);
    }
    println!("{total}");
}
