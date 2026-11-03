// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {RootCommitment} from "../src/RootCommitment.sol";

contract RootCommitmentTest is Test {
    RootCommitment c;
    address owner = makeAddr("owner");
    address committer = makeAddr("committer");

    // Vector from `cargo run -p merk-core --example test_vector`.
    bytes32 constant ROOT = 0xc5b5f2848534423e7700e44cd0315319fdfaa0cfb3c7f254ac43f4edd1940e2e;
    bytes32 constant LEAF = 0x96fa880865e50094c64797d97cd30f7947e78edf56a134ee9323181ccb3ff6b0;

    function setUp() public {
        c = new RootCommitment(owner, committer);
    }

    function _proof() internal pure returns (bytes32[] memory p) {
        p = new bytes32[](3);
        p[0] = 0x8008212b0150eea74b49e41cb237affdd37af0c1aef3fb72b584b0f68de1be40;
        p[1] = 0x54c05f25d171e41a7e58c1d73527204d3bc639870b95d17d77aba71cac9249af;
        p[2] = 0xfe1fde2dfe294ab520adac2715445cc5860200a13e0ce717bd36320cbc734d87;
    }

    // ---------------------------------------------------------- cross-language

    function test_PriceLeafMatchesRust() public pure {
        // price_leaf(token = 0x0303…03, timestamp = 1_700_000_003, price = 3e18)
        address token = address(bytes20(hex"0303030303030303030303030303030303030303"));
        bytes32 leaf =
            keccak256(abi.encodePacked(bytes1(0x00), bytes1(0x02), token, uint64(1_700_000_003), uint128(3e18)));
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
        bad[1] = bytes32(uint256(bad[1]) ^ 1);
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
