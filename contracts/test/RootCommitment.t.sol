// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {RootCommitment} from "../src/RootCommitment.sol";

contract RootCommitmentTest is Test {
    RootCommitment c;
    address owner = makeAddr("owner");
    address committer = makeAddr("committer");

    // Vector from `cargo run -p merk-core --example test_vector`.
    bytes32 constant ROOT = 0xa670aa0be7f67085950a80fab1e1a75a0b92a8e48c9ed90911a4ac18ba632350;
    bytes32 constant LEAF = 0x8b1ee1fe558a710f2082c69143e46b930ca5b3307f4ef06163c48fb327111f2d;

    function setUp() public {
        c = new RootCommitment(owner, committer);
    }

    function _proof() internal pure returns (bytes32[] memory p) {
        p = new bytes32[](1);
        p[0] = 0x7e4c8b04744c33a7fb429925d6570391622611dca75ff372c090d069568f2946;
    }

    // ---------------------------------------------------------- cross-language

    function test_PriceLeafMatchesRust() public pure {
        // price_set_leaf([{ token = 0x0303…03, timestamp = 1_700_000_003, price = 3e18 }])
        address token = address(bytes20(hex"0303030303030303030303030303030303030303"));
        bytes32 leaf = keccak256(
            abi.encodePacked(bytes1(0x00), bytes1(0x02), uint32(1), token, uint64(1_700_000_003), uint128(3e18))
        );
        assertEq(leaf, LEAF);
    }

    function test_ComputeRootMatchesRust() public view {
        assertEq(c.computeRoot(LEAF, _proof()), ROOT);
    }

    function test_VerifyAgainstCommittedRoot() public {
        vm.prank(committer);
        c.commit(0, ROOT, 1, 100, 0);
        assertTrue(c.verify(0, LEAF, _proof()));

        bytes32[] memory bad = _proof();
        bad[0] = bytes32(uint256(bad[0]) ^ 1);
        assertFalse(c.verify(0, LEAF, bad));
        assertFalse(c.verify(1, LEAF, _proof()));
    }

    // ---------------------------------------------------------- commit rules

    function test_EpochsAreSequentialAndContiguous() public {
        vm.startPrank(committer);
        c.commit(0, ROOT, 0, 99, 0);

        vm.expectRevert(abi.encodeWithSelector(RootCommitment.WrongEpoch.selector, 1, 2));
        c.commit(2, ROOT, 100, 199, 0);

        vm.expectRevert(abi.encodeWithSelector(RootCommitment.NotContiguous.selector, 100, 101));
        c.commit(1, ROOT, 101, 199, 0);

        c.commit(1, ROOT, 100, 199, 0);
        vm.stopPrank();

        (uint64 epoch, RootCommitment.Epoch memory e) = c.latest();
        assertEq(epoch, 1);
        assertEq(e.fromBlock, 100);
        assertEq(e.toBlock, 199);
        assertEq(c.epochCount(), 2);
    }

    function test_RejectsBadInput() public {
        vm.startPrank(committer);
        vm.expectRevert(RootCommitment.EmptyRoot.selector);
        c.commit(0, bytes32(0), 0, 1, 0);
        vm.expectRevert(RootCommitment.BadRange.selector);
        c.commit(0, ROOT, 5, 4, 0);
        vm.stopPrank();
    }

    function test_OnlyCommitterCommits() public {
        vm.expectRevert(RootCommitment.NotCommitter.selector);
        c.commit(0, ROOT, 0, 1, 0);
    }

    function test_UnknownEpochReverts() public {
        vm.expectRevert(abi.encodeWithSelector(RootCommitment.UnknownEpoch.selector, 0));
        c.epochs(0);
    }

    // ---------------------------------------------------------- admin

    function test_SetCommitter() public {
        address next = makeAddr("next");
        vm.expectRevert(RootCommitment.NotOwner.selector);
        c.setCommitter(next);

        vm.prank(owner);
        c.setCommitter(next);
        assertEq(c.committer(), next);
    }

    function test_TwoStepOwnership() public {
        address next = makeAddr("next");
        vm.prank(owner);
        c.transferOwnership(next);
        assertEq(c.owner(), owner);

        vm.expectRevert(RootCommitment.NotPendingOwner.selector);
        c.acceptOwnership();

        vm.prank(next);
        c.acceptOwnership();
        assertEq(c.owner(), next);
        assertEq(c.pendingOwner(), address(0));
    }

    function testFuzz_HashPairIsSymmetric(bytes32 a, bytes32 b) public view {
        assertEq(c.hashPair(a, b), c.hashPair(b, a));
    }
}
