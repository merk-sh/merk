//! SP1 guest: reads a `TransitionInput`, runs the stage 1 statement and
//! commits its public values. The proof attests that the summary committed
//! in `root` for `wallet` is the correct replay of committed inputs.

#![no_main]
sp1_zkvm::entrypoint!(main);

use merk_program::{verify_transition, TransitionInput};

pub fn main() {
    let input: TransitionInput = sp1_zkvm::io::read();
    let out = verify_transition(&input).expect("transition does not verify");
    sp1_zkvm::io::commit_slice(&out.encode());
}
