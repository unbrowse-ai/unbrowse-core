import Foundation
#if canImport(LocalAuthentication)
import LocalAuthentication
#endif

/// Native macOS Touch ID / biometric approval gate (`LocalAuthentication`) for sensitive
/// Unbrowse actions such as `write: true` routes (posting, booking, checkout) or high-fee calls.
public enum MacBiometricGate {
    public enum BiometryKind: String, Sendable {
        case touchID = "touch_id"
        case faceID = "face_id"
        case opticID = "optic_id"
        case passcodeOnly = "passcode_only"
        case unavailable = "unavailable"
    }

    /// Reports whether Touch ID / device owner authentication is available on this Mac.
    public static func status() -> (available: Bool, kind: BiometryKind, detail: String) {
        #if canImport(LocalAuthentication)
        let context = LAContext()
        var error: NSError?
        let bioOK = context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error)
        if bioOK {
            switch context.biometryType {
            case .touchID:
                return (true, .touchID, "Touch ID available")
            case .faceID:
                return (true, .faceID, "Face ID available")
            case .opticID:
                return (true, .opticID, "Optic ID available")
            default:
                return (true, .passcodeOnly, "Biometric authentication available")
            }
        }
        var fallbackError: NSError?
        if context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &fallbackError) {
            return (true, .passcodeOnly, "macOS password/passcode authentication available")
        }
        return (false, .unavailable, fallbackError?.localizedDescription ?? error?.localizedDescription ?? "unavailable")
        #else
        return (false, .unavailable, "LocalAuthentication framework unavailable")
        #endif
    }

    /// Prompts the Mac owner with Touch ID (or macOS password fallback) before continuing.
    /// Throws `UnbrowseError.httpError(status: 403, ...)` if declined or unavailable.
    public static func authorize(reason: String) async throws {
        #if canImport(LocalAuthentication)
        let context = LAContext()
        context.localizedCancelTitle = "Cancel"
        var error: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &error) else {
            throw UnbrowseError.httpError(
                status: 403,
                message: "Touch ID / owner authentication unavailable: \(error?.localizedDescription ?? "unknown")"
            )
        }
        do {
            let ok = try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
            if !ok {
                throw UnbrowseError.httpError(status: 403, message: "Owner declined Touch ID approval.")
            }
        } catch let err as UnbrowseError {
            throw err
        } catch {
            throw UnbrowseError.httpError(status: 403, message: "Touch ID approval failed: \(error.localizedDescription)")
        }
        #else
        throw UnbrowseError.httpError(status: 403, message: "LocalAuthentication unavailable on this platform.")
        #endif
    }
}
