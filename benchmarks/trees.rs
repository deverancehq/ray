enum Tree {
    Leaf,
    Node(Box<Tree>, Box<Tree>),
}

fn build(depth: i64) -> Tree {
    if depth == 0 { return Tree::Leaf }
    Tree::Node(Box::new(build(depth - 1)), Box::new(build(depth - 1)))
}

fn count(tree: &Tree) -> i64 {
    match tree {
        Tree::Leaf => 1,
        Tree::Node(left, right) => count(left) + count(right),
    }
}

fn input() -> i64 {
    std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(0)
}

fn main() {
    let mut total = 0;
    for _ in 0..40 {
        total += count(&build(input()));
    }
    println!("{total}");
}
