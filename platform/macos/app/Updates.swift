import Foundation

/// Compares the commit this app was built from with GitHub's main branch. Runs only on request.
func updateStatus(commit: String) async -> String {
    let unknown = "This copy can’t be compared with GitHub, probably because it was built from changes that aren’t published."
    guard !commit.isEmpty,
          let url = URL(string: "https://api.github.com/repos/hanstammiste/idmix/compare/\(commit)...main?per_page=1")
    else { return unknown }
    struct Comparison: Decodable { let status: String }
    do {
        let (data, response) = try await URLSession.shared.data(from: url)
        switch (response as? HTTPURLResponse)?.statusCode {
        case 200: break
        case 404: return unknown
        default: return "GitHub didn’t answer the check. Try again later."
        }
        switch try JSONDecoder().decode(Comparison.self, from: data).status {
        case "identical": return "idmix is up to date."
        case "ahead": return "A newer version is available. In your idmix folder, run:\n\ngit pull && sh platform/macos/install.sh"
        default: return unknown
        }
    } catch {
        return "Could not reach GitHub: \(error.localizedDescription)"
    }
}
