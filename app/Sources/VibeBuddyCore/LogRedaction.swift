import Foundation

/// Takes what is the user's own out of a log before it goes into exported diagnostics: task titles, Wi-Fi and computer
/// names, keys, repositories and folders. The log on disk stays as it is. Same rules as `desktop/src/redaction.rs`.
public enum LogRedaction {
    /// `\x22` is a quote: tools/check-localization.py can't read one inside a raw string.
    private static let rules: [(NSRegularExpression, String)] = [
        // Colour codes from older daemons would split the fields below. Box lines can run together, so the words that
        // come before a name count anywhere in one.
        (#"\x1B\[[0-9;]*m"#, ""),
        (#"(device message .*?(?:TITLE|PAIRED|BOX KEY|WIFI NETWORK|WIFI KNOWN|WIFI CONNECTING) ).+"#, "$1[removed]"),
        // A paired computer: its key, then its name.
        (#"(device message .*?PAIR )\S+ .+"#, "$1[removed]"),
        // Signal and channel stay, the name goes.
        (#"(device message .*?WIFI SEEN \S+ \S+ ).+"#, "$1[removed]"),
        (#"(\bssid: )\x22(?:[^\x22\\]|\\.)*\x22"#, "$1[removed]"),
        (#"(\bbssid: )\[[^\]]*\]"#, "$1[removed]"),
        // Another computer's name, which can have spaces.
        (#"( owner=).*?( reason=|$)"#, "$1[removed]$2"),
        (#"( repo=)\S+"#, "$1[removed]"),
        (#"(/repos/)[^/\s]+/[^/\s?\x22]+"#, "$1[removed]"),
        (#"( cwd=).*?( transcript=|$)"#, "$1[removed]$2"),
        (#"( link=\x22?[a-z][a-z0-9+.-]*:)\S+"#, "$1[removed]"),
    ].map { (try! NSRegularExpression(pattern: $0.0, options: .anchorsMatchLines), $0.1) }

    public static func redact(_ log: String, home: String) -> String {
        var text = log
        for (rule, replacement) in rules {
            text = rule.stringByReplacingMatches(in: text, range: NSRange(location: 0, length: (text as NSString).length), withTemplate: replacement)
        }
        return home.isEmpty ? text : text.replacingOccurrences(of: home, with: "~")
    }
}
