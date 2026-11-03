// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

/// @title RootCommitment
/// @notice Append-only log of MERK epoch roots (scoring spec §9).
///
/// Each epoch commits a Merkle root over the canonical indexed history and the
/// declared price inputs for a contiguous block range. Any record can be
/// checked against a committed root with `verify`.
///
/// Stage 0 trust model: a single committer key posts roots. Roots are not yet
/// challengeable; see docs/trust-model.md.
contract RootCommitment {
    struct Epoch {
        bytes32 root;
        uint64 fromBlock;
        uint64 toBlock;
        uint16 specVersion;
        uint64 committedAt;
    }

    /// @notice Node prefix used when hashing two siblings (spec §9.2).
    bytes1 internal constant NODE_PREFIX = 0x01;

    address public owner;
    address public pendingOwner;
    address public committer;

    /// @notice Number of epochs committed; also the next epoch id.
    uint64 public epochCount;

    mapping(uint64 epoch => Epoch) internal _epochs;

    event RootCommitted(
        uint64 indexed epoch, bytes32 indexed root, uint64 fromBlock, uint64 toBlock, uint16 specVersion
    );
    event CommitterChanged(address indexed previous, address indexed next);
    event OwnershipTransferStarted(address indexed previous, address indexed next);
    event OwnershipTransferred(address indexed previous, address indexed next);

    error NotOwner();
    error NotPendingOwner();
    error NotCommitter();
    error WrongEpoch(uint64 expected, uint64 got);
    error NotContiguous(uint64 expectedFrom, uint64 got);
    error BadRange();
    error EmptyRoot();
    error UnknownEpoch(uint64 epoch);

    modifier onlyOwner() {
        if (msg.sender != owner) revert NotOwner();
        _;
    }

    constructor(address owner_, address committer_) {
        owner = owner_;
        committer = committer_;
        emit OwnershipTransferred(address(0), owner_);
        emit CommitterChanged(address(0), committer_);
    }

    // ------------------------------------------------------------------ commit

    /// @notice Commit the root for `epoch`. Epochs are sequential and their
    /// block ranges contiguous: epoch n+1 starts at epoch n's `toBlock + 1`.
    function commit(uint64 epoch, bytes32 root, uint64 fromBlock, uint64 toBlock, uint16 specVersion) external {
        if (msg.sender != committer) revert NotCommitter();
        if (epoch != epochCount) revert WrongEpoch(epochCount, epoch);
        if (root == bytes32(0)) revert EmptyRoot();
        if (toBlock < fromBlock) revert BadRange();
        if (epoch > 0) {
            uint64 expected = _epochs[epoch - 1].toBlock + 1;
            if (fromBlock != expected) revert NotContiguous(expected, fromBlock);
        }

        _epochs[epoch] = Epoch({
            root: root,
            fromBlock: fromBlock,
            toBlock: toBlock,
            specVersion: specVersion,
            committedAt: uint64(block.timestamp)
        });
        epochCount = epoch + 1;
        emit RootCommitted(epoch, root, fromBlock, toBlock, specVersion);
    }

    // ------------------------------------------------------------------ read

    function epochs(uint64 epoch) external view returns (Epoch memory e) {
        if (epoch >= epochCount) revert UnknownEpoch(epoch);
        e = _epochs[epoch];
    }

    function latest() external view returns (uint64 epoch, Epoch memory e) {
        if (epochCount == 0) revert UnknownEpoch(0);
        epoch = epochCount - 1;
        e = _epochs[epoch];
    }

    /// @notice True iff `leaf` has a Merkle path `proof` to `epoch`'s root.
    function verify(uint64 epoch, bytes32 leaf, bytes32[] calldata proof) external view returns (bool) {
        if (epoch >= epochCount) return false;
        return computeRoot(leaf, proof) == _epochs[epoch].root;
    }

    /// @notice Fold a sibling path into a root using sorted-pair hashing.
    function computeRoot(bytes32 leaf, bytes32[] calldata proof) public pure returns (bytes32 node) {
        node = leaf;
        for (uint256 i; i < proof.length; ++i) {
            node = hashPair(node, proof[i]);
        }
    }

    /// @notice keccak256(0x01 ‖ min(a, b) ‖ max(a, b))
    function hashPair(bytes32 a, bytes32 b) public pure returns (bytes32) {
        return a <= b ? keccak256(abi.encodePacked(NODE_PREFIX, a, b)) : keccak256(abi.encodePacked(NODE_PREFIX, b, a));
    }

    // ------------------------------------------------------------------ admin

    function setCommitter(address next) external onlyOwner {
        emit CommitterChanged(committer, next);
        committer = next;
    }

    function transferOwnership(address next) external onlyOwner {
        pendingOwner = next;
        emit OwnershipTransferStarted(owner, next);
    }

    function acceptOwnership() external {
        if (msg.sender != pendingOwner) revert NotPendingOwner();
        emit OwnershipTransferred(owner, msg.sender);
        owner = msg.sender;
        pendingOwner = address(0);
    }
}
