// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title Split
/// @notice The fixed 55 / 30 / 5 / 10 split of a paid call (Economy §1, Phase 1 spec §2).
/// @dev The epoch job applies `split` to every paid tally item and sums the parts into the
///      epoch's roots. Rounding dust always goes to the contributor, so for any set of items
///      the website and network totals never exceed their share of the aggregate. The
///      settlement contract enforces exactly that bound.
library Split {
    uint256 internal constant BPS = 10_000;
    uint256 internal constant CONTRIBUTOR_BPS = 5_500;
    uint256 internal constant WEBSITE_BPS = 3_000;
    uint256 internal constant SKILL_BPS = 500;
    uint256 internal constant NETWORK_BPS = 1_000;

    /// @param amount   UNB paid for one call or one version fetch
    /// @param hasSkill whether the agent chose a skill to find the entry; if not, the
    ///                 contributor keeps the skill share
    function split(uint256 amount, bool hasSkill)
        internal
        pure
        returns (uint256 contributor, uint256 website, uint256 skill, uint256 network)
    {
        website = amount * WEBSITE_BPS / BPS;
        network = amount * NETWORK_BPS / BPS;
        skill = hasSkill ? amount * SKILL_BPS / BPS : 0;
        contributor = amount - website - network - skill;
    }
}
