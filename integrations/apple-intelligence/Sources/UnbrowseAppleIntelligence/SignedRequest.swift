import CryptoKit
import Foundation
import Security

/// Signs requests and verifies node replies using the exact Unbrowse signed-door protocol
/// (`unbrowse_core::signed` and `unbrowse_core::token_key`).
///
/// The token never crosses the wire: every request names its key (`x-unbrowse-key`) and carries
/// an HMAC-SHA256 over method, authority (`host:port`), path+query, body SHA-256, unix time,
/// and a fresh random nonce. Every reply is verified against `x-unbrowse-reply`.
public enum UnbrowseSigner {
    public static let keyHeader = "x-unbrowse-key"
    public static let timeHeader = "x-unbrowse-time"
    public static let nonceHeader = "x-unbrowse-nonce"
    public static let signatureHeader = "x-unbrowse-signature"
    public static let replyHeader = "x-unbrowse-reply"

    public static func hex(_ bytes: some Sequence<UInt8>) -> String {
        bytes.map { String(format: "%02x", $0) }.joined()
    }

    public static func bodyHash(_ body: Data) -> String {
        hex(SHA256.hash(data: body))
    }

    /// Key identifier for `token`: `Keccak256("unbrowse/node-key\n" + token)` in hex.
    public static func tokenKey(_ token: String) -> String {
        Keccak256.hex(Data("unbrowse/node-key\n\(token)".utf8))
    }

    /// Node proof challenge digest (`unbrowse_core::node_proof`):
    /// `Keccak256("unbrowse/node-proof\n" + token + "\n" + port_be_u16 + challenge)`.
    public static func nodeProof(token: String, port: UInt16, challenge: Data) -> String {
        var payload = Data("unbrowse/node-proof\n\(token)\n".utf8)
        var bigEndianPort = port.bigEndian
        withUnsafeBytes(of: &bigEndianPort) { payload.append(contentsOf: $0) }
        payload.append(challenge)
        return Keccak256.hex(payload)
    }

    /// Canonical `host:port` authority and `path[?query]` target signed by `unbrowse/request/v2`.
    public static func address(of url: URL) throws -> (authority: String, target: String) {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: true),
              let host = components.host?.lowercased(),
              !host.isEmpty
        else {
            throw UnbrowseError.invalidURL(url.absoluteString)
        }
        let scheme = (components.scheme ?? "http").lowercased()
        let port = components.port ?? (scheme == "https" ? 443 : 80)
        let path = components.percentEncodedPath.isEmpty ? "/" : components.percentEncodedPath
        let target: String
        if let query = components.percentEncodedQuery, !query.isEmpty {
            target = "\(path)?\(query)"
        } else {
            target = path
        }
        return ("\(host):\(port)", target)
    }

    public static func requestMAC(
        token: String,
        method: String,
        authority: String,
        target: String,
        body: Data,
        time: UInt64,
        nonce: String
    ) -> String {
        let parts = [
            "unbrowse/request/v2",
            method.uppercased(),
            authority.lowercased(),
            target,
            bodyHash(body),
            String(time),
            nonce,
        ]
        return hmac(token: token, parts: parts)
    }

    public static func replyMAC(
        token: String,
        status: Int,
        bodyHash: String,
        nonce: String
    ) -> String {
        hmac(token: token, parts: [
            "unbrowse/reply/v1",
            String(status),
            bodyHash,
            nonce,
        ])
    }

    public static func randomNonce(byteCount: Int = 16) -> String {
        var bytes = [UInt8](repeating: 0, count: byteCount)
        let status = SecRandomCopyBytes(kSecRandomDefault, byteCount, &bytes)
        if status != errSecSuccess {
            for i in 0..<byteCount {
                bytes[i] = UInt8.random(in: 0...255)
            }
        }
        return hex(bytes)
    }

    public static func signedHeaders(
        token: String,
        method: String,
        url: URL,
        body: Data,
        time: UInt64 = UInt64(Date().timeIntervalSince1970),
        nonce: String? = nil
    ) throws -> (headers: [String: String], nonce: String) {
        let (authority, target) = try address(of: url)
        let chosenNonce = nonce ?? randomNonce()
        let signature = requestMAC(
            token: token,
            method: method,
            authority: authority,
            target: target,
            body: body,
            time: time,
            nonce: chosenNonce
        )
        return (
            headers: [
                keyHeader: tokenKey(token),
                timeHeader: String(time),
                nonceHeader: chosenNonce,
                signatureHeader: signature,
            ],
            nonce: chosenNonce
        )
    }

    /// Constant-time comparison of two hex strings (case-insensitive, trimmed).
    public static func sameHex(_ lhs: String, _ rhs: String) -> Bool {
        let a = Array(lhs.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().utf8)
        let b = Array(rhs.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().utf8)
        guard a.count == b.count else { return false }
        var diff: UInt8 = 0
        for i in 0..<a.count {
            diff |= a[i] ^ b[i]
        }
        return diff == 0
    }

    public static func verifyReply(
        token: String,
        status: Int,
        replySignature: String?,
        body: Data,
        nonce: String
    ) -> Bool {
        guard let replySignature, !replySignature.isEmpty else { return false }
        let expected = replyMAC(token: token, status: status, bodyHash: bodyHash(body), nonce: nonce)
        return sameHex(expected, replySignature)
    }

    private static func hmac(token: String, parts: [String]) -> String {
        let key = SymmetricKey(data: Data(token.utf8))
        let message = Data(parts.joined(separator: "\n").utf8)
        let code = HMAC<SHA256>.authenticationCode(for: message, using: key)
        return hex(code)
    }
}
