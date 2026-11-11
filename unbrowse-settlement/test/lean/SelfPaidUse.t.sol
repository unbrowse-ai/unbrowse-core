// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";

/// R6.38, spec §93: a route's paid use is what other identities paid for it. A line its own contributor (or a key the
/// chain links to it) paid moves money between one party's pockets: it adds no paid use, so it neither fades the early
/// weight of the route's other builders nor buys its payer stake weighed early.
contract SelfPaidUseTest is BountiesBase {
    function test_a_self_paid_line_adds_no_paid_use_and_stakes_at_par() public {
        (, uint256 paidBefore,) = st.weightOf(ROUTE_A, builder);
        (uint256 weightBefore,,) = st.weightOf(ROUTE_A, builder);
        (uint256 stakeBefore,,) = st.stakeOf(ROUTE_A, builder);
        _pay(builder, _agentOf[builder], ENTRY_A); // the builder pays its own entry
        (uint256 weightAfter, uint256 paidAfter,) = st.weightOf(ROUTE_A, builder);
        (uint256 stakeAfter,,) = st.stakeOf(ROUTE_A, builder);
        assertEq(paidAfter, paidBefore, "a self-paid line adds no paid use");
        assertGt(stakeAfter, stakeBefore, "its withheld half is still staked");
        assertEq(weightAfter - weightBefore, stakeAfter - stakeBefore, "and weighs its UNB, never early");
    }

    function test_a_line_another_identity_paid_adds_paid_use() public {
        (, uint256 paidBefore,) = st.weightOf(ROUTE_A, builder);
        _pay(stranger, STRANGER_AGENT, ENTRY_A);
        (, uint256 paidAfter,) = st.weightOf(ROUTE_A, builder);
        assertEq(paidAfter - paidBefore, _price(), "another identity's paid line is the route's paid use");
    }
}
