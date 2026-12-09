// Временная трассировка дерева блоков (удалить после отладки M5).
fn main() {
    let md = std::env::args().nth(1).expect("markdown на входе");
    let html = md2ansi::parse_markdown(&md);
    eprintln!("html = {html:?}");
}
