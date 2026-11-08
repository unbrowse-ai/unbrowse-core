// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {QuintReplay} from "../utils/QuintReplay.sol";

/// Traces of the Quint spec of the money lifecycle (`spec/settlement.qnt`, module `replayable`), replayed against the
/// contracts: after every step the chain holds exactly what the model says, and the model's invariants hold on the
/// contracts' own state. Each trace is named for the path it reaches (a reachability witness's counterexample, or a
/// random run); `spec/traces.sh` makes them again. A failure here is the model and the contracts parting ways.
contract QuintTracesTest is QuintReplay {
    string constant DIR = "test/lean/fixtures/quint/";

    function test_aCashOutPaysWhatVested() public {
        _replay(string.concat(DIR, "cash_out_pays.json"));
    }

    function test_aDelistedEntrysSignedLineIsStillPaid() public {
        _replay(string.concat(DIR, "delisted_entry_paid.json"));
    }

    function test_aWithdrawalAfterAClaimPaysWhatIsLeft() public {
        _replay(string.concat(DIR, "withdraw_after_claim.json"));
    }

    function test_aClaimShowsTheListingItPays() public {
        _replay(string.concat(DIR, "claim_shows_listing.json"));
    }

    function test_aPassDelistsAgainAnEntryAClaimBroughtBack() public {
        _replay(string.concat(DIR, "pass_delists_again.json"));
    }

    function test_theWalletDelistsWhatOnlyItCan() public {
        _replay(string.concat(DIR, "wallet_delists.json"));
    }

    function test_fourLinesPaidSplitAsTheModelSplitsThem() public {
        _replay(string.concat(DIR, "four_lines_paid.json"));
    }

    function test_aRelistTheChainTakesPutsTheEntryBack() public {
        _replay(string.concat(DIR, "relist_on_chain.json"));
    }

    function test_aRandomRunMatchesTheModel() public {
        _replay(string.concat(DIR, "random_1.json"));
    }

    function test_anotherRandomRunMatchesTheModel() public {
        _replay(string.concat(DIR, "random_2.json"));
    }
}
