import Darwin
import Foundation
#if canImport(FoundationModels)
import FoundationModels
#endif
import UnbrowseAppleIntelligence

// MARK: - Lightweight test harness (runs on Command Line Tools and Xcode alike)

struct AssertionFailure: Error, CustomStringConvertible {
    let message: String
    var description: String { message }
}

func assertEqual<T: Equatable>(_ actual: T, _ expected: T, _ label: String = "", file: String = #fileID, line: Int = #line) throws {
    if actual != expected {
        throw AssertionFailure(message: "\(file):\(line) \(label) expected \(expected), got \(actual)")
    }
}

func assertTrue(_ condition: Bool, _ label: String = "", file: String = #fileID, line: Int = #line) throws {
    if !condition {
        throw AssertionFailure(message: "\(file):\(line) \(label) expected true")
    }
}

// MARK: - Fake signed Unbrowse node (loopback HTTP, verifies unbrowse/request/v2 & signs unbrowse/reply/v1)

final class FakeSignedNode: @unchecked Sendable {
    let port: UInt16
    let token: String
    private let listenFD: Int32
    private var running = true
    private let lock = NSLock()
    private(set) var seenRequests: [(method: String, target: String, body: String, hadAuthHeader: Bool)] = []
    var respondWithRedirect = false
    var tamperReplySignature = false
    var stillWorkingRemaining = 0
    var ownerSettings: [String: Any] = ["paused": false, "share_routes": "used", "max_fetch_usdc": 0.05]

    init(token: String) throws {
        self.token = token
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else { throw UnbrowseError.nodeUnreachable("socket() failed") }
        var yes: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))

        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = 0
        addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))

        let bound = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                bind(fd, sa, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard bound == 0 else {
            close(fd)
            throw UnbrowseError.nodeUnreachable("bind() failed")
        }

        var assigned = sockaddr_in()
        var len = socklen_t(MemoryLayout<sockaddr_in>.size)
        _ = withUnsafeMutablePointer(to: &assigned) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                getsockname(fd, sa, &len)
            }
        }
        self.port = UInt16(bigEndian: assigned.sin_port)
        guard listen(fd, 16) == 0 else {
            close(fd)
            throw UnbrowseError.nodeUnreachable("listen() failed")
        }
        self.listenFD = fd

        Thread.detachNewThread { [weak self] in
            self?.serveLoop()
        }
    }

    var baseURL: URL { URL(string: "http://127.0.0.1:\(port)")! }

    func stop() {
        lock.lock()
        running = false
        lock.unlock()
        shutdown(listenFD, SHUT_RDWR)
        close(listenFD)
    }

    private func serveLoop() {
        while true {
            lock.lock()
            let active = running
            lock.unlock()
            if !active { break }

            let clientFD = accept(listenFD, nil, nil)
            if clientFD < 0 { continue }
            handle(clientFD: clientFD)
            close(clientFD)
        }
    }

    private func handle(clientFD: Int32) {
        var raw = Data()
        var buf = [UInt8](repeating: 0, count: 8192)
        var headerEnd: Range<Data.Index>?
        var contentLength = 0

        while true {
            let n = recv(clientFD, &buf, buf.count, 0)
            if n <= 0 { break }
            raw.append(buf, count: n)
            if headerEnd == nil, let range = raw.range(of: Data("\r\n\r\n".utf8)) {
                headerEnd = range
                let headText = String(data: raw[..<range.lowerBound], encoding: .utf8) ?? ""
                for line in headText.split(separator: "\r\n") {
                    if line.lowercased().hasPrefix("content-length:"),
                       let val = Int(line.split(separator: ":", maxSplits: 1)[1].trimmingCharacters(in: .whitespaces))
                    {
                        contentLength = val
                    }
                }
            }
            if let end = headerEnd, raw.count - end.upperBound >= contentLength {
                break
            }
        }

        guard let end = headerEnd else { return }
        let headText = String(data: raw[..<end.lowerBound], encoding: .utf8) ?? ""
        let bodyData = raw[end.upperBound..<min(raw.count, end.upperBound + contentLength)]
        let lines = headText.components(separatedBy: "\r\n")
        guard let requestLine = lines.first else { return }
        let parts = requestLine.split(separator: " ")
        guard parts.count >= 2 else { return }
        let method = String(parts[0])
        let target = String(parts[1])

        var headers: [String: String] = [:]
        for line in lines.dropFirst() {
            if let idx = line.firstIndex(of: ":") {
                let k = line[..<idx].trimmingCharacters(in: .whitespaces).lowercased()
                let v = line[line.index(after: idx)...].trimmingCharacters(in: .whitespaces)
                headers[k] = v
            }
        }

        let bodyText = String(data: bodyData, encoding: .utf8) ?? ""
        lock.lock()
        seenRequests.append((method, target, bodyText, headers["authorization"] != nil))
        let sendRedirect = respondWithRedirect
        let tamper = tamperReplySignature
        lock.unlock()

        if sendRedirect {
            let resp = "HTTP/1.1 302 Found\r\nLocation: http://example.invalid/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            _ = resp.withCString { send(clientFD, $0, strlen($0), 0) }
            return
        }

        let key = headers[UnbrowseSigner.keyHeader] ?? ""
        let timeStr = headers[UnbrowseSigner.timeHeader] ?? ""
        let nonce = headers[UnbrowseSigner.nonceHeader] ?? ""
        let sig = headers[UnbrowseSigner.signatureHeader] ?? ""

        let expectedKey = UnbrowseSigner.tokenKey(token)
        let timeVal = UInt64(timeStr) ?? 0
        let expectedSig = UnbrowseSigner.requestMAC(
            token: token,
            method: method,
            authority: "127.0.0.1:\(port)",
            target: target,
            body: Data(bodyData),
            time: timeVal,
            nonce: nonce
        )

        let status: Int
        let respBody: Data
        if key != expectedKey || !UnbrowseSigner.sameHex(sig, expectedSig) {
            status = 401
            respBody = Data(#"{"error":"invalid signature"}"#.utf8)
        } else if method == "GET", target == "/v1/whoami" {
            status = 200
            respBody = Data(#"{"agent":"first","node":"127.0.0.1","browser":"present"}"#.utf8)
        } else if method == "GET", target.hasPrefix("/v1/routes") && !target.contains("/inspect") {
            status = 200
            if target.contains("q=") {
                respBody = Data(#"{"routes":[{"id":"rt_hn_1","site":"news.ycombinator.com","what":"Search HN stories","method":"GET","path":"/api/v1/search","write":false,"remote":false}]}"#.utf8)
            } else {
                respBody = Data(#"{"routes":[{"id":"rt_hn_1","site":"news.ycombinator.com","what":"Search HN stories","method":"GET","path":"/api/v1/search","write":false,"remote":false},{"id":"rt_write_1","site":"example.com","what":"Post item","method":"POST","path":"/api/post","write":true,"remote":false}]}"#.utf8)
            }
        } else if method == "GET", target == "/v1/routes/rt_hn_1/inspect" {
            status = 200
            respBody = Data(#"{"id":"rt_hn_1","inputs":[{"name":"q","kind":"text"}]}"#.utf8)
        } else if method == "GET", target == "/v1/routes/rt_write_1/inspect" {
            status = 200
            respBody = Data(#"{"route":{"id":"rt_write_1","method":"POST"}}"#.utf8)
        } else if method == "POST", target == "/v1/do" {
            status = 200
            lock.lock()
            let deferNow = stillWorkingRemaining > 0
            if deferNow { stillWorkingRemaining -= 1 }
            lock.unlock()
            if deferNow {
                respBody = Data(#"{"how":"working","outcome":"still_working","ask":"ask_0123456789abcdef","phase":"learning"}"#.utf8)
            } else if bodyText.contains("ask_0123456789abcdef") {
                respBody = Data(#"{"how":"learned","route_id":"rt_hn_1","result":{"ok":true,"data":{"hits":[{"title":"Collected After Still Working","points":999}]}}}"#.utf8)
            } else {
                respBody = Data(#"{"ok":true,"route_id":"rt_hn_1","data":{"hits":[{"title":"Swift 6 on macOS","points":312}]}}"#.utf8)
            }
        } else if method == "POST", target == "/v1/routes/rt_hn_1/call" {
            status = 200
            respBody = Data(#"{"ok":true,"data":{"hits":[{"title":"Apple Intelligence local tools","points":420}]}}"#.utf8)
        } else if method == "GET", target.hasPrefix("/v1/open") {
            status = 200
            respBody = Data(#"{"site":"news.ycombinator.com","routes":1}"#.utf8)
        } else if method == "GET", target == "/v1/logins" {
            status = 200
            respBody = Data(#"{"logins":[{"ref":"vault:login:example.com:main"}]}"#.utf8)
        } else if method == "POST", target == "/owner/settings" {
            status = 200
            lock.lock()
            let snapshot = ownerSettings
            lock.unlock()
            respBody = (try? JSONSerialization.data(withJSONObject: snapshot)) ?? Data("{}".utf8)
        } else if method == "POST", target == "/owner/save_settings" {
            if let parsed = try? JSONSerialization.jsonObject(with: Data(bodyData)) as? [String: Any],
               let next = parsed["settings"] as? [String: Any]
            {
                lock.lock()
                ownerSettings = next
                lock.unlock()
            }
            status = 200
            respBody = Data(#"{"ok":true}"#.utf8)
        } else {
            status = 404
            respBody = Data(#"{"error":"not found"}"#.utf8)
        }

        var replySig = UnbrowseSigner.replyMAC(
            token: token,
            status: status,
            bodyHash: UnbrowseSigner.bodyHash(respBody),
            nonce: nonce
        )
        if tamper {
            replySig = String(repeating: "0", count: 64)
        }

        let head = "HTTP/1.1 \(status) OK\r\nContent-Type: application/json\r\n\(UnbrowseSigner.replyHeader): \(replySig)\r\nContent-Length: \(respBody.count)\r\nConnection: close\r\n\r\n"
        var full = Data(head.utf8)
        full.append(respBody)
        _ = full.withUnsafeBytes { rawBuf in
            send(clientFD, rawBuf.baseAddress, full.count, 0)
        }
    }
}

// MARK: - Test suite

@main
struct SelfTestRunner {
    static func main() async {
        let cases: [(String, () async throws -> Void)] = [
            ("keccak256_token_key_matches_rust_vector", testTokenKeyMatchesRustVector),
            ("request_and_reply_mac_vectors_match_rust", testRequestAndReplyVectorsMatchRust),
            ("signed_headers_never_leak_raw_token", testSignedHeadersNeverLeakRawToken),
            ("reply_verification_rejects_tampering", testReplyVerificationRejectsTampering),
            ("generated_tool_registry_matches_node_primitives", testGeneratedToolRegistry),
            ("compactor_omits_binary_images_and_fits_on_device_budget", testCompaction),
            ("client_signs_resolves_grant_and_never_sends_bearer", testClientSignsAndResolvesGrant),
            ("client_collects_still_working_ask_to_completion", testClientCollectsStillWorkingAsk),
            ("app_intents_resolves_unfetched_network_route_ids", testAppIntentsResolvesUnfetchedNetworkRoute),
            ("cli_response_status_detects_ok_false_and_non_null_error", testResponseFailureDetection),
            ("shortcut_installer_generates_valid_binary_workflow_plist", testShortcutWorkflowPlist),
            ("spotlight_biometric_and_owner_client_native_mac_features", testNativeMacCapabilities),
            ("client_refuses_tampered_replies_and_redirects", testClientRefusesTamperedRepliesAndRedirects),
            ("foundation_models_tools_work_end_to_end", testFoundationModelsTools),
            ("live_apple_intelligence_calls_unbrowse_tool_when_available", testLiveAppleIntelligenceIfAvailable),
        ]

        var passed = 0
        var failed = 0
        for (name, body) in cases {
            do {
                try await body()
                print("PASS  \(name)")
                passed += 1
            } catch {
                if let errData = "FAIL  \(name): \(error)\n".data(using: .utf8) {
                    FileHandle.standardError.write(errData)
                }
                failed += 1
            }
        }
        print("\nUnbrowseAppleIntelligence tests: \(passed) passed, \(failed) failed")
        if failed > 0 { exit(1) }
    }

    private static let vecToken = "unb_000000000000000000000000000000000000000000000000"
    private static let vecNonce = "00112233445566778899aabbccddeeff"
    private static let requestVector = "cdcc36e12c9a4077bb5da315826c623c3c3ca50927b0c6bc4b795ba45c03b767"
    private static let replyVector = "e10b3b799411ad8e80d1811eabe612c092eabc800287749a5f2afbb03b3cb35d"

    static func testTokenKeyMatchesRustVector() async throws {
        try assertEqual(
            UnbrowseSigner.tokenKey("tok"),
            "0d7754b49bec69cd9f8059ca68ae6ccbe9c94d48193c7563570389509a9a4dd6",
            "tokenKey(tok)"
        )
    }

    static func testRequestAndReplyVectorsMatchRust() async throws {
        try assertEqual(
            UnbrowseSigner.bodyHash(Data()),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "empty bodyHash"
        )
        let reqSig = UnbrowseSigner.requestMAC(
            token: vecToken,
            method: "post",
            authority: "127.0.0.1:7788",
            target: "/v1/do?x=1",
            body: Data(#"{"goal":"g"}"#.utf8),
            time: 1_700_000_000,
            nonce: vecNonce
        )
        try assertEqual(reqSig, requestVector, "REQUEST_VECTOR")

        let replySig = UnbrowseSigner.replyMAC(
            token: vecToken,
            status: 200,
            bodyHash: UnbrowseSigner.bodyHash(Data("{}".utf8)),
            nonce: vecNonce
        )
        try assertEqual(replySig, replyVector, "REPLY_VECTOR")
    }

    static func testSignedHeadersNeverLeakRawToken() async throws {
        let url = URL(string: "http://127.0.0.1:7788/v1/do?x=1")!
        let (headers, nonce) = try UnbrowseSigner.signedHeaders(
            token: vecToken,
            method: "POST",
            url: url,
            body: Data(#"{"goal":"g"}"#.utf8),
            time: 1_700_000_000,
            nonce: vecNonce
        )
        try assertEqual(nonce, vecNonce)
        try assertEqual(headers[UnbrowseSigner.signatureHeader], requestVector)
        try assertTrue(headers["Authorization"] == nil, "no Authorization header")
        for (_, v) in headers {
            try assertTrue(!v.contains(vecToken), "token must never appear in signed headers")
        }
    }

    static func testReplyVerificationRejectsTampering() async throws {
        let body = Data("{}".utf8)
        try assertTrue(UnbrowseSigner.verifyReply(token: vecToken, status: 200, replySignature: replyVector, body: body, nonce: vecNonce))
        try assertTrue(!UnbrowseSigner.verifyReply(token: vecToken, status: 201, replySignature: replyVector, body: body, nonce: vecNonce))
        try assertTrue(!UnbrowseSigner.verifyReply(token: vecToken, status: 200, replySignature: replyVector, body: Data(#"{"x":1}"#.utf8), nonce: vecNonce))
        try assertTrue(!UnbrowseSigner.verifyReply(token: vecToken, status: 200, replySignature: nil, body: body, nonce: vecNonce))
    }

    static func testGeneratedToolRegistry() async throws {
        try assertTrue(UnbrowseGeneratedTools.toolNames.contains("unbrowse_do"))
        try assertTrue(UnbrowseGeneratedTools.toolNames.contains("unbrowse_search"))
        try assertTrue(UnbrowseGeneratedTools.toolNames.contains("unbrowse_call"))
        try assertEqual(UnbrowseGeneratedTools.all.count, UnbrowseGeneratedTools.toolNames.count)
    }

    static func testCompaction() async throws {
        let items = (0..<50).map { i in
            ["id": i, "title": String(repeating: "story-\(i) ", count: 40)] as [String: Any]
        }
        let payload: [String: Any] = [
            "ok": true,
            "image_base64": String(repeating: "A", count: 10_000),
            "items": items,
        ]
        let raw = try JSONSerialization.data(withJSONObject: payload)
        let compacted = ResponseCompactor.compactJSON(raw, maxChars: 1_200)
        try assertTrue(compacted.count <= 1_200, "compacted length \(compacted.count) <= 1200")
        try assertTrue(compacted.contains("[omitted binary image]"), "binary image stripped")
        try assertTrue(!compacted.contains(String(repeating: "A", count: 100)), "base64 omitted")

        // Envelope unwrapping keeps real site data and drops verbose metadata.
        let envelope: [String: Any] = [
            "how": "called",
            "route": ["id": "rt_1", "huge": String(repeating: "x", count: 2000)],
            "result": [
                "ok": true,
                "fields": ["a", "b", "c"],
                "data": ["hits": [["title": "Real Story Title"]]],
            ],
        ]
        let envRaw = try JSONSerialization.data(withJSONObject: envelope)
        let envOut = ResponseCompactor.compactJSON(envRaw, maxChars: 800)
        try assertTrue(envOut.contains("Real Story Title"), "unwrapped site data preserved")
        try assertTrue(envOut.contains("rt_1"), "route_id preserved")
        try assertTrue(!envOut.contains("xxxx"), "bulky route metadata stripped")

        // Write-safety warnings (possible_commit + retry) MUST survive compaction on both do and call paths.
        let doWriteFail: [String: Any] = [
            "how": "called",
            "route": ["id": "rt_write_1"],
            "result": [
                "ok": false,
                "error": "connection reset after POST",
                "possible_commit": true,
                "retry": "check_first",
            ],
        ]
        let doWriteOut = ResponseCompactor.compactJSON(try JSONSerialization.data(withJSONObject: doWriteFail), maxChars: 800)
        try assertTrue(doWriteOut.contains("\"possible_commit\":true"), "possible_commit preserved on do: \(doWriteOut)")
        try assertTrue(doWriteOut.contains("\"retry\":\"check_first\""), "retry preserved on do: \(doWriteOut)")

        let callWriteFail: [String: Any] = [
            "ok": false,
            "data": NSNull(),
            "error": "timed out after submit",
            "possible_commit": true,
            "retry": "never",
            "fields": ["ignored"],
        ]
        let callWriteOut = ResponseCompactor.compactJSON(try JSONSerialization.data(withJSONObject: callWriteFail), maxChars: 800)
        try assertTrue(callWriteOut.contains("\"possible_commit\":true"), "possible_commit preserved on call: \(callWriteOut)")
        try assertTrue(callWriteOut.contains("\"retry\":\"never\""), "retry preserved on call: \(callWriteOut)")

        // Huge write receipt must still preserve possible_commit and retry under a tight character budget.
        let hugeReceipt: [String: Any] = [
            "ok": true,
            "possible_commit": true,
            "retry": "never",
            "data": [
                "receipt_id": "ord_99999",
                "items": (0..<30).map { ["line": $0, "summary": String(repeating: "receipt-detail-", count: 25)] },
            ],
        ]
        let tightBudget = 360
        let tightOut = ResponseCompactor.compactJSON(try JSONSerialization.data(withJSONObject: hugeReceipt), maxChars: tightBudget)
        try assertTrue(tightOut.count <= tightBudget, "tight write compaction exceeded budget (\(tightOut.count) > \(tightBudget)): \(tightOut)")
        try assertTrue(tightOut.contains("\"possible_commit\":true"), "possible_commit lost under tight budget: \(tightOut)")
        try assertTrue(tightOut.contains("\"retry\":\"never\""), "retry lost under tight budget: \(tightOut)")

        // Failed write with data: null and a 150-char error under a 120-char budget must still preserve both safety warnings.
        let failedNullDataWrite: [String: Any] = [
            "ok": false,
            "data": NSNull(),
            "error": String(repeating: "upstream gateway timeout while finalizing write - ", count: 4),
            "possible_commit": true,
            "retry": "check_first",
        ]
        let tinyOut = ResponseCompactor.compactJSON(try JSONSerialization.data(withJSONObject: failedNullDataWrite), maxChars: 120)
        try assertTrue(tinyOut.count <= 120, "tiny write compaction exceeded 120 chars (\(tinyOut.count)): \(tinyOut)")
        try assertTrue(tinyOut.contains("\"possible_commit\":true"), "possible_commit lost on null-data failed write: \(tinyOut)")
        try assertTrue(tinyOut.contains("\"retry\":\"check_first\""), "retry lost on null-data failed write: \(tinyOut)")

        // Non-read side-effect warning (`also_sends`) must be preserved on both `do` and `call` envelopes.
        let doAlsoSends: [String: Any] = [
            "how": "called",
            "route": ["id": "rt_side_effect", "also_sends": ["POST /api/cart/add"]],
            "result": ["ok": true, "data": ["items": 1]],
        ]
        let doAlsoOut = ResponseCompactor.compactJSON(try JSONSerialization.data(withJSONObject: doAlsoSends), maxChars: 800)
        try assertTrue(doAlsoOut.contains("also_sends") && doAlsoOut.contains("POST \\/api\\/cart\\/add") || doAlsoOut.contains("POST /api/cart/add"), "also_sends lost on do: \(doAlsoOut)")

        let callAlsoSends: [String: Any] = [
            "ok": true,
            "data": ["items": 1],
            "also_sends": ["POST /api/cart/add"],
        ]
        let callAlsoOut = ResponseCompactor.compactJSON(try JSONSerialization.data(withJSONObject: callAlsoSends), maxChars: 800)
        try assertTrue(callAlsoOut.contains("also_sends"), "also_sends lost on call: \(callAlsoOut)")
    }

    static func testClientCollectsStillWorkingAsk() async throws {
        let token = "unb_test_still_working_token_1234"
        let fake = try FakeSignedNode(token: token)
        defer { fake.stop() }
        fake.stillWorkingRemaining = 2

        let client = UnbrowseNodeClient(configuration: UnbrowseConfiguration(nodeURL: fake.baseURL, token: token))
        let started = Date()
        let data = try await client.doGoal(
            goal: "slow first learn",
            url: "https://example.com/slow",
            initialBackoff: 0.05,
            maxBackoff: 0.10
        )
        let elapsed = Date().timeIntervalSince(started)
        let text = String(data: data, encoding: .utf8) ?? ""
        try assertTrue(text.contains("Collected After Still Working"), "expected collected answer, got: \(text)")
        try assertTrue(elapsed >= 0.12, "expected backoff between rapid still_working polls, elapsed=\(elapsed)")
        let doBodies = fake.seenRequests.filter { $0.target == "/v1/do" }.map(\.body)
        try assertEqual(doBodies.count, 3, "expected initial /v1/do plus two collect polls")
        try assertTrue(doBodies[1].contains("ask_0123456789abcdef"), "expected collect request with ask ID, got: \(doBodies[1])")
    }

    static func testAppIntentsResolvesUnfetchedNetworkRoute() async throws {
        #if canImport(AppIntents)
        guard #available(macOS 14.0, *) else { return }
        let token = "unb_test_intents_network_route"
        let fake = try FakeSignedNode(token: token)
        defer { fake.stop() }

        let client = UnbrowseNodeClient(configuration: UnbrowseConfiguration(nodeURL: fake.baseURL, token: token))
        let remoteEntryID = "0x9f3a2b1c4d5e6f708192a3b4c5d6e7f8"
        let entities = try await UnbrowseRouteEntityQuery.resolveEntities(for: ["rt_hn_1", remoteEntryID], using: client)
        try assertEqual(entities.count, 2, "both local and unfetched network route IDs must resolve")
        try assertEqual(entities[0].id, "rt_hn_1")
        try assertEqual(entities[1].id, remoteEntryID)
        #endif
    }

    static func testResponseFailureDetection() async throws {
        try assertTrue(!UnbrowseResponseStatus.indicatesFailure(Data(#"{"ok":true,"data":{"stories":[]},"error":null,"retry":"as_is"}"#.utf8)))
        try assertTrue(!UnbrowseResponseStatus.indicatesFailure(Data(#"{"how":"called","result":{"ok":true,"error":null,"data":{}}}"#.utf8)))
        try assertTrue(UnbrowseResponseStatus.indicatesFailure(Data(#"{"ok":false,"error":"route_failed"}"#.utf8)))
        try assertTrue(UnbrowseResponseStatus.indicatesFailure(Data(#"{"ok":false}"#.utf8)))
        try assertTrue(UnbrowseResponseStatus.indicatesFailure(Data(#"{"how":"called","result":{"ok":false,"error":"http 403"}}"#.utf8)))
        try assertTrue(UnbrowseResponseStatus.indicatesFailure(Data(#"{"error":{"code":"owner_unavailable"}}"#.utf8)))
    }

    static func testShortcutWorkflowPlist() async throws {
        let data = try ShortcutInstaller.buildUnsignedWorkflowData()
        let parsed = try PropertyListSerialization.propertyList(from: data, options: [], format: nil)
        guard let dict = parsed as? [String: Any],
              let actions = dict["WFWorkflowActions"] as? [[String: Any]]
        else {
            throw AssertionFailure(message: "shortcut plist missing WFWorkflowActions")
        }
        try assertEqual(actions.count, 3, "expected Ask + Run Shell Script + Show Result actions")
        let shellParams = actions[1]["WFWorkflowActionParameters"] as? [String: Any]
        let script = shellParams?["Script"] as? String ?? ""
        try assertTrue(script.contains("unbrowse-apple ask --clipboard"), "expected unbrowse-apple ask in shortcut script")
        let types = dict["WFWorkflowTypes"] as? [String] ?? []
        try assertTrue(types.contains("QuickActions") && types.contains("ActionExtension"), "expected macOS Services/QuickActions types")

        // Private Cloud Compute shortcut chains unbrowse-apple do into is.workflow.actions.askllm.
        let pccData = try ShortcutInstaller.buildUnsignedWorkflowData(mode: .privateCloudCompute)
        let pccParsed = try PropertyListSerialization.propertyList(from: pccData, options: [], format: nil) as? [String: Any]
        let pccActions = pccParsed?["WFWorkflowActions"] as? [[String: Any]] ?? []
        try assertEqual(pccActions.count, 4, "expected Ask + Run Shell Script + Use Model (PCC) + Show Result")
        try assertEqual(pccActions[2]["WFWorkflowActionIdentifier"] as? String ?? "", "is.workflow.actions.askllm")

        // Passing an existing directory to resolveOutputURL must place the shortcut inside it, never replace the directory.
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("ub-shortcut-dir-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let resolved = ShortcutInstaller.resolveOutputURL(tempDir, mode: .onDevice)
        try assertEqual(resolved.deletingLastPathComponent().standardizedFileURL, tempDir.standardizedFileURL)
        try assertEqual(resolved.lastPathComponent, "Ask Unbrowse.shortcut")
    }

    static func testNativeMacCapabilities() async throws {
        // CoreSpotlight descriptor generation.
        let sample = [
            UnbrowseRouteSummary(id: "rt_1", site: "crates.io", title: "crates.io: Search crates", description: "Search Rust crates", method: "GET", path: "/api/v1/crates"),
        ]
        let descs = MacSpotlightIndexer.descriptors(for: sample)
        try assertEqual(descs.count, 1)
        try assertEqual(descs[0].uniqueIdentifier, "unbrowse://crates.io/rt_1")
        try assertEqual(descs[0].domainIdentifier, "network.unbrowse.routes")
        try assertTrue(descs[0].keywords.contains("crates.io"))

        // Biometric gate status must always respond cleanly (even in headless CI VMs).
        let bio = MacBiometricGate.status()
        try assertTrue(!bio.detail.isEmpty)

        // Owner client resolves ~/.unbrowse/owner.token and signs POST /owner/settings.
        let ownerToken = "unb_owner_test_token_abcdef123456"
        let fake = try FakeSignedNode(token: ownerToken)
        defer { fake.stop() }
        let tempHome = FileManager.default.temporaryDirectory.appendingPathComponent("ub-owner-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tempHome, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempHome) }
        try ownerToken.write(to: tempHome.appendingPathComponent("owner.token"), atomically: true, encoding: .utf8)
        let owner = UnbrowseOwnerClient(nodeURL: fake.baseURL, unbrowseHome: tempHome)
        let settings = try await owner.settings()
        try assertEqual(settings["share_routes"] as? String ?? "", "used")

        // Entering Focus applies pause, sharing off, and fee cap via save_settings (never /owner/set_max_fetch).
        #if canImport(AppIntents)
        try await UnbrowseFocusStateStore.apply(owner: owner, pauseNode: true, keepPrivate: true, maxFetchUsdc: 0.0)
        try assertTrue(!fake.seenRequests.contains(where: { $0.target == "/owner/set_max_fetch" }), "must never call nonexistent /owner/set_max_fetch")
        let duringFocus = try await owner.settings()
        try assertEqual(duringFocus["paused"] as? Bool ?? false, true)
        try assertEqual(duringFocus["share_routes"] as? String ?? "", "off")
        try assertEqual(duringFocus["max_fetch_usdc"] as? Double ?? -1, 0.0)

        // Leaving Focus (all toggles off / nil) restores the pre-Focus baseline.
        try await UnbrowseFocusStateStore.apply(owner: owner, pauseNode: false, keepPrivate: false, maxFetchUsdc: nil)
        let afterFocus = try await owner.settings()
        try assertEqual(afterFocus["paused"] as? Bool ?? true, false)
        try assertEqual(afterFocus["share_routes"] as? String ?? "", "used")
        try assertEqual(afterFocus["max_fetch_usdc"] as? Double ?? -1, 0.05)
        #endif
    }

    static func testClientSignsAndResolvesGrant() async throws {
        let token = "unb_test_apple_intelligence_token_1234567890"
        let fake = try FakeSignedNode(token: token)
        defer { fake.stop() }

        let tempHome = FileManager.default.temporaryDirectory.appendingPathComponent("ub-ai-\(UUID().uuidString)")
        let bridges = tempHome.appendingPathComponent("bridges")
        try FileManager.default.createDirectory(at: bridges, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempHome) }
        try token.write(to: bridges.appendingPathComponent("agent-0.token"), atomically: true, encoding: .utf8)

        let client = UnbrowseNodeClient(configuration: UnbrowseConfiguration(nodeURL: fake.baseURL, token: nil, unbrowseHome: tempHome))

        let whoami = try await client.whoami()
        try assertTrue(String(data: whoami, encoding: .utf8)?.contains("first") == true)

        let routes = try await client.searchRoutes(query: "hacker news")
        try assertEqual(routes.count, 1)
        try assertEqual(routes[0].id, "rt_hn_1")
        try assertEqual(routes[0].site, "news.ycombinator.com")

        // routeIsWrite must recognize write routes from `/v1/routes` listing even when `/inspect` omits `write`.
        try assertTrue(await client.routeIsWrite(id: "rt_write_1"), "expected rt_write_1 to be recognized as write")
        try assertTrue(!(await client.routeIsWrite(id: "rt_hn_1")), "expected rt_hn_1 to be recognized as read-only")

        // Literal `+` in search queries must be percent-encoded as `%2B` so form decoders don't turn `C++` into `C  `.
        _ = try await client.search(query: "C++")
        let plusTarget = fake.seenRequests.last(where: { $0.target.hasPrefix("/v1/routes") })?.target ?? ""
        try assertTrue(plusTarget.contains("q=C%2B%2B"), "expected %2B encoding for literal plus, got: \(plusTarget)")

        let doResp = try await client.doGoal(goal: "search HN stories", url: "https://hn.algolia.com/?q=swift")
        try assertTrue(String(data: doResp, encoding: .utf8)?.contains("Swift 6 on macOS") == true)

        let callResp = try await client.callRoute(id: "rt_hn_1", inputs: ["q": "apple"])
        try assertTrue(String(data: callResp, encoding: .utf8)?.contains("Apple Intelligence local tools") == true)

        for req in fake.seenRequests {
            try assertTrue(!req.hadAuthHeader, "signed client must never send Authorization")
        }

        // Verify bridges/first pointer is honoured when agent 0 was revoked and agent 1 is first.
        let tempHomeFirst = FileManager.default.temporaryDirectory.appendingPathComponent("ub-ai-first-\(UUID().uuidString)")
        let bridgesFirst = tempHomeFirst.appendingPathComponent("bridges")
        try FileManager.default.createDirectory(at: bridgesFirst, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempHomeFirst) }
        try "1\n".write(to: bridgesFirst.appendingPathComponent("first"), atomically: true, encoding: .utf8)
        try "unb_agent_one_grant_token".write(to: bridgesFirst.appendingPathComponent("agent-1.token"), atomically: true, encoding: .utf8)
        let firstCfg = UnbrowseConfiguration(nodeURL: fake.baseURL, token: nil, unbrowseHome: tempHomeFirst)
        try assertEqual(try firstCfg.resolveToken(), "unb_agent_one_grant_token", "bridges/first must select agent-1.token")

        // Verify network listings using listed_as.{site,what} parse cleanly for Shortcuts display.
        let netJSON = Data(#"{"routes":[{"id":"0xabcdef123456","remote":true,"listed_as":{"site":"crates.io","what":"Search Rust crates"}}]}"#.utf8)
        let parsedNet = UnbrowseNodeClient.parseRouteSummaries(from: netJSON)
        try assertEqual(parsedNet.count, 1)
        try assertEqual(parsedNet[0].site, "crates.io")
        try assertEqual(parsedNet[0].description, "Search Rust crates")
        try assertEqual(parsedNet[0].title, "crates.io: Search Rust crates")
        try assertTrue(parsedNet[0].remote)
    }

    static func testClientRefusesTamperedRepliesAndRedirects() async throws {
        let token = "unb_test_apple_intelligence_token_9876543210"
        let fake = try FakeSignedNode(token: token)
        defer { fake.stop() }

        let client = UnbrowseNodeClient(configuration: UnbrowseConfiguration(nodeURL: fake.baseURL, token: token))

        fake.tamperReplySignature = true
        var threwSig = false
        do {
            _ = try await client.whoami()
        } catch UnbrowseError.invalidReplySignature {
            threwSig = true
        }
        try assertTrue(threwSig, "expected invalidReplySignature")
        fake.tamperReplySignature = false

        fake.respondWithRedirect = true
        var threwRedirect = false
        do {
            _ = try await client.whoami()
        } catch UnbrowseError.redirectRefused {
            threwRedirect = true
        }
        try assertTrue(threwRedirect, "expected redirectRefused")
    }

    static func testFoundationModelsTools() async throws {
        #if canImport(FoundationModels)
        guard #available(macOS 26.0, *) else { return }
        let token = "unb_test_fm_tools_token"
        let fake = try FakeSignedNode(token: token)
        defer { fake.stop() }

        let client = UnbrowseNodeClient(configuration: UnbrowseConfiguration(nodeURL: fake.baseURL, token: token))
        let allTools = UnbrowseTools.all(client: client)
        try assertEqual(allTools.count, 7)

        let doTool = UnbrowseDoTool(client: client, defaultURL: "https://hn.algolia.com/?q=fallback")
        let doOut = try await doTool.call(arguments: try GeneratedContent(json: #"{"goal":"top Swift stories","url":"https://hn.algolia.com/?q=swift"}"#))
        try assertTrue(doOut.contains("Swift 6 on macOS"))
        // When the on-device model omits optional url, defaultURL is forwarded to /v1/do.
        _ = try await doTool.call(arguments: try GeneratedContent(json: #"{"goal":"top Swift stories"}"#))
        let lastDoBody = fake.seenRequests.last(where: { $0.target == "/v1/do" })?.body ?? ""
        try assertTrue(lastDoBody.contains("https:\\/\\/hn.algolia.com\\/?q=fallback") || lastDoBody.contains("hn.algolia.com"), "expected defaultURL in /v1/do body, got \(lastDoBody)")

        let searchTool = UnbrowseSearchTool(client: client)
        let searchOut = try await searchTool.call(arguments: try GeneratedContent(json: #"{"query":"hn"}"#))
        try assertTrue(searchOut.contains("rt_hn_1"))

        let callTool = UnbrowseCallTool(client: client)
        let callOut = try await callTool.call(arguments: try GeneratedContent(json: #"{"routeId":"rt_hn_1","inputsJSON":"{\"q\":\"apple\"}"}"#))
        try assertTrue(callOut.contains("Apple Intelligence local tools"))

        let inspectTool = UnbrowseInspectTool(client: client)
        let inspectOut = try await inspectTool.call(arguments: try GeneratedContent(json: #"{"routeId":"rt_hn_1"}"#))
        try assertTrue(inspectOut.contains("rt_hn_1"))
        // A 404 on unbrowse_inspect must return structured JSON error so the on-device model can recover.
        let missingInspect = try await inspectTool.call(arguments: try GeneratedContent(json: #"{"routeId":"nonexistent_route"}"#))
        try assertTrue(missingInspect.contains("\"ok\":false") && missingInspect.contains("404"), "expected recoverable 404 JSON, got \(missingInspect)")

        let openTool = UnbrowseOpenTool(client: client)
        let openOut = try await openTool.call(arguments: try GeneratedContent(json: #"{"query":"unbrowse://news.ycombinator.com"}"#))
        try assertTrue(openOut.contains("news.ycombinator.com"))

        let loginsTool = UnbrowseLoginsTool(client: client)
        let loginsOut = try await loginsTool.call(arguments: try GeneratedContent(json: #"{}"#))
        try assertTrue(loginsOut.contains("vault:login:example.com:main"))

        let whoamiTool = UnbrowseWhoamiTool(client: client)
        let whoamiOut = try await whoamiTool.call(arguments: try GeneratedContent(json: #"{}"#))
        try assertTrue(whoamiOut.contains("present"))
        #endif
    }

    static func testLiveAppleIntelligenceIfAvailable() async throws {
        // Opt-in live on-device FoundationModels invocation (skipped in headless CI VMs where Apple Intelligence is off).
        guard ProcessInfo.processInfo.environment["UNBROWSE_LIVE_APPLE_INTELLIGENCE"] == "1" else {
            return
        }
        #if canImport(FoundationModels)
        guard #available(macOS 26.0, *), UnbrowseAppleIntelligenceAgent.availability().isAvailable else {
            return
        }
        let token = "unb_test_live_ai_token"
        let fake = try FakeSignedNode(token: token)
        defer { fake.stop() }

        let client = UnbrowseNodeClient(configuration: UnbrowseConfiguration(nodeURL: fake.baseURL, token: token))
        let agent = UnbrowseAppleIntelligenceAgent(client: client)
        let answer = try await agent.ask(
            "Use unbrowse_do to fetch top Swift stories from https://hn.algolia.com/?q=swift and tell me the top title and points.",
            url: "https://hn.algolia.com/?q=swift"
        )
        print("  [live Apple Intelligence answer]: \(answer)")
        try assertTrue(!fake.seenRequests.isEmpty, "Apple Intelligence must invoke the signed local Unbrowse node")
        try assertTrue(answer.contains("Swift 6") || answer.contains("312"), "Answer should cite real node data, got: \(answer)")
        #endif
    }
}
