use std::collections::HashMap;
use std::env;

#[derive(Clone)]
struct Row {
    #[allow(dead_code)]
    id: i64,
    group: i64,
    value: i64,
}

fn main() {
    let count: i64 = env::args().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut rows = Vec::with_capacity(count as usize);
    for i in 0..count {
        rows.push(Row { id: i, group: i % 64, value: ((i % 1000) * 2654435761) % 1000 });
    }
    let mut picked: Vec<Row> = rows
        .into_iter()
        .filter(|row| row.value % 3 == 0)
        .map(|mut row| {
            row.value *= 2;
            row
        })
        .collect();
    picked.sort_by_key(|row| row.value);
    let mut sums: HashMap<i64, i64> = HashMap::new();
    for row in &picked {
        *sums.entry(row.group).or_insert(0) += row.value;
    }
    let total: i64 = sums.values().sum();
    println!(
        "{} {} {} {}",
        picked.len(),
        picked[0].value,
        picked[picked.len() - 1].value,
        total
    );
}
