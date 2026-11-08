#!/usr/bin/env python3
"""Signs a small DNSSEC test zone and writes it as a Solidity fixture for Settlement's domain-proof tests.

The zone is real DNSSEC: RSA/SHA-256 keys (algorithm 8), DS digests of SHA-256 (digest 2), and RRSIGs in the wire forms
of RFC 4034, signed in the canonical order of RFC 4034 section 6. Only its root is its own: a test root, whose KSK's DS
record is the trust anchor the tests deploy `FixedDNSSEC` with. Under it sit the zone `example.` and, in it, the
`_unbrowse` TXT records the tests prove. Nothing here is faked: ENS's verifier checks every signature.

Run from unbrowse-settlement:  python3 -I script/dnssec/test-zone.py > test/lean/fixtures/TestZone.sol

The keys come from a fixed seed, so the same run gives the same fixture. They sign nothing but this test zone.
"""
import hashlib
import random
import struct

RNG = random.Random(0x5EED_D5EC)

# The test clock: Settlement's tests run at T (setUp warps there), and every signature is valid around it.
T = 1_790_000_000
DAY = 86_400


def is_probable_prime(n: int) -> bool:
    if n < 2:
        return False
    for p in (2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37):
        if n % p == 0:
            return n == p
    d, r = n - 1, 0
    while d % 2 == 0:
        d //= 2
        r += 1
    for _ in range(40):
        a = RNG.randrange(2, n - 1)
        x = pow(a, d, n)
        if x in (1, n - 1):
            continue
        for _ in range(r - 1):
            x = pow(x, 2, n)
            if x == n - 1:
                break
        else:
            return False
    return True


def prime(bits):
    while True:
        c = RNG.getrandbits(bits) | (1 << (bits - 1)) | (1 << (bits - 2)) | 1
        if is_probable_prime(c):
            return c


class Key:
    """An RSA key of 2048 bits with e = 65537, and the DNSKEY RDATA that publishes it."""

    def __init__(self, flags):
        e = 65537
        while True:
            p, q = prime(1024), prime(1024)
            phi = (p - 1) * (q - 1)
            if p != q and phi % e != 0:
                break
        self.n, self.e, self.d = p * q, e, pow(e, -1, phi)
        self.flags = flags
        exp = self.e.to_bytes((self.e.bit_length() + 7) // 8, "big")
        mod = self.n.to_bytes(256, "big")
        # RFC 3110: exponent length, exponent, modulus.
        self.rdata = struct.pack(">HBB", flags, 3, 8) + bytes([len(exp)]) + exp + mod

    def tag(self):
        # RFC 4034 appendix B.
        acc = 0
        for i, b in enumerate(self.rdata):
            acc += b if i & 1 else b << 8
        acc += (acc >> 16) & 0xFFFF
        return acc & 0xFFFF

    def sign(self, data):
        # EMSA-PKCS1-v1_5 with SHA-256 (RFC 8017 section 9.2).
        info = bytes.fromhex("3031300d060960864801650304020105000420") + hashlib.sha256(data).digest()
        em = b"\x00\x01" + b"\xff" * (256 - len(info) - 3) + b"\x00" + info
        return pow(int.from_bytes(em, "big"), self.d, self.n).to_bytes(256, "big")


def name(n):
    """A name in canonical wire form: lower case, each label after its length, ending in the root's empty label."""
    out = b""
    for label in [l for l in n.lower().split(".") if l]:
        out += bytes([len(label)]) + label.encode()
    return out + b"\x00"


def labels(n):
    return len([l for l in n.split(".") if l])


def rr(owner, rtype, ttl, rdata):
    return name(owner) + struct.pack(">HHIH", rtype, 1, ttl, len(rdata)) + rdata


DS, DNSKEY, TXT = 43, 48, 16


def ds_rdata(owner, key):
    return struct.pack(">HBB", key.tag(), 8, 2) + hashlib.sha256(name(owner) + key.rdata).digest()


def txt_rdata(*strings):
    return b"".join(bytes([len(s)]) + s.encode() for s in strings)


def signed(owner, rtype, ttl, rdatas, signer, key, inception, expiration):
    """One RRSetWithSignature as ENS's verifier takes it: the RRSIG RDATA without its signature, the records in
    canonical order, and the signature over the two."""
    header = struct.pack(">HBBIIIH", rtype, 8, labels(owner), ttl, expiration, inception, key.tag()) + name(signer)
    records = b"".join(rr(owner, rtype, ttl, r) for r in sorted(rdatas))
    data = header + records
    return data, key.sign(data)


root_ksk, root_zsk = Key(257), Key(256)
ex_ksk, ex_zsk = Key(257), Key(256)

INCEPTION = T - 10 * DAY
EXPIRATION = T + 400 * DAY

anchors = rr(".", DS, 3600, ds_rdata(".", root_ksk))
chain = [
    signed(".", DNSKEY, 3600, [root_ksk.rdata, root_zsk.rdata], ".", root_ksk, INCEPTION, EXPIRATION),
    signed("example.", DS, 3600, [ds_rdata("example.", ex_ksk)], ".", root_zsk, INCEPTION, EXPIRATION),
    signed("example.", DNSKEY, 3600, [ex_ksk.rdata, ex_zsk.rdata], "example.", ex_ksk, INCEPTION, EXPIRATION),
]

SITE = "5173000000000000000000000000000000005173"
SITE2 = "5173000000000000000000000000000000000002"
MIXED = "5173AbCdEf00000000000000000000000000aBcD"


def txt(owner, *records, inception=INCEPTION):
    return signed(owner, TXT, 300, [txt_rdata(*r) for r in records], "example.", ex_zsk, inception, EXPIRATION)


records = {
    # The site's record: one string, naming its wallet.
    "shop": txt("_unbrowse.shop.example.", ["wallet=0x" + SITE]),
    # The same name, signed five days later, naming another wallet: the domain has moved on.
    "shopLater": txt("_unbrowse.shop.example.", ["wallet=0x" + SITE2], inception=INCEPTION + 5 * DAY),
    # The same name, signed five days earlier, naming another wallet: an old record replayed.
    "shopEarlier": txt("_unbrowse.shop.example.", ["wallet=0x" + SITE2], inception=INCEPTION - 5 * DAY),
    # A record whose wallet sits among other strings, written in mixed case.
    "shopAmongOthers": txt("_unbrowse.shop.example.", ["v=1", "wallet=0x" + MIXED, "note"]),
    # Two records naming two wallets.
    "shopTwoWallets": txt("_unbrowse.shop.example.", ["wallet=0x" + SITE], ["wallet=0x" + SITE2]),
    # A record that names no wallet.
    "shopNoWallet": txt("_unbrowse.shop.example.", ["wallet=" + SITE]),
    # A wallet that isn't hex.
    "shopNotHex": txt("_unbrowse.shop.example.", ["wallet=0x" + SITE[:-1] + "g"]),
    # Another domain's record.
    "news": txt("_unbrowse.news.example.", ["wallet=0x" + SITE]),
    # The domain's own name, not its `_unbrowse` name.
    "shopApex": txt("shop.example.", ["wallet=0x" + SITE]),
    # A host under the site, with its own record.
    "wwwShop": txt("_unbrowse.www.shop.example.", ["wallet=0x" + SITE2]),
}


def hexs(b):
    return 'hex"' + b.hex() + '"'


out = []
out.append("// SPDX-License-Identifier: Apache-2.0")
out.append("// Generated by script/dnssec/test-zone.py; do not edit. Regenerate with:")
out.append("//   python3 -I script/dnssec/test-zone.py > test/lean/fixtures/TestZone.sol")
out.append("pragma solidity 0.8.28;")
out.append("")
out.append('import {DNSSEC} from "@ensdomains/dnssec-oracle/DNSSEC.sol";')
out.append("")
out.append("/// @notice A DNSSEC test zone signed with RSA/SHA-256 under a test root: `anchors` is that root's DS record, and each")
out.append("///         record function returns the whole proof, root DNSKEY set to TXT set, ready for `claimEscrow`.")
out.append("library TestZone {")
out.append(f"    /// The time every signature is valid around: valid from {INCEPTION - 5 * DAY} at the earliest, to {EXPIRATION}.")
out.append(f"    uint256 internal constant T = {T};")
out.append(f"    uint32 internal constant INCEPTION = {INCEPTION};")
out.append(f"    uint32 internal constant EXPIRATION = {EXPIRATION};")
out.append(f"    address internal constant SITE = address(uint160(0x00{SITE}));")
out.append(f"    address internal constant SITE2 = address(uint160(0x00{SITE2}));")
out.append(f"    address internal constant MIXED = address(uint160(0x00{MIXED.lower()}));")
out.append("")
out.append("    function anchors() internal pure returns (bytes memory) {")
out.append(f"        return {hexs(anchors)};")
out.append("    }")
out.append("")
out.append("    /// The root's DNSKEY set, `example.`'s DS set and `example.`'s DNSKEY set: the chain down to the zone.")
out.append("    function zone() internal pure returns (DNSSEC.RRSetWithSignature[] memory c) {")
out.append(f"        c = new DNSSEC.RRSetWithSignature[]({len(chain)});")
for i, (data, sig) in enumerate(chain):
    out.append(f"        c[{i}] = DNSSEC.RRSetWithSignature({hexs(data)}, {hexs(sig)});")
out.append("    }")
out.append("")
out.append("    function _with(bytes memory data, bytes memory sig) private pure returns (bytes memory) {")
out.append("        DNSSEC.RRSetWithSignature[] memory z = zone();")
out.append("        DNSSEC.RRSetWithSignature[] memory c = new DNSSEC.RRSetWithSignature[](z.length + 1);")
out.append("        for (uint256 i; i < z.length; ++i) {")
out.append("            c[i] = z[i];")
out.append("        }")
out.append("        c[z.length] = DNSSEC.RRSetWithSignature(data, sig);")
out.append("        return abi.encode(c);")
out.append("    }")
for k, (data, sig) in records.items():
    out.append("")
    out.append(f"    function {k}() internal pure returns (bytes memory) {{")
    out.append(f"        return _with({hexs(data)}, {hexs(sig)});")
    out.append("    }")
out.append("}")
print("\n".join(out))
