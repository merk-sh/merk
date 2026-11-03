// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Script, console} from "forge-std/Script.sol";
import {RootCommitment} from "../src/RootCommitment.sol";

/// forge script script/Deploy.s.sol --rpc-url robinhood --broadcast
///
/// Env: MERK_OWNER, MERK_COMMITTER (defaults to the broadcaster).
contract Deploy is Script {
    function run() external returns (RootCommitment c) {
        address owner = vm.envOr("MERK_OWNER", msg.sender);
        address committer = vm.envOr("MERK_COMMITTER", msg.sender);
        require(block.chainid == 4663, "not Robinhood Chain");

        vm.startBroadcast();
        c = new RootCommitment(owner, committer);
        vm.stopBroadcast();

        console.log("RootCommitment", address(c));
    }
}
