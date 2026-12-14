import Foundation

/// A CI-only host has no T3 listener. Check every enabled service and
/// fail closed on an invalid mode or a mode change while connecting.
enum Health {
    private struct Roles: Decodable, Equatable {
        let agents: Bool
        let ci: Bool
    }

    private struct Session: Decodable {
        let roles: Roles
        let key: String
    }

    private struct Status: Decodable {
        let roles: Roles
        let worker: Bool
    }

    static func check(grant: String, client: URLSession) async throws -> Bool {
        let origin = "http://127.0.0.1:4710"
        func request<T: Decodable>(_ path: String, key: String, method: String) async throws -> T {
            var req = URLRequest(url: URL(string: origin + "/api/" + path)!)
            req.httpMethod = method
            req.setValue("Bearer " + key, forHTTPHeaderField: "Authorization")
            req.setValue(origin, forHTTPHeaderField: "Origin")
            let (body, response) = try await client.data(for: req)
            guard (response as? HTTPURLResponse)?.statusCode == 200 else {
                throw URLError(.badServerResponse)
            }
            return try JSONDecoder().decode(T.self, from: body)
        }
        let session: Session = try await request("claim", key: grant, method: "POST")
        let host: Status = try await request("status", key: session.key, method: "GET")
        guard host.roles == session.roles, host.roles.ci || host.roles.agents,
              !host.roles.ci || host.worker else { return false }
        if host.roles.agents {
            let (_, response) = try await client.data(from: URL(string: "http://127.0.0.1:4773/")!)
            return (response as? HTTPURLResponse)?.statusCode == 200
        }
        return true
    }
}
