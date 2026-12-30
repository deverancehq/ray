use std::fmt::Write;

fn input() -> i64 {
    std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(0)
}

fn main() {
    let mut text = String::new();
    for i in 0..input() {
        write!(text, "{}", i % 10).unwrap();
    }
    println!("{}", text.len());
}
