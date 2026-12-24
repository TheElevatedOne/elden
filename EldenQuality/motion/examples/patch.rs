//! patch vs|bones|ps|water IN.ll OUT.ll: for checking the changed shaders without the game.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let text = std::fs::read_to_string(&a[2]).expect("the shader");
    let done = match a[1].as_str() {
        "ps" => elden_motion::pixel(&text),
        "water" => elden_motion::water(&text),
        kind => elden_motion::vertex(&text, kind == "bones"),
    };
    match done {
        Ok(new) => std::fs::write(&a[3], new).expect("the changed shader"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
