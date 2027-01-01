// Rust has no decimal type: the same 18 places in an `i128`, written by hand.
const ONE: i128 = 1_000_000_000_000_000_000;

fn multiply(a: i128, b: i128) -> i128 {
    (a / 10_000_000_000).checked_mul(b / 100_000_000).expect("overflow")
}

fn show(value: i128) -> String {
    let (whole, fraction) = (value / ONE, (value % ONE).unsigned_abs());
    if fraction == 0 {
        return whole.to_string();
    }
    format!("{whole}.{}", format!("{fraction:018}").trim_end_matches('0'))
}

fn main() {
    let count: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(0);
    let cent = ONE / 100;
    let prices = [1999 * cent, 50 * cent, 325 * cent, 10000 * cent];
    let mut total: i128 = 0;
    for i in 0..count {
        total = total.checked_add(multiply(prices[i % 4], 3 * ONE)).expect("overflow") - 125 * cent;
        if total > 1_000_000 * ONE {
            total -= 99_999_999 * cent;
        }
    }
    let mut lines = Vec::new();
    for i in 0..count {
        lines.push(prices[i % 4] + cent);
    }
    println!("{}", show(total));
    println!("{}", show(lines.iter().fold(0, |sum: i128, line| sum.checked_add(*line).expect("overflow"))));
}
