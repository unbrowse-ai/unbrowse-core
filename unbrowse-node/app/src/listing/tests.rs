use super::*;

/// A node moves a credit only off someone else, and only from a listing the chain orders first (R2.18).
#[test]
fn a_node_contests_only_a_later_listing_of_someone_else() {
    let (me, them) = (Address::repeat_byte(1), Address::repeat_byte(2));
    assert!(contests(them, me, (10, 4), (11, 0)), "an earlier root");
    assert!(contests(them, me, (10, 1), (10, 2)), "one root, an earlier leaf");
    assert!(!contests(them, me, (10, 2), (10, 2)), "the same place");
    assert!(!contests(them, me, (11, 0), (10, 9)), "a later root: this listing is the copy");
    assert!(!contests(me, me, (10, 0), (11, 0)), "its own credit");
    assert!(!contests(Address::ZERO, me, (10, 0), (0, 0)), "no credit yet: its first claim credits it");
}

/// An agent key's grant is judged live at the listing's first claim (R2.14): a credited listing keeps standing when
/// its signer's grant later expires or is revoked; an unclaimed one needs the grant live now; a key the wallet never
/// granted never stands.
#[test]
fn a_grant_is_judged_live_at_the_first_claim_not_at_every_read() {
    let now = 1_000;
    assert!(signer_grant_stands(true, Some((500, false)), now), "credited, since expired");
    assert!(signer_grant_stands(true, Some((0, true)), now), "credited, since revoked");
    assert!(!signer_grant_stands(false, Some((500, false)), now), "unclaimed, expired");
    assert!(!signer_grant_stands(false, Some((0, true)), now), "unclaimed, revoked");
    assert!(signer_grant_stands(false, Some((2_000, false)), now) && signer_grant_stands(false, Some((0, false)), now), "unclaimed, live");
    assert!(!signer_grant_stands(true, None, now) && !signer_grant_stands(false, None, now), "never granted");
}

/// A withdrawal recovers to the key that signed it, and only for the entry, body and time it names.
#[test]
fn a_withdrawal_recovers_to_its_signer_only_for_what_it_names() {
    let key = PrivateKeySigner::random();
    let domain = chain::domain(&chain::Deployment::default());
    let (entry, other) = (FixedBytes::<32>::repeat_byte(1), FixedBytes::<32>::repeat_byte(2));
    let sig = sign_withdrawal(&key, &domain, entry, "sha256:aa", 100).unwrap();
    assert_eq!(withdrawal_signer(&sig, &domain, entry, "sha256:aa", 100), Ok(key.address()));
    for (e, c, at) in [(other, "sha256:aa", 100), (entry, "sha256:bb", 100), (entry, "sha256:aa", 101)] {
        assert_ne!(withdrawal_signer(&sig, &domain, e, c, at).ok(), Some(key.address()), "{e} {c} {at}");
    }
    assert!(withdrawal_signer("0xzz", &domain, entry, "sha256:aa", 100).is_err());
}

fn domain(chain_id: u64, settlement: Address) -> Eip712Domain {
    chain::domain(&chain::Deployment { chain_id, settlement, ..Default::default() })
}

fn listing(version: u64) -> SignedListing {
    SignedListing {
        route_id: "a1b2c3".into(),
        site: "shop.example".into(),
        content_id: format!("sha256:{}", "ab".repeat(32)),
        agent_id: "42".into(),
        version,
        supersedes: None,
        terms: Terms { description: "Search the shop".into(), response: Some(serde_json::json!({ "items": [{ "id": "number" }] })), price: Price::default() },
        sig: String::new(),
    }
}

fn proven_alone(l: SignedListing, d: &Eip712Domain) -> Proven {
    let leaf = l.leaf(d);
    Proven { listing: l, leaf, root: leaf, index: 0, proof: vec![] }
}

/// A verifier checks a route it stakes on through an entry of it whose listing this node read and kept: the newest
/// version's, found again after a restart, and none for a route it read nothing of (the route key names no entry,
/// since every entry is a body's).
#[test]
fn a_kept_listing_names_the_entry_a_staked_route_is_checked_through() {
    let home = store::scratch_home("known-entry");
    let dep = chain::Deployment { chain_id: 31337, settlement: Address::repeat_byte(0x11), ..Default::default() };
    let d = chain::domain(&dep);
    let key = PrivateKeySigner::random();
    let route = chain::route_key("a1b2c3").unwrap();
    assert_eq!(known_entry_on(&dep, route), None, "nothing read yet");
    let mut all = std::collections::BTreeMap::new();
    for (v, body) in [(1u64, "ab"), (2, "cd")] {
        let mut l = listing(v);
        l.content_id = format!("sha256:{}", body.repeat(32));
        let p = proven_alone(l.signed(&key, &d).unwrap(), &d);
        all.insert(format!("{:#x}", p.listing.entry()), p);
    }
    let mut other = listing(1);
    other.route_id = "ffeedd".into();
    other.content_id = format!("sha256:{}", "ef".repeat(32));
    let other = proven_alone(other.signed(&key, &d).unwrap(), &d);
    all.insert(format!("{:#x}", other.listing.entry()), other.clone());
    store::write_json(&known_path(&dep), &unbrowse_files::KNOWN_LISTINGS, &all).unwrap();
    let newest = chain::content_entry_id(&format!("sha256:{}", "cd".repeat(32)));
    assert_eq!(known_entry_on(&dep, route), Some(newest), "the newest version's body");
    assert_ne!(known_entry_on(&dep, route), Some(route));
    assert_eq!(known_entry_on(&dep, chain::route_key("ffeedd").unwrap()), Some(other.listing.entry()));
    assert_eq!(known_entry_on(&dep, chain::route_key("000000").unwrap()), None);
    let _ = std::fs::remove_dir_all(home);
}

/// A signed listing checks against its contributor's key; changing any field it carries, or checking it on another
/// chain or deployment, fails.
#[test]
fn a_listing_with_any_field_changed_fails_its_signature() {
    let key = PrivateKeySigner::random();
    let d = domain(5042002, Address::repeat_byte(0x11));
    let signed = listing(1).signed(&key, &d).unwrap();
    assert_eq!(signed.signer(&d).unwrap(), key.address());
    assert_eq!(proven_alone(signed.clone(), &d).check(&d, key.address()).unwrap(), key.address());
    let changes: Vec<Box<dyn Fn(&mut SignedListing)>> = vec![
        Box::new(|l| l.route_id.push('x')),
        Box::new(|l| l.site = "other.example".into()),
        Box::new(|l| l.content_id = format!("sha256:{}", "cd".repeat(32))),
        Box::new(|l| l.agent_id = "43".into()),
        Box::new(|l| l.version = 2),
        Box::new(|l| l.supersedes = Some("sha256:00".into())),
        Box::new(|l| l.terms.description.push('!')),
        Box::new(|l| l.terms.response = None),
        Box::new(|l| l.terms.price.currency = "UNB".into()),
    ];
    for change in changes {
        let mut l = signed.clone();
        change(&mut l);
        assert_ne!(l.signer(&d).ok(), Some(key.address()));
        let mut p = proven_alone(signed.clone(), &d);
        change(&mut p.listing);
        assert!(p.check(&d, key.address()).is_err());
    }
    assert_ne!(signed.signer(&domain(1, Address::repeat_byte(0x11))).ok(), Some(key.address()), "another chain");
    assert_ne!(signed.signer(&domain(5042002, Address::repeat_byte(0x22))).ok(), Some(key.address()), "another deployment");
    assert!(proven_alone(signed, &d).check(&d, PrivateKeySigner::random().address()).is_err(), "someone else's identity");
}

/// A listing spreads with the root its node posted and its proof from the leaf list kept with it; the proof holds
/// for each listing under the root and for no listing outside it.
#[test]
fn a_listing_is_proven_under_the_root_its_node_posted() {
    let key = PrivateKeySigner::random();
    let d = domain(31337, Address::repeat_byte(0x11));
    let mut book = Book::default();
    for (i, r) in ["r1", "r2", "r3"].into_iter().enumerate() {
        let mut l = listing(1);
        l.route_id = r.into();
        l.content_id = format!("sha256:{:064x}", i);
        let l = l.signed(&key, &d).unwrap();
        let leaf = l.leaf(&d);
        book.listings.push(Kept { listing: l, leaf, root: None });
    }
    let leaves: Vec<_> = book.listings.iter().map(|k| k.leaf).collect();
    let (root, _) = positional(&leaves);
    book.listings.iter_mut().for_each(|k| k.root = Some(root));
    book.roots.push(Posted { root, leaves, block: 9, tx: "0x".into() });
    let current = book.current();
    assert_eq!(current.len(), 3);
    for p in &current {
        assert_eq!(p.root, root);
        p.check(&d, key.address()).unwrap();
    }
    // Moved under another root, or with another listing's proof, it fails.
    let mut wrong = current[0].clone();
    wrong.proof = current[1].proof.clone();
    assert!(wrong.check(&d, key.address()).is_err());
    let mut other_root = current[0].clone();
    other_root.root = FixedBytes::repeat_byte(7);
    assert!(other_root.check(&d, key.address()).is_err());
    // Signed but not yet under a posted root: not served.
    let mut l = listing(1);
    l.route_id = "r4".into();
    let l = l.signed(&key, &d).unwrap();
    let leaf = l.leaf(&d);
    book.listings.push(Kept { listing: l, leaf, root: None });
    assert_eq!(book.current().len(), 3);
}

/// Positional roots climb as `Listings.rootOf` does: each pair left then right, a level's odd node with zero, a
/// leaf's index its path; a proof at another index, past its depth, or for another leaf fails.
#[test]
fn a_positional_proof_climbs_to_its_root_from_its_place() {
    let leaves: Vec<FixedBytes<32>> = (0..5u8).map(FixedBytes::repeat_byte).collect();
    let (root, proofs) = positional(&leaves);
    let pair = |a: FixedBytes<32>, b: FixedBytes<32>| keccak256([a.as_slice(), b.as_slice()].concat());
    let l1 = [pair(leaves[0], leaves[1]), pair(leaves[2], leaves[3]), pair(leaves[4], FixedBytes::ZERO)];
    let l2 = [pair(l1[0], l1[1]), pair(l1[2], FixedBytes::ZERO)];
    assert_eq!(root, pair(l2[0], l2[1]), "built by hand");
    for (i, p) in proofs.iter().enumerate() {
        assert!(climbs(root, leaves[i], i as u64, p), "leaf {i}");
        assert!(!climbs(root, leaves[i], (i as u64 + 1) % 5, p), "leaf {i} at another place");
    }
    assert!(!climbs(root, leaves[0], 8, &proofs[0]), "an index past the proof's depth");
    assert!(!climbs(root, FixedBytes::repeat_byte(9), 0, &proofs[0]), "another leaf");
    let (one, none) = positional(&leaves[..1]);
    assert_eq!((one, none[0].len()), (leaves[0], 0), "one leaf is its own root");
}

/// A new body for a route of the node's own is a new version that records the one it supersedes; the same body
/// again is no new listing.
#[test]
fn a_changed_body_is_a_new_version_superseding_the_last() {
    let mut book = Book::default();
    assert_eq!(book.next_version("r1", "sha256:aa"), Some((1, None)));
    let mut l = listing(1);
    l.route_id = "r1".into();
    l.content_id = "sha256:aa".into();
    book.listings.push(Kept { listing: l.clone(), leaf: FixedBytes::ZERO, root: None });
    assert_eq!(book.next_version("r1", "sha256:aa"), None);
    assert_eq!(book.next_version("r1", "sha256:bb"), Some((2, Some("sha256:aa".into()))));
    l.version = 2;
    l.content_id = "sha256:bb".into();
    book.listings.push(Kept { listing: l, leaf: FixedBytes::ZERO, root: None });
    assert_eq!(book.latest("r1").unwrap().listing.content_id, "sha256:bb");
    assert_eq!(book.next_version("r2", "sha256:aa"), Some((1, None)), "versions are per route");
}

#[test]
fn a_large_response_shape_is_cut_to_fit_the_terms() {
    let small = serde_json::json!({ "a": { "b": "string" } });
    assert_eq!(bounded_shape(Some(small.clone())), Some(small));
    let wide: serde_json::Map<String, Value> = (0..400).map(|i| (format!("field_{i}"), serde_json::json!({ "x": "string", "y": "number" }))).collect();
    let deep = serde_json::json!({ "data": Value::Object(wide) });
    let cut = bounded_shape(Some(deep)).unwrap();
    assert!(recipe::canonical_json(&cut).len() <= MAX_SHAPE_BYTES);
    assert_eq!(cut, serde_json::json!({ "data": "object" }));
}
