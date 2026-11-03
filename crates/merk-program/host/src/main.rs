//! Execute the stage 1 guest in the SP1 zkVM (no proof) on one input.
//!
//! `cargo run --release -- ../fixtures/transition.json`
//!
//! Fails unless the guest's committed public values equal what
//! `verify_transition` returns natively. Prints the instruction count, which
//! is what proving cost scales with.

use merk_program::{verify_transition, TransitionInput};
use sp1_sdk::blocking::{Prover, ProverClient};
use sp1_sdk::{include_elf, Elf, SP1Stdin};

const ELF: Elf = include_elf!("merk-program-guest");

fn main() {
    let path = std::env::args().nth(1).expect("usage: merk-program-host <input.json>");
    let input: TransitionInput =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read input")).expect("parse input");

    let native = verify_transition(&input).expect("input does not verify natively").encode();

    let client = ProverClient::builder().light().build();
    let mut stdin = SP1Stdin::new();
    stdin.write(&input);
    let (public_values, report) = client.execute(ELF, stdin).run().expect("guest execution failed");

    assert_eq!(public_values.to_vec(), native, "zkVM public values differ from the native run");
    println!(
        "ok: zkVM public values match native ({} bytes); {} instructions; {} events, {} committed prices",
        native.len(),
        report.total_instruction_count(),
        input.events.len(),
        input.prices.len()
    );
}
