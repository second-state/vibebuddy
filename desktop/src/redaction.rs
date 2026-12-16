//! Takes what is the user's own out of a log before it goes into exported diagnostics: task titles, Wi-Fi and computer
//! names, keys, repositories and folders. The log itself stays as it is. Same rules as the Mac app's `LogRedaction`.

use regex::Regex;

const RULES: [(&str, &str); 11] = [
    // Colour codes from older daemons would split the fields below. Box lines can run together, so the words that come
    // before a name count anywhere in one.
    (r"\x1B\[[0-9;]*m", ""),
    (r"(device message .*?(?:TITLE|PAIRED|BOX KEY|WIFI NETWORK|WIFI KNOWN|WIFI CONNECTING) ).+", "${1}[removed]"),
    // A paired computer: its key, then its name.
    (r"(device message .*?PAIR )\S+ .+", "${1}[removed]"),
    // Signal and channel stay, the name goes.
    (r"(device message .*?WIFI SEEN \S+ \S+ ).+", "${1}[removed]"),
    (r#"(\bssid: )"(?:[^"\\]|\\.)*""#, "${1}[removed]"),
    (r"(\bbssid: )\[[^\]]*\]", "${1}[removed]"),
    // Another computer's name, which can have spaces.
    (r"(?m)( owner=).*?( reason=|$)", "${1}[removed]${2}"),
    (r"( repo=)\S+", "${1}[removed]"),
    (r#"(/repos/)[^/\s]+/[^/\s?"]+"#, "${1}[removed]"),
    (r"(?m)( cwd=).*?( transcript=|$)", "${1}[removed]${2}"),
    (r#"( link="?[a-z][a-z0-9+.-]*:)\S+"#, "${1}[removed]"),
];

pub fn redact(log: &str, home: &str) -> String {
    let mut text = log.to_owned();
    for (pattern, replacement) in RULES {
        text = Regex::new(pattern).expect("a fixed, valid pattern").replace_all(&text, replacement).into_owned();
    }
    if home.is_empty() { text } else { text.replace(home, "~") }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same log and result as the Mac app's self-test.
    #[test]
    fn what_is_the_users_own_goes_and_the_rest_stays() {
        let log = concat!(
            "INFO x: \x1b[3mdevice message\x1b[0m TITLE CC:SECRET PLAN\n",
            "INFO x: device message BOX KEY abc123\n",
            "INFO x: device message PAIRED abc123\n",
            "INFO x: device message PAIR abc123 Ann's MacBook\n",
            "INFO x: device message PAIRS 2\n",
            "INFO x: device message WIFI NETWORKS 1\n",
            "INFO x: device message WIFI KNOWN 12 Home 5G\n",
            "INFO x: device message WIFI SEEN -61 1 Home 5G\n",
            "INFO x: device message WIFI SEEN 4\n",
            "INFO x: device message I (83) bootWIFI CONNECTING Home 5G\n",
            "INFO x: device message WIFI FAILED Failed(Info { ssid: \"Ho\\\"me\", bssid: [1, 2], reason: Expired, rssi: -59 })\n",
            "INFO x: elsewhere owner=Ann's MacBook reason=linked\n",
            "INFO x: watching CI repo=ann/secret\n",
            "WARN x: Get \"https://api.github.com/repos/ann/secret/actions\"\n",
            "INFO x: opened link=codex://threads/01a0\n",
            "12-16 Stop session=1 cwd=/Users/ann/My Work transcript=yes\n",
            "INFO x: started program=/Users/ann/bin/codex\n",
            "INFO x: device message VOLUME 65\n",
        );
        let expected = concat!(
            "INFO x: device message TITLE [removed]\n",
            "INFO x: device message BOX KEY [removed]\n",
            "INFO x: device message PAIRED [removed]\n",
            "INFO x: device message PAIR [removed]\n",
            "INFO x: device message PAIRS 2\n",
            "INFO x: device message WIFI NETWORKS 1\n",
            "INFO x: device message WIFI KNOWN [removed]\n",
            "INFO x: device message WIFI SEEN -61 1 [removed]\n",
            "INFO x: device message WIFI SEEN 4\n",
            "INFO x: device message I (83) bootWIFI CONNECTING [removed]\n",
            "INFO x: device message WIFI FAILED Failed(Info { ssid: [removed], bssid: [removed], reason: Expired, rssi: -59 })\n",
            "INFO x: elsewhere owner=[removed] reason=linked\n",
            "INFO x: watching CI repo=[removed]\n",
            "WARN x: Get \"https://api.github.com/repos/[removed]/actions\"\n",
            "INFO x: opened link=codex:[removed]\n",
            "12-16 Stop session=1 cwd=[removed] transcript=yes\n",
            "INFO x: started program=~/bin/codex\n",
            "INFO x: device message VOLUME 65\n",
        );
        assert_eq!(redact(log, "/Users/ann"), expected);
    }
}
