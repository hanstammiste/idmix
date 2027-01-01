import Foundation

/// The latest endpoint excludes draft and prerelease builds. Release versions are major.minor.patch.
private func releaseVersion(_ text: String) -> [Int]? {
    let parts = text.split(separator: ".", omittingEmptySubsequences: false)
    let numbers = parts.compactMap { part in
        part.utf8.allSatisfy { (48...57).contains($0) } ? Int(part) : nil
    }
    return parts.count == 3 && numbers.count == 3 ? numbers : nil
}

@MainActor func checkLatestRelease() async -> ModelNotice {
    let url = URL(string: "https://api.github.com/repos/hanstammiste/idmix/releases/latest")!
    let releases = URL(string: "https://github.com/hanstammiste/idmix/releases/latest")!
    let unavailable = "Could not check GitHub. Try again later."
    struct Release: Decodable { let tag_name: String }
    do {
        let (data, response) = try await URLSession.shared.data(from: url)
        switch (response as? HTTPURLResponse)?.statusCode {
        case 200:
            let tag = try JSONDecoder().decode(Release.self, from: data).tag_name
            guard let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String,
                  let current = releaseVersion(version), tag.hasPrefix("v"),
                  let latest = releaseVersion(String(tag.dropFirst())) else {
                return .init(title: "Updates", message: "Could not compare the app version with the latest release.")
            }
            if current.lexicographicallyPrecedes(latest) {
                return .init(title: "Updates", message: "A newer version (\(tag)) is available.\n\n\(releases)", releasesURL: releases)
            }
            return .init(title: "Updates", message: "idmix is up to date.")
        case 404:
            return .init(title: "Updates", message: "No releases yet.")
        default:
            return .init(title: "Updates", message: unavailable)
        }
    } catch {
        return .init(title: "Updates", message: unavailable)
    }
}
