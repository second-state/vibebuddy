import Foundation

/// `GET /v1/resident`: whether voice commands (in beta) are on, by the user's switch or `VIBEBUDDY_RESIDENT_SESSION=1`.
public struct CodexVoiceAuth: Decodable, Equatable {
    public var state: String
}

public struct ResidentInfo: Decodable, Equatable {
    public var codexAuth: CodexVoiceAuth?
    public var enabled: Bool
    /// `VIBEBUDDY_RESIDENT_SESSION=1` keeps voice commands on, so the switch can't turn them off. Nil from an older
    /// daemon, which had only that variable.
    public var forced: Bool?
    public var threadId: String?
    /// Goes up when a voice command's turn ends or the thread changes, so the Conversation tab reads the history again
    /// only then. Kept in memory: it starts again at 0 when the daemon restarts. Nil from a daemon older than it.
    public var revision: UInt64?
    /// What voice commands are missing while the session is on but not ready (the user's Codex, installed and logged
    /// in, or the user's Claude Code with their Anthropic API key). Nil when ready, and from a daemon too old to say;
    /// a reason this App doesn't know is `.other`.
    public var problem: ResidentProblem?
    /// The Agent answering voice commands while ready: `codex` or `claude`. Nil when not ready, or from an older daemon.
    public var brain: String?
    /// The user's choice of that Agent; nil from a daemon older than the choice, or one this App doesn't know.
    public var brainSetting: ResidentBrainChoice?
    /// Whether the daemon holds an Anthropic API key; the key itself never comes back.
    public var anthropicKeySet: Bool?
    /// Why the box can't take voice commands right now besides `problem`: `bridge_firmware`, `bridge_slow`,
    /// `own_key` or `signed_out`. Nil when nothing else holds voice back, and from an older daemon.
    public var voiceOff: String?

    enum CodingKeys: String, CodingKey {
        case codexAuth = "codex_auth"
        case enabled
        case forced
        case threadId = "thread_id"
        case revision
        case problem
        case brain
        case brainSetting = "brain_setting"
        case anthropicKeySet = "anthropic_key_set"
        case voiceOff = "voice_off"
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        codexAuth = try container.decodeIfPresent(CodexVoiceAuth.self, forKey: .codexAuth)
        enabled = try container.decode(Bool.self, forKey: .enabled)
        forced = try container.decodeIfPresent(Bool.self, forKey: .forced)
        threadId = try container.decodeIfPresent(String.self, forKey: .threadId)
        revision = try container.decodeIfPresent(UInt64.self, forKey: .revision)
        problem = try container.decodeIfPresent(ResidentProblem.self, forKey: .problem)
        brain = try container.decodeIfPresent(String.self, forKey: .brain)
        brainSetting = (try? container.decodeIfPresent(String.self, forKey: .brainSetting)).flatMap { $0 }.flatMap(ResidentBrainChoice.init(rawValue:))
        anthropicKeySet = try container.decodeIfPresent(Bool.self, forKey: .anthropicKeySet)
        voiceOff = try container.decodeIfPresent(String.self, forKey: .voiceOff)
    }

    /// Why holding K0 does nothing right now, said for the user; nil when nothing but `problem` holds voice back, or
    /// for a reason this App doesn't know.
    public var voiceOffNote: String? {
        switch voiceOff {
        case "bridge_firmware": String(localized: "The box is on its UART bridge, and its firmware can't carry voice there. Update the firmware, or plug the cable into the box's native USB port.")
        case "bridge_slow": String(localized: "The box is on its UART bridge, which didn't hold the speed voice needs. Plug the cable into the box's native USB port, or plug it in again to try once more.")
        case "own_key": String(localized: "Voice commands need this computer signed in to VibeBuddy, or your own Groq key. Sign in, or set the key under Your own keys, on the General page.")
        case "signed_out": String(localized: "Voice needs this computer signed in to VibeBuddy. Sign in on the General page.")
        default: nil
        }
    }

    /// Ready, answered by Codex; for previews and snapshots.
    public static let sample = try! JSONDecoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"thread_id":"sample","revision":1,"brain_setting":"codex","brain":"codex","anthropic_key_set":false}"#.utf8))
}

/// Which Agent answers voice commands: Codex when it is ready, else Claude Code when an Anthropic API key is set
/// (`auto`); or always the one picked.
public enum ResidentBrainChoice: String, CaseIterable, Equatable {
    case auto
    case codex
    case claude
}

/// Why the resident session can't take voice commands now: voice needs the user's Codex, or the user's Claude Code
/// with their own Anthropic API key.
public enum ResidentProblem: Equatable, Decodable {
    case codexMissing
    case codexLoggedOut
    case codexAuthUnavailable
    case claudeMissing
    case anthropicKeyMissing
    case other(String)

    public init(from decoder: Decoder) throws {
        switch try decoder.singleValueContainer().decode(String.self) {
        case "codex_missing": self = .codexMissing
        case "codex_logged_out": self = .codexLoggedOut
        case "codex_auth_unavailable": self = .codexAuthUnavailable
        case "claude_missing": self = .claudeMissing
        case "anthropic_key_missing": self = .anthropicKeyMissing
        case let other: self = .other(other)
        }
    }
}

/// One voice command and the buddy's spoken replies to it, as `GET /v1/resident/history` reads them from the thread.
public struct ResidentExchange: Decodable, Equatable {
    public var said: String
    public var replies: [String]
    /// When it was said; nil from a daemon or thread that doesn't say.
    public var at: Date?

    public init(said: String, replies: [String], at: Date? = nil) {
        self.said = said
        self.replies = replies
        self.at = at
    }
}

/// `GET /v1/resident/history`: oldest first, so the newest exchange is the last one.
public struct ResidentHistory: Decodable, Equatable {
    public var threadId: String?
    public var exchanges: [ResidentExchange]

    enum CodingKeys: String, CodingKey {
        case threadId = "thread_id"
        case exchanges
    }
}
