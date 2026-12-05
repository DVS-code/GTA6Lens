// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 DVS-code
import CryptoKit
import Foundation
import Security

/// The link in the PC's pairing QR code:
///   https://192.168.1.20:8787/?code=ABCD1234&fp=<sha256 of the PC's certificate>
/// Only private LAN addresses are accepted: the app never talks to the internet.
struct PairLink: Codable, Equatable {
    let url: URL
    let host: String
    /// SHA-256 (hex) of the PC's self-signed HTTPS certificate, if the QR had it.
    var fingerprint: String?

    init?(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = URL(string: trimmed), url.scheme?.lowercased() == "https",
              let host = url.host, PairLink.isPrivateIPv4(host) else { return nil }
        let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []
        let fp = items.first(where: { $0.name == "fp" })?.value?.lowercased()
        self.url = url
        self.host = host
        self.fingerprint = (fp?.count == 64 && fp!.allSatisfy(\.isHexDigit)) ? fp : nil
    }

    static func isPrivateIPv4(_ host: String) -> Bool {
        let parts = host.split(separator: ".").compactMap { Int($0) }
        guard parts.count == 4, parts.allSatisfy({ (0...255).contains($0) }) else { return false }
        switch (parts[0], parts[1]) {
        case (10, _), (192, 168): return true
        case (172, 16...31): return true
        case (169, 254): return true
        default: return false
        }
    }

    /// Does this TLS server trust belong to the PC from the QR code?
    /// With a fingerprint: exact match. Without one (older GTA6Lens): trust
    /// the certificate the first time and pin it from then on.
    mutating func accepts(_ trust: SecTrust) -> Bool {
        guard let leaf = PairLink.leafCertificate(trust) else { return false }
        let der = SecCertificateCopyData(leaf) as Data
        let hex = SHA256.hash(data: der).map { String(format: "%02x", $0) }.joined()
        if let expected = fingerprint { return expected == hex }
        fingerprint = hex
        return true
    }

    private static func leafCertificate(_ trust: SecTrust) -> SecCertificate? {
        (SecTrustCopyCertificateChain(trust) as? [SecCertificate])?.first
    }

    // MARK: saved pairing
    private static let key = "pairLink.v1"
    static func load() -> PairLink? {
        guard let data = UserDefaults.standard.data(forKey: key) else { return nil }
        return try? JSONDecoder().decode(PairLink.self, from: data)
    }
    func save() {
        if let data = try? JSONEncoder().encode(self) { UserDefaults.standard.set(data, forKey: PairLink.key) }
    }
    static func forget() { UserDefaults.standard.removeObject(forKey: key) }
}
