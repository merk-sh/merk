//! Check one transition input (JSON on stdin), e.g. from
//! `merk-indexer audit --epoch N --dump-wallet 0x…`.
//!
//! `cargo run -p merk-program --example verify < input.json`

use std::io::Read;

use merk_program::{verify_transition, TransitionInput};

fn main() {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s).expect("read stdin");
    let input: TransitionInput = serde_json::from_str(&s).expect("parse TransitionInput");
    match verify_transition(&input) {
        Ok(out) => println!(
            "ok epoch {} wallet {} public values 0x{}",
            out.epoch,
            out.wallet,
            hex(&out.encode())
        ),
        Err(e) => {
            println!("rejected: {e:?}");
            std::process::exit(1);
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
