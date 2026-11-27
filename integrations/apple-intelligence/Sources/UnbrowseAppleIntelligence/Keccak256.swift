import Foundation

/// Pure-Swift Keccak-256 (original Ethereum/SHA-3 padding 0x01, matching `sha3::Keccak256`
/// used by `unbrowse_core::token_key` and `unbrowse_core::node_proof`).
/// Zero external dependencies so the package builds offline on every Mac.
public enum Keccak256 {
    private static let roundConstants: [UInt64] = [
        0x0000_0000_0000_0001, 0x0000_0000_0000_8082, 0x8000_0000_0000_808A, 0x8000_0000_8000_8000,
        0x0000_0000_0000_808B, 0x0000_0000_8000_0001, 0x8000_0000_8000_8081, 0x8000_0000_0000_8009,
        0x0000_0000_0000_008A, 0x0000_0000_0000_0088, 0x0000_0000_8000_8009, 0x0000_0000_8000_000A,
        0x0000_0000_8000_808B, 0x8000_0000_0000_008B, 0x8000_0000_0000_8089, 0x8000_0000_0000_8003,
        0x8000_0000_0000_8002, 0x8000_0000_0000_0080, 0x0000_0000_0000_800A, 0x8000_0000_8000_000A,
        0x8000_0000_8000_8081, 0x8000_0000_0000_8080, 0x0000_0000_8000_0001, 0x8000_0000_8000_8008,
    ]

    private static let rotationOffsets: [UInt64] = [
        0, 1, 62, 28, 27,
        36, 44, 6, 55, 20,
        3, 10, 43, 25, 39,
        41, 45, 15, 21, 8,
        18, 2, 61, 56, 14,
    ]

    private static let piLanes: [Int] = [
        0, 10, 20, 5, 15,
        16, 1, 11, 21, 6,
        7, 17, 2, 12, 22,
        23, 8, 18, 3, 13,
        14, 24, 9, 19, 4,
    ]

    public static func hash(_ data: Data) -> Data {
        var state = [UInt64](repeating: 0, count: 25)
        let rate = 136 // (1600 - 2*256) / 8

        var padded = [UInt8](data)
        padded.append(0x01)
        let rem = padded.count % rate
        if rem != 0 {
            padded.append(contentsOf: repeatElement(UInt8(0), count: rate - rem))
        }
        padded[padded.count - 1] |= 0x80

        var offset = 0
        while offset < padded.count {
            for i in 0..<(rate / 8) {
                let base = offset + i * 8
                var lane: UInt64 = 0
                for b in 0..<8 {
                    lane |= UInt64(padded[base + b]) << UInt64(b * 8)
                }
                state[i] ^= lane
            }
            permute(&state)
            offset += rate
        }

        var output = Data(count: 32)
        for i in 0..<4 {
            let lane = state[i]
            for b in 0..<8 {
                output[i * 8 + b] = UInt8((lane >> UInt64(b * 8)) & 0xFF)
            }
        }
        return output
    }

    public static func hex(_ data: Data) -> String {
        hash(data).map { String(format: "%02x", $0) }.joined()
    }

    @inline(__always)
    private static func rotl(_ x: UInt64, _ n: UInt64) -> UInt64 {
        n == 0 ? x : (x << n) | (x >> (64 - n))
    }

    private static func permute(_ state: inout [UInt64]) {
        var c = [UInt64](repeating: 0, count: 5)
        var d = [UInt64](repeating: 0, count: 5)
        var b = [UInt64](repeating: 0, count: 25)

        for rc in roundConstants {
            // Theta
            for x in 0..<5 {
                c[x] = state[x] ^ state[x + 5] ^ state[x + 10] ^ state[x + 15] ^ state[x + 20]
            }
            for x in 0..<5 {
                d[x] = c[(x + 4) % 5] ^ rotl(c[(x + 1) % 5], 1)
            }
            for i in 0..<25 {
                state[i] ^= d[i % 5]
            }

            // Rho + Pi
            for i in 0..<25 {
                b[piLanes[i]] = rotl(state[i], rotationOffsets[i])
            }

            // Chi
            for y in stride(from: 0, to: 25, by: 5) {
                let b0 = b[y], b1 = b[y + 1], b2 = b[y + 2], b3 = b[y + 3], b4 = b[y + 4]
                state[y + 0] = b0 ^ ((~b1) & b2)
                state[y + 1] = b1 ^ ((~b2) & b3)
                state[y + 2] = b2 ^ ((~b3) & b4)
                state[y + 3] = b3 ^ ((~b4) & b0)
                state[y + 4] = b4 ^ ((~b0) & b1)
            }

            // Iota
            state[0] ^= rc
        }
    }
}
