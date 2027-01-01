// Self-test for the view-model seams: status JSON in; menu copy, icon state and hook config merges out.
// `swift run SelfTest`; exits non-zero if any check fails.
import Foundation
import VibeBuddyCore

var failures = 0
func check(_ condition: Bool, _ message: String, file: String = #file, line: Int = #line) {
    if !condition {
        failures += 1
        print("FAIL \(line): \(message)")
    }
}

// 1. Status JSON decoding, with microsecond timestamps and time zones.
let sample = """
{"daemon":{"build":"0.3.0 abc1234 2026-09-16 10:50","app_version":"0.3.0"},
 "device":{"connected":true,"port":"/dev/cu.usbmodem1","bridge":true,"mode":"pomodoro","firmware_build":"abc1234-dirty 2026-09-16 13:11","firmware_version":"0.2.2","voice":"xiaohe2","volume":65},
 "today":{"done":3,"asks":1,"busy_seconds":4980},
 "hooks":{"codex":"2026-09-16T13:31:30.060465+08:00","claude":null},
 "operation":{"kind":"voice_pack","state":"running","progress":0.42,"message":"writing hsiaoyu"},
 "config":{"voice":"xiaohe2","notify_link":true,"check_updates":null},
 "updates":{"enabled":true,"last_check":"2026-10-07T12:43:11.068011+08:00","error":null,
  "app":{"version":"0.4.0","url":"https://example/app.dmg","notes":{"en":"- New"}},"unsupported_app":false,
  "firmware":{"version":"0.4.0","notes":{"en":"- Fix","zh-Hans":"- 修复"},"directory":"/tmp/fw/0.4.0","newer_than_box":true}}}
"""
do {
    let status = try StatusCoding.decoder().decode(Status.self, from: Data(sample.utf8))
    check(status.device.mode == "pomodoro", "mode decodes")
    check(status.device.volume == 65, "volume decodes")
    check(status.device.firmwareVersion == "0.2.2", "firmware version decodes")
    check(Firmware.label(version: "0.2.2", build: "abc 1") == "0.2.2 · abc 1", "version leads the firmware label")
    check(Firmware.label(version: nil, build: "abc 1") == "abc 1", "firmware without a version shows its build")
    check(status.hooks.codex != nil && status.hooks.claude == nil, "hook timestamps decode")
    check(status.hooks.opencode == nil && status.hooks.lastEvent(.codex) == status.hooks.codex, "a daemon without OpenCode and Copilot still decodes")
    check(status.operation?.kind == .voicePack && status.operation?.progress == 0.42, "operation decodes")
    check(status.config.checkUpdates == nil, "check_updates null follows the build")
    check(status.updates?.app?.version == "0.4.0" && status.updates?.lastCheck != nil, "updates decode")
    check(Firmware.updateAvailable(status.updates), "a downloaded firmware newer than the box is offered")
    check(Firmware.files(of: status.updates?.firmware)?.app.path == "/tmp/fw/0.4.0/vibebuddy-fw.bin", "flashing uses the downloaded images")
    var notDownloaded = status.updates
    notDownloaded?.firmware?.directory = nil
    check(!Firmware.updateAvailable(notDownloaded), "nothing to flash before the download")
    var sameAsBox = status.updates
    sameAsBox?.firmware?.newerThanBox = false
    check(!Firmware.updateAvailable(sameAsBox), "the box already runs it")
    check(!Firmware.updateAvailable(nil), "an older daemon offers nothing")
    check(Firmware.notes(["en": "a", "zh-Hans": "b"], chinese: true) == "b" && Firmware.notes(["en": "a"], chinese: true) == "a", "notes fall back to English")
    check(!Firmware.foreign(status.device), "an older daemon without the field: not foreign")
    check(Firmware.foreign(DeviceState(connected: true, foreignFirmware: true)), "the daemon judged it other firmware")
    check(!Firmware.foreign(DeviceState(connected: true)), "just connected, not judged yet: not foreign")
    check(!Firmware.foreign(DeviceState(connected: true, firmwareBuild: "abc 1", foreignFirmware: true)), "a reported build means it is ours")
    check(!Firmware.foreign(DeviceState(connected: false, foreignFirmware: true)), "not connected: not foreign")
    check(status.device.pin == nil && status.device.candidates == nil, "an older daemon: no pin, no candidates")
    let choosing = try StatusCoding.decoder().decode(DeviceState.self, from: Data("""
    {"connected":false,"bridge":false,"pin":{"variable":"VIBEBUDDY_SERIAL_PORT","value":"/dev/cu.usbmodem8401"},
     "candidates":[{"port":"/dev/cu.usbmodem1101","usb_serial":"30:ED:A0:A4:0D:08"},{"port":"/dev/cu.usbserial-840","usb_serial":null}]}
    """.utf8))
    check(choosing.pin == SerialPin(variable: "VIBEBUDDY_SERIAL_PORT", value: "/dev/cu.usbmodem8401"), "pin decodes")
    check(choosing.candidates?.map(\.usbSerial) == ["30:ED:A0:A4:0D:08", nil], "candidates decode, with or without a serial")
    check(status.device.pairedComputers == nil && status.device.boxKey == nil, "an older daemon: no pairing")
    let paired = try StatusCoding.decoder().decode(DeviceState.self, from: Data("""
    {"connected":true,"bridge":false,"box_key":"BOX","computer_key":"MINE",
     "paired_computers":[{"key":"MINE","name":"dragon's MacBook"},{"key":"OTHER","name":"omarchy"}]}
    """.utf8))
    check(paired.boxKey == "BOX" && paired.computerKey == "MINE", "pairing keys decode")
    check(paired.pairedComputers?.map(\.name) == ["dragon's MacBook", "omarchy"], "paired computers decode")
    check(status.vibeplays == nil, "an older daemon: no VibePlays, so no VibePlays part")
    let vibeplays = try StatusCoding.decoder().decode([VibePlay].self, from: Data("""
    [{"key":"K1","name":"Desk VibePlay","paired":true,"connected":true,"address":"192.168.1.42:7342"},
     {"key":"K2","name":"VibePlay K2","paired":false,"connected":false,"address":null}]
    """.utf8))
    check(vibeplays.map(\.paired) == [true, false] && vibeplays[0].connected && vibeplays[1].address == nil, "VibePlays decode")
    let wifi = try StatusCoding.decoder().decode(DeviceState.self, from: Data("""
    {"connected":true,"bridge":false,"network":true,"port":"192.168.1.23:7340","wifi_network":"Home","wifi_address":"192.168.1.23","wifi_error":"password"}
    """.utf8))
    check(wifi.network == true && wifi.wifiNetwork == "Home" && wifi.wifiAddress == "192.168.1.23" && wifi.wifiError == "password", "Wi-Fi fields decode")
    let busy = try StatusCoding.decoder().decode(DeviceState.self, from: Data("""
    {"connected":false,"bridge":false,"relay":false,"busy":{"owner":"omarchy","reason":"linked"}}
    """.utf8))
    check(busy.busy == BoxBusy(owner: "omarchy", reason: "linked"), "busy decodes")
    let refused = try StatusCoding.decoder().decode(DeviceState.self, from: Data("""
    {"connected":false,"bridge":false,"relay_refused":"plan"}
    """.utf8))
    check(refused.relayRefused == "plan" && busy.relayRefused == nil, "the Relay's refusal decodes")
    let relays = try StatusCoding.decoder().decode(DeviceState.self, from: Data("""
    {"connected":true,"bridge":false,"relay_server":"wss://relay-staging.korekore.ai","box_relay":"wss://relay.korekore.ai"}
    """.utf8))
    check(RelayKind(relays.relayServer ?? "") == .staging && RelayKind(relays.boxRelay ?? "") == .production, "the two Relays decode and are named")
    check(relays.relayMismatch && !busy.relayMismatch, "a box on another Relay is a mismatch; an unknown one isn't")
    check(RelayKind("ws://127.0.0.1:8787") == .other("127.0.0.1"), "another Relay is named by its host")
    let screens = try StatusCoding.decoder().decode(DeviceState.self, from: Data("""
    {"connected":true,"bridge":false,"screens":"korekore","decoration":"christmas"}
    """.utf8))
    check(screens.screens == "korekore" && busy.screens == nil, "the box screens decode, and are nil from older firmware")
    check(screens.decoration == "christmas" && busy.decoration == nil, "the decoration decodes, and is nil from older firmware")
    let seen = try StatusCoding.decoder().decode(DeviceState.self, from: Data("""
    {"connected":true,"bridge":false,"wifi_seen":[{"ssid":"ByteTrade","rssi":-49}]}
    """.utf8))
    check(seen.wifiSeen == [SeenNetwork(ssid: "ByteTrade", rssi: -49)], "scan results decode")
    let known = try StatusCoding.decoder().decode(DeviceState.self, from: Data("""
    {"connected":true,"bridge":false,"wifi_network":"Home","wifi_networks":["Home","Office"]}
    """.utf8))
    check(known.wifiNetworks == ["Home", "Office"] && wifi.wifiNetworks == nil, "the networks the box knows decode, and are nil from older daemons")
    check(status.account == nil, "an older daemon: no account")
    let account = try StatusCoding.decoder().decode(AccountStatus.self, from: Data("""
    {"available":true,"signed_in":true,"email":null,"github_id":583231,"github_login":"octocat"}
    """.utf8))
    check(account == AccountStatus(available: true, signedIn: true, githubID: 583231, githubLogin: "octocat"), "account decodes")
    check(status.voiceKeys == nil, "an older daemon: no own keys")
    check(status.recognition == nil, "an older daemon: speech recognition only online")
    let recognition = try StatusCoding.decoder().decode(RecognitionStatus.self, from: Data(#"{"choice":"computer","online":"groq","model":{"state":"preparing","percent":42}}"#.utf8))
    check(recognition.choice == "computer" && recognition.model == .init(state: "preparing", percent: 42), "speech recognition on this computer decodes")
    check(status.replyVoice == nil, "an older daemon: only the Character's voice")
    let reply = try StatusCoding.decoder().decode(ReplyVoiceStatus.self, from: Data(#"{"way":"computer","online":"server","voice":"linxi","voices":["suqing","linxi"],"model":{"state":"preparing","percent":42}}"#.utf8))
    check(reply == ReplyVoiceStatus(way: "computer", online: "server", voice: "linxi", voices: ["suqing", "linxi"], model: .init(state: "preparing", percent: 42)), "a voice on this computer decodes")
    let keys = try StatusCoding.decoder().decode(VoiceKeysStatus.self, from: Data("""
    {"elevenlabs":{"set":true,"refused":true},"volc":{"set":false,"refused":false}}
    """.utf8))
    check(keys == VoiceKeysStatus(elevenlabs: .init(set: true, refused: true), volc: .init(set: false)), "own keys decode")
    check(status.making == nil, "an older daemon, or nothing made: no making")
    let making = try StatusCoding.decoder().decode(MakingStatus.self, from: Data("""
    {"id":"night-owl-1a2b3c4d","name":"Night Owl","state":"failed","done":2,"total":6,"reason":"plan","error":"making a Character with our voices needs the Paid plan"}
    """.utf8))
    check(making.failed && !making.running && making.reason == "plan" && making.progress == 2.0 / 6.0, "making decodes")
    check(making.explanation(provider: "ElevenLabs", planOffered: true)?.contains("Paid plan, or your own key for ElevenLabs") == true, "a plan refusal names the provider and the Paid plan when it is offered")
    let notOffered = making.explanation(provider: "ElevenLabs", planOffered: false)
    check(notOffered?.contains("your own key for ElevenLabs") == true && notOffered?.contains("Paid plan") == false, "and only the own key when it isn't")
    let made = try StatusCoding.decoder().decode([MadeCharacter].self, from: Data(#"[{"id":"night-owl-1a2b3c4d","name":"Night Owl","base":"ada","voice":"luna","lines":55,"complete":false}]"#.utf8))
    check(made == [MadeCharacter(id: "night-owl-1a2b3c4d", name: "Night Owl", base: "ada", voice: "luna", lines: 55, complete: false)], "made Characters decode")
    let voices = try StatusCoding.decoder().decode([CharacterVoice].self, from: Data(#"[{"id":"ada","provider":"elevenlabs","voice":"tcSs","language":"en","gender":"female","name":"Ada"},{"id":"wanwanxiaohe","provider":"volc","voice":"zh_f","language":"zh","gender":"female","name":"Xiaohe"}]"#.utf8))
    check(CharacterVoice.sorted(voices, preferring: .zh).map(\.id) == ["wanwanxiaohe", "ada"], "voices in the base's language first")
    check(voices[1].providerName == "Volcano Engine" && voices[0].providerName == "ElevenLabs", "providers named")
    check(voices.allSatisfy { !$0.own }, "a voice without own is ours")
    let withOwn = try StatusCoding.decoder().decode([CharacterVoice].self, from: Data(#"[{"id":"own-1a2b3c4d","provider":"volc","voice":"S_me","language":"","gender":"","name":"Me","own":true},{"id":"ada","provider":"elevenlabs","voice":"tcSs","language":"en","gender":"female","name":"Ada","own":false}]"#.utf8))
    check(withOwn[0].own && withOwn[0].voiceLanguage == nil, "a voice of the user's own decodes, with no language")
    check(CharacterVoice.sorted(withOwn, preferring: nil).map(\.id) == ["ada", "own-1a2b3c4d"], "the user's own voices come after ours, whatever the language")
    let request = CharacterRequest(id: nil, name: "Owl", base: "ada", voice: "luna", lines: [CharacterLine(occasion: "done", text: "Done.")])
    let sent = String(decoding: try JSONEncoder().encode(request), as: UTF8.self)
    check(!sent.contains("\"id\"") && sent.contains(#""occasion":"done""#), "a new Character is sent without an id: \(sent)")
    let manifest = try StatusCoding.decoder().decode(CharacterRequest.self, from: Data(#"{"name":"Owl","base":"ada","voice":"luna","lines":[{"occasion":"done","text":"Done."}]}"#.utf8))
    check(manifest == request, "a manifest reads back as the request it was")
    let credited = try StatusCoding.decoder().decode(AccountStatus.self, from: Data("""
    {"available":true,"signed_in":true,"github_id":1,"plan":{"name":"free"},"voice_credit_micro_usd":933100}
    """.utf8))
    check(credited.voiceCreditMicroUSD == 933_100 && credited.voiceCredit == "$0.93", "the voice credit decodes and shows in dollars")
    let unused = try StatusCoding.decoder().decode(AccountStatus.self, from: Data("""
    {"available":true,"signed_in":true,"github_id":1,"plan":{"name":"free"}}
    """.utf8))
    check(unused.voiceCreditMicroUSD == nil && unused.voiceCredit == nil, "no voice credit before the first use: nothing to show")
    // Cut down to the cent: a credit just under a dollar never shows as a whole one.
    check(AccountStatus(available: true, signedIn: true, voiceCreditMicroUSD: 999_933).voiceCredit == "$0.99", "$0.99, not $1.00")
    check(AccountStatus(available: true, signedIn: true, voiceCreditMicroUSD: 1_000_000).voiceCredit == "$1.00", "the gift is $1.00")
    check(AccountStatus(available: true, signedIn: true, voiceCreditMicroUSD: 12_345_678).voiceCredit == "$12.34", "and more than ten dollars")
    check(AccountStatus(available: true, signedIn: true, voiceCreditMicroUSD: 0).voiceCredit == "$0.00", "used up")
    let free = try StatusCoding.decoder().decode(AccountStatus.self, from: Data("""
    {"available":true,"signed_in":true,"plan":{"name":"free"}}
    """.utf8))
    check(free.plan == AccountPlan(name: "free") && free.plan?.paid == false, "the Free plan decodes")
    let paid = try StatusCoding.decoder().decode(AccountPlan.self, from: Data("""
    {"name":"paid","period_end":"2026-11-24T00:00:00.000Z"}
    """.utf8))
    check(paid.paid && paid.periodEnd == Date(timeIntervalSince1970: 1_795_478_400), "the Paid plan decodes")

    // Upgrade and Manage plan (#185): the daemon's switch decides Upgrade, an older daemon reads as off.
    check(free.upgradeOffered == false && free.planButton == nil, "the switch off (or an older daemon): no Upgrade on Free")
    let offered = try StatusCoding.decoder().decode(AccountStatus.self, from: Data("""
    {"available":true,"signed_in":true,"plan":{"name":"free"},"upgrade_offered":true}
    """.utf8))
    check(offered.planButton == .upgrade, "the switch on: Upgrade on Free")
    var paidAccount = offered
    paidAccount.plan = paid
    check(paidAccount.planButton == .managePlan, "Manage plan on Paid")
    paidAccount.upgradeOffered = false
    check(paidAccount.planButton == .managePlan, "Manage plan doesn't wait for the switch")
    var signedOut = offered
    signedOut.signedIn = false
    check(signedOut.planButton == nil, "no plan button when signed out")
    check(AccountStatus(available: true, signedIn: true, upgradeOffered: true).planButton == nil, "no plan button before the plan is read")
    // The plan row: with Upgrade on Free while offered, and always on Paid with Manage plan.
    check(free.showsPlanRow == false && offered.showsPlanRow, "the Free plan row only while the Paid plan is offered")
    check(paidAccount.showsPlanRow, "a Paid account always sees its plan row")
    // The Relay switch: while the Paid plan is offered, and always for a Paid account.
    check(offered.showsRelaySwitch && !free.showsRelaySwitch, "the Relay switch follows the offer on Free")
    check(paidAccount.showsRelaySwitch, "stopping sales doesn't take the Relay switch from a Paid account")
    var paidSignedOut = paidAccount
    paidSignedOut.signedIn = false
    check(!paidSignedOut.showsRelaySwitch, "signed out, no Relay switch")

    // The daemon's answers to /v1/account/upgrade and /v1/account/manage-plan.
    let answer = { (code: Int, body: String) in PlanPageAnswer(code: code, data: Data(body.utf8)) }
    check(answer(200, #"{"url":"https://checkout.stripe.com/c/pay/cs_test_1"}"#) == .open(URL(string: "https://checkout.stripe.com/c/pay/cs_test_1")!), "a URL to open")
    check(answer(200, #"{"accepted":true}"#) == .failed(nil), "200 without a URL is a failure")
    check(answer(409, #"{"accepted":false,"message":"the service refused: already_paid","reason":"already_paid"}"#) == .conflict("already_paid"), "already paid")
    check(answer(409, #"{"accepted":false,"message":"…","reason":"no_subscription"}"#) == .conflict("no_subscription"), "no subscription")
    check(answer(404, #"{"accepted":false,"message":"the plan isn't offered here"}"#) == .notOffered, "not offered")
    check(answer(401, #"{"accepted":false,"message":"not signed in"}"#) == .notSignedIn, "not signed in")
    check(answer(502, #"{"accepted":false,"message":"the service couldn't be reached"}"#) == .failed("the service couldn't be reached"), "another failure keeps its message")
    check(answer(404, "") == .notOffered, "an older daemon without the route: not offered")
} catch {
    check(false, "status decoding threw: \(error)")
}

// 1b. Firmware package: found even inside an extra zip folder; magic numbers checked; build.txt wins over the image's version string.
do {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent("selftest-fw-\(UUID().uuidString)")
    let nested = root.appendingPathComponent("firmware")
    try FileManager.default.createDirectory(at: nested, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: root) }
    func write(_ name: String, _ bytes: [UInt8]) throws { try Data(bytes).write(to: nested.appendingPathComponent(name)) }
    var app = [UInt8](repeating: 0, count: 0x60)
    app[0] = 0xE9
    app[0x20...0x23] = [0x32, 0x54, 0xCD, 0xAB]
    for (i, c) in "v9.9.9-dirty".utf8.enumerated() { app[0x30 + i] = c }
    try write(FirmwarePackage.bootloaderName, [0xE9, 0x03, 0x02, 0x4F])
    try write(FirmwarePackage.partitionTableName, [0xAA, 0x50, 0x01, 0x02])
    try write(FirmwarePackage.appName, app)
    let bare = try FirmwarePackage.inspect(directory: root)
    check(bare.build == "v9.9.9-dirty", "without build.txt the image version is used: \(bare.build)")
    try Data("abc1234 2026-09-22 10:00\n".utf8).write(to: nested.appendingPathComponent(FirmwarePackage.buildName))
    let stamped = try FirmwarePackage.inspect(directory: root)
    check(stamped.build == "abc1234 2026-09-22 10:00", "build.txt wins: \(stamped.build)")
    check(stamped.version == nil, "without version.txt there is no version")
    try Data("0.3.0\n".utf8).write(to: nested.appendingPathComponent(FirmwarePackage.versionName))
    let versioned = try FirmwarePackage.inspect(directory: root)
    check(versioned.version == "0.3.0", "version.txt is read: \(versioned.version ?? "nil")")
    check(stamped.app.lastPathComponent == FirmwarePackage.appName, "finds the app image in a subdirectory")
    try write(FirmwarePackage.partitionTableName, [0x00, 0x00])
    do {
        _ = try FirmwarePackage.inspect(directory: root)
        check(false, "a bad partition table is rejected")
    } catch let failure as FirmwarePackage.Failure {
        check(failure == .notAnImage(FirmwarePackage.partitionTableName), "a bad partition table names itself: \(failure)")
    }
    try FileManager.default.removeItem(at: nested.appendingPathComponent(FirmwarePackage.appName))
    do {
        _ = try FirmwarePackage.inspect(directory: root)
        check(false, "a missing app image is rejected")
    } catch let failure as FirmwarePackage.Failure {
        check(failure == .missing(FirmwarePackage.appName), "a missing app image reports the missing file: \(failure)")
    }
} catch {
    check(false, "status decoding threw: \(error)")
}

// 2. Hook config merge: others' hooks untouched, old Python entries replaced, clean after removal.
let existing: [String: Any] = [
    "hooks": [
        "PreToolUse": [["matcher": "Bash", "hooks": [["type": "command", "command": "'/Users/x/.codex/hooks/rtk-rewrite.sh'"]]]],
        "Stop": [["hooks": [["type": "command", "command": "/usr/bin/python3 /old/codex-hook.py", "timeout": 2]]]],
    ],
    "model": "gpt-5",
]
let binary = "/Users/x/Library/Application Support/VibeBuddy/bin/vibebuddy-hook"
let installed = HookConfig.install(into: existing, agent: .codex, binary: binary)
check(HookConfig.isInstalled(in: installed, agent: .codex, binary: binary), "detected as installed after install")
check(!HookConfig.isInstalled(in: existing, agent: .codex, binary: binary), "detected as not installed before install")
check((installed["model"] as? String) == "gpt-5", "other keys are kept")
let installedHooks = installed["hooks"] as! [String: Any]
let preToolUse = installedHooks["PreToolUse"] as! [[String: Any]]
check(preToolUse.count == 1 && (preToolUse[0]["matcher"] as? String) == "Bash", "someone else's PreToolUse is untouched (it is not in the Codex event list)")
let stop = installedHooks["Stop"] as! [[String: Any]]
let stopCommands = stop.flatMap { ($0["hooks"] as! [[String: Any]]).map { $0["command"] as! String } }
check(stopCommands == ["\"\(binary)\" codex"], "the old Python entry is replaced: \(stopCommands)")
check(HookAgent.codex.events.allSatisfy { installedHooks[$0] != nil }, "all six events are present")
let removed = HookConfig.removed(from: installed)
let removedHooks = removed["hooks"] as! [String: Any]
check(removedHooks.keys.sorted() == ["PreToolUse"], "after removal only other hooks remain: \(removedHooks.keys.sorted())")
let diff = HookConfig.describeChange(from: existing, to: installed, agent: .codex)
check(diff.contains("- Stop: /usr/bin/python3 /old/codex-hook.py") && diff.contains("+ Stop: \"\(binary)\" codex"), "change description: \(diff)")
check(HookAgent.claude.events.count == 8, "Claude has eight events")
check(HookAgent.opencode.ownsFile && HookAgent.copilot.ownsFile && HookAgent.pi.ownsFile && !HookAgent.codex.ownsFile, "OpenCode, Copilot and Pi get a file of their own")
check(!HookAgent.antigravity.ownsFile && HookAgent.antigravity.ownedKey == "vibebuddy" && HookAgent.antigravity.events.isEmpty, "Antigravity gets a key of its own")
let antigravityBefore: [String: Any] = ["my-linter": ["PostToolUse": [["matcher": "run_command"]]]]
let antigravityAfter = HookConfig.settingKey("vibebuddy", in: antigravityBefore, to: ["Stop": [["command": "x"]]])
check(antigravityAfter["my-linter"] != nil && antigravityAfter["vibebuddy"] != nil, "setting our key keeps the user's hooks")
check(HookConfig.settingKey("vibebuddy", in: antigravityAfter, to: nil).keys.sorted() == ["my-linter"], "removing our key leaves only the user's hooks")
check(HookConfig.describeOwnedKey("vibebuddy", from: antigravityBefore, to: antigravityAfter).first == "+ {", "setting our key shows it whole")
check(HookConfig.describeOwnedKey("vibebuddy", from: antigravityBefore, to: antigravityBefore).isEmpty, "an unchanged key needs no write")
check(HookConfig.describeOwnedFile(from: nil, to: "a\nb\n") == ["+ a", "+ b"], "writing an owned file shows every line")
check(HookConfig.describeOwnedFile(from: "a\n", to: nil) == ["- a"], "removing an owned file shows what goes")
check(HookConfig.describeOwnedFile(from: "a\n", to: "a\n").isEmpty, "an unchanged owned file needs no write")
// Codex trust hint: warn only if the config is newer than the last event; no verdict without events; no warning if the file time is unreadable.
let earlier = Date(timeIntervalSince1970: 1_000)
let later = Date(timeIntervalSince1970: 2_000)
check(HookConfig.codexTrustHint(configModifiedAt: later, lastEvent: nil) == .waitingFirstEvent, "no event yet: waiting")
check(HookConfig.codexTrustHint(configModifiedAt: later, lastEvent: earlier) == .changedSinceLastEvent(later), "config newer than the last event: needs re-trust")
check(HookConfig.codexTrustHint(configModifiedAt: earlier, lastEvent: later) == .trusted, "event received after the change: running")
check(HookConfig.codexTrustHint(configModifiedAt: nil, lastEvent: later) == .trusted, "no alarm when the file time is unreadable")
// Codex trust: untrusted only when none of our entries has a trusted_hash in config.toml.
let hooksPath = "/Users/x/.codex/hooks.json"
let trustsNone = { (config: String) in HookConfig.codexTrustsNone(hooks: installed, config: config, hooksPath: hooksPath, binary: binary) }
let otherTool = "[features]\nhooks = true\n\n[hooks.state.\"omo@x:hooks/a.json:stop:0:0\"]\ntrusted_hash = \"sha256:aa\"\n"
check(trustsNone(""), "no hook state at all: not trusted")
check(trustsNone(otherTool), "only another tool's hooks trusted: not trusted")
check(!trustsNone(otherTool + "\n[hooks.state.\"\(hooksPath):stop:0:0\"]\ntrusted_hash = \"sha256:bb\"\n"), "one of ours trusted")
check(!trustsNone("[hooks.state.'\(hooksPath):user_prompt_submit:0:0']\ntrusted_hash = 'sha256:cc'\n"), "a literal-string key counts")
check(!trustsNone("bypass_hook_trust = true\n"), "bypass_hook_trust turns the check off")
check(trustsNone("[profiles.x]\nbypass_hook_trust = true\n"), "only the top-level bypass counts")
check(!HookConfig.codexTrustsNone(hooks: existing, config: "", hooksPath: hooksPath, binary: binary), "nothing of ours: nothing to trust")

// 3. Voice pack parsing.
var pack = Data(count: 256)
pack.replaceSubrange(0..<4, with: Data("VBVP".utf8))
pack.replaceSubrange(16..<23, with: Data("hsiaoyu".utf8))
var offset = 256
for index in 0..<5 {
    let length = 10 * (index + 1)
    for (i, byte) in withUnsafeBytes(of: UInt32(offset).littleEndian, Array.init).enumerated() { pack[48 + index * 4 + i] = byte }
    for (i, byte) in withUnsafeBytes(of: UInt32(length).littleEndian, Array.init).enumerated() { pack[68 + index * 4 + i] = byte }
    offset += length
}
pack.append(Data(repeating: 1, count: 150))
if let parsed = VoicePack(data: pack) {
    check(parsed.voiceID == "hsiaoyu", "voice id")
    check(parsed.clips[4] == (256 + 100)..<(256 + 150), "fifth clip range")
    check(parsed.previewPCM().count == 150 + 4 * 28_800, "preview length \(parsed.previewPCM().count)")
} else {
    check(false, "voice pack parses")
}
check(VoicePack(data: Data("garbage".utf8)) == nil, "garbage is not a voice pack")

// A Character pack: a 1024-byte header; needs input has one line of 4 samples, done one of 3.
var character = Data(count: 1024)
character.replaceSubrange(0..<4, with: Data("VBCP".utf8))
character.replaceSubrange(16..<22, with: Data("sample".utf8))
character[52] = 1
character[53] = 12
character[54] = 2
character[58] = 1 // needs input: first line 0, one line
character[60] = 1; character[62] = 1 // done: first line 1, one line
for (line, (offset, samples)) in [(1024, 4), (1026, 3)].enumerated() {
    for (i, byte) in withUnsafeBytes(of: UInt32(offset).littleEndian, Array.init).enumerated() { character[128 + line * 8 + i] = byte }
    for (i, byte) in withUnsafeBytes(of: UInt32(samples).littleEndian, Array.init).enumerated() { character[132 + line * 8 + i] = byte }
}
character.append(Data([0x77, 0x77, 0x07, 0x00]))
if let parsed = VoicePack(data: character) {
    check(parsed.voiceID == "sample" && parsed.isCharacter, "character id")
    check(parsed.previewLines.count == 2, "a preview line per ordinary occasion with a pool")
    // 4 and 3 samples at 16 kHz become 6 and 5 stereo frames at 24 kHz, with a 300 ms gap between.
    check(parsed.previewPCM().count == (6 + 5) * 4 + 28_800, "character preview length \(parsed.previewPCM().count)")
} else {
    check(false, "character pack parses")
}

// A look from a drawing: a white background with an orange figure (a 20 × 60 block) and white eyes inside.
var drawing = [UInt8](repeating: 255, count: 100 * 100 * 4)
for y in 20..<80 {
    for x in 40..<60 {
        let at = (y * 100 + x) * 4
        let eye = y == 30 && (x == 45 || x == 54)
        drawing[at] = eye ? 255 : 250; drawing[at + 1] = eye ? 255 : 120; drawing[at + 2] = eye ? 255 : 20
    }
}
if let look = try? LookBuilder.build([RGBAImage(width: 100, height: 100, pixels: drawing)]) {
    check(look.count == 8 + 32 + 4 * 1536 && look.prefix(4) == Data("LOOK".utf8), "look size and magic")
    // The figure is 60 tall, the cell 64: rows 4 to 63, bottom-aligned; the top rows stay transparent.
    check(look[40] == 0 && look[40 + 4 * 24 + 12] != 0, "a transparent top, the figure from row 4")
    // White eyes inside the figure survive the background removal: some index other than the orange.
    let frame = look[40..<(40 + 1536)]
    check(Set(frame.flatMap { [$0 & 15, $0 >> 4] }).count >= 3, "transparent, orange and white")
    if let base = VoicePack(data: character), let worn = base.withLook(look, id: "mine"), let parsed = VoicePack(data: worn) {
        check(parsed.voiceID == "mine" && worn[4] == 2, "a version 2 pack under the new id")
        let offset = VoicePack.u32(worn, 1008), length = VoicePack.u32(worn, 1012)
        check(offset % 4 == 0 && worn.subdata(in: offset..<(offset + length)) == look, "the look sits word-aligned after the lines")
        check(VoicePack.u32(worn, 1020) == Int(CRC32.of(worn.prefix(1020))), "header CRC")
        check(VoicePack.u32(worn, 12) == Int(CRC32.of(worn.suffix(from: 1024))), "payload CRC")
        check(parsed.previewLines.count == base.previewLines.count, "the lines are borrowed as they were")
        check(parsed.look == look, "the pack hands its look back")
        let frames = LookBuilder.frames(of: look)
        check(frames?.count == 4 && frames?[0].pixel(0, 0).3 == 0 && frames?[0].pixel(24, 40).3 == 255, "a look decodes to four frames")
        check(base.withLook(look, id: String(repeating: "x", count: 32)) == nil, "an id too long for the header")
    } else {
        check(false, "a Character pack takes a look")
    }
} else {
    check(false, "a look builds from one drawing")
}
// A sheet: four figures in one image, as image tools often draw them, become the four frames in reading order.
func sheet(_ figures: [(x: Int, y: Int, w: Int, h: Int, rgb: (UInt8, UInt8, UInt8))]) -> RGBAImage {
    var pixels = [UInt8](repeating: 255, count: 200 * 200 * 4)
    for figure in figures {
        for y in figure.y..<(figure.y + figure.h) {
            for x in figure.x..<(figure.x + figure.w) {
                let at = (y * 200 + x) * 4
                (pixels[at], pixels[at + 1], pixels[at + 2]) = figure.rgb
            }
        }
    }
    return RGBAImage(width: 200, height: 200, pixels: pixels)
}
let four = sheet([(40, 20, 20, 60, (250, 20, 20)), (140, 20, 20, 60, (20, 200, 20)),
                  (40, 120, 20, 60, (20, 20, 250)), (140, 120, 20, 60, (250, 220, 20))])
if let look = try? LookBuilder.build([four]), let frames = LookBuilder.frames(of: look) {
    let middles = frames.map { $0.pixel(24, 40) }
    check(middles[0].0 > 200 && middles[1].1 > 150 && middles[2].2 > 200 && middles[3].0 > 200 && middles[3].1 > 150,
          "a 2 × 2 sheet gives normal, closed, happy, sad from left to right, top to bottom")
    check(frames[0].pixel(24, 4).3 == 255 && frames[0].pixel(24, 3).3 == 0, "each figure of a sheet is drawn full height")
} else {
    check(false, "a look builds from a sheet")
}
// A loose speck beside one figure doesn't make a sheet.
if let look = try? LookBuilder.build([sheet([(40, 20, 20, 160, (250, 20, 20)), (150, 30, 4, 4, (250, 20, 20))])]),
   let frames = LookBuilder.frames(of: look) {
    check(frames[0] == frames[1], "one figure and a speck stay one figure")
} else {
    check(false, "a look builds from a figure with a speck")
}
check(CRC32.of(Data("123456789".utf8)) == 0xCBF4_3926, "CRC32 as in zlib")

// The app lays a pack out byte for byte as tools/character_pack.py does: rebuilding a shipped pack
// from its own pools gives it back unchanged.
for id in ["ada", "wanwanxiaohe"] {
    if let data = try? Data(contentsOf: URL(fileURLWithPath: "characters/\(id)/pack.bin")), let pack = VoicePack(data: data), let pools = pack.pools {
        check(VoicePack.build(id: pack.voiceID, pools: pools, look: pack.look) == data, "\(id): rebuilt byte for byte")
    }
}

// Each voice a made Character can speak with has a preview in the app, for the voice picker's play button: its preset's
// pack, the robot's for Jessica.
if let tsv = try? String(contentsOfFile: "characters/voices.tsv", encoding: .utf8) {
    let ids = tsv.split(separator: "\n").filter { !$0.hasPrefix("#") && !$0.isEmpty }.map { String($0.split(separator: "\t")[0]) }
    check(ids.count >= 8, "voices.tsv read")
    for id in ids {
        let voice = CharacterVoice(id: id, provider: "", voice: "", language: "", gender: "", name: "")
        let pack = (try? Data(contentsOf: URL(fileURLWithPath: "characters/\(voice.previewID)/pack.bin"))).flatMap(VoicePack.init(data:))
        check(pack.map { !$0.previewPCM().isEmpty } ?? false, "\(id): a preset preview")
    }
} else {
    check(false, "voices.tsv read")
}

// A form of address: the variant's lines replace the first lines of each pool, the rest stay.
if let base = VoicePack(data: character), let pools = base.pools {
    check(pools.count == 12 && pools[0].count == 1 && pools[1].count == 1 && pools[1][0].samples == 3, "pools read back")
    let variantPools: [[(audio: Data, samples: Int)]] = [[(Data([0x11, 0x22, 0x33]), 6)], [], []]
    if let variantData = VoicePack.build(id: "sample", pools: variantPools, look: nil), let variant = VoicePack(data: variantData),
       let addressed = base.withAddress(variant).flatMap(VoicePack.init(data:)), let after = addressed.pools {
        check(after[0][0].audio == Data([0x11, 0x22, 0x33]) && after[0][0].samples == 6, "the needs-input line is the variant's")
        check(after[1][0].audio == pools[1][0].audio, "the done line is untouched")
        check(addressed.voiceID == "sample" && addressed.look == base.look, "same id, same look")
        check(VoicePack.u32(addressed.data, 12) == Int(CRC32.of(addressed.data.suffix(from: 1024))), "payload CRC after recomposing")
    } else {
        check(false, "a pack takes a form of address")
    }
} else {
    check(false, "pools of a Character pack")
}

// Making a Character: the lines as edited, whether it can start, and the pack the App writes.
let lines = [CharacterLine(occasion: "done", text: "Done, {address}."), CharacterLine(occasion: "done", text: "Nice."), CharacterLine(occasion: "failed", text: "Oops.")]
check(CharacterDraft.problem(name: "Owl", lines: lines, occasions: ["done", "failed"]) == nil, "lines with {address} can be made")
check(CharacterDraft.canRemove(0, from: lines) && !CharacterDraft.canRemove(2, from: lines) && !CharacterDraft.canRemove(3, from: lines), "the last line of an occasion stays")
check(CharacterDraft.problem(name: "Owl", lines: Array(lines.prefix(2)), occasions: ["done", "failed"]) != nil, "an occasion without a line")
check(CharacterDraft.problem(name: "  ", lines: lines, occasions: ["done"]) != nil, "no name")
check(CharacterDraft.problem(name: String(repeating: "x", count: 65), lines: lines, occasions: ["done"]) != nil, "a name too long")
for bad in [" ", "Two\nrows", "Hey {adress}.", String(repeating: "x", count: 1001)] {
    let edited = [CharacterLine(occasion: "done", text: bad)] + lines
    check(CharacterDraft.problem(name: "Owl", lines: edited, occasions: ["done", "failed"]) != nil, "a bad line: \(bad.prefix(20))")
}
check(CharacterDraft.problem(name: "Owl", lines: Array(repeating: lines[1], count: 111) + [lines[2]], occasions: ["done"]) != nil, "too many lines")
let eleven = CharacterVoice(id: "luna", provider: "elevenlabs", voice: "g", language: "en", gender: "female", name: "Luna")
let volc = CharacterVoice(id: "wanwanxiaohe", provider: "volc", voice: "z", language: "zh", gender: "female", name: "Xiaohe")
let ownEleven = VoiceKeysStatus(elevenlabs: .init(set: true), volc: .init(set: true, refused: true))
let signedIn = AccountStatus(available: true, signedIn: true)
check(MakingReadiness.of(eleven, keys: ownEleven, account: nil) == .ownKey, "an own key for the voice's provider is enough")
let signedInOffered = AccountStatus(available: true, signedIn: true, upgradeOffered: true)
check(MakingReadiness.of(volc, keys: ownEleven, account: signedInOffered) == .paidPlan, "a refused key doesn't count: VibeBuddy's voices, on the Paid plan when it is offered")
check(MakingReadiness.of(volc, keys: ownEleven, account: signedIn) == .ownKeyOnly, "and only an own key when it isn't")
check(MakingReadiness.of(eleven, keys: nil, account: AccountStatus(available: true, signedIn: false)) == .ownKeyOnly, "signed out and no key: the daemon says not offered")
check(MakingReadiness.of(volc, keys: nil, account: signedIn) == .retired && !MakingReadiness.retired.canStart, "Volcano Engine's voices without a key for it: pick another voice")
check(MakingReadiness.of(volc, keys: nil, account: signedInOffered) == .retired, "retired comes before the Paid plan")
check(MakingReadiness.of(eleven, keys: nil, account: nil) == .ownKeyOnly && !MakingReadiness.ownKeyOnly.canStart, "no service and no key")
let mine = CharacterVoice(id: "own-1a2b3c4d", provider: "volc", voice: "S_me", language: "", gender: "", name: "Me", own: true)
check(MakingReadiness.of(mine, keys: ownEleven, account: signedIn) == .ownKeyOnly, "a voice of the user's own needs their own key, not the Paid plan")
check(MakingReadiness.of(mine, keys: VoiceKeysStatus(elevenlabs: .init(set: false), volc: .init(set: true)), account: nil) == .ownKey, "and their own key is enough")
let madePools: [[(audio: Data, samples: Int)]] = [[(Data([1, 2]), 4), (Data([3]), 2)], [(Data([4]), 2)], []]
if let pack = VoicePack.build(id: "night-owl-1a2b3c4d", pools: madePools, look: nil),
   let variant = VoicePack.build(id: "night-owl-1a2b3c4d", pools: [[(Data([9, 9]), 3)], [], []], look: nil),
   let look = try? LookBuilder.build([RGBAImage(width: 100, height: 100, pixels: drawing)]) {
    let written = VoicePack.made(pack, variant: variant, look: look, id: "night-owl-1a2b3c4d").flatMap(VoicePack.init(data:))
    check(written?.voiceID == "night-owl-1a2b3c4d" && written?.look == look && written?.data[4] == 2, "a made Character keeps its id and wears the look")
    check(written?.pools?[0].map(\.audio) == [Data([9, 9]), Data([3])] && written?.pools?[1].first?.audio == Data([4]), "its form of address takes the plain line's place")
    let plain = VoicePack.made(pack, variant: nil, look: nil, id: "night-owl-1a2b3c4d").flatMap(VoicePack.init(data:))
    check(plain?.data == pack, "with no look and no form it is the daemon's pack as it is")
    let renamed = VoicePack.made(pack, variant: nil, look: nil, id: "other-00000000").flatMap(VoicePack.init(data:))
    check(renamed?.voiceID == "other-00000000", "the id written is the made Character's, whatever the pack said")
    check(VoicePack.made(Data("not a pack".utf8), variant: nil, look: nil, id: "x") == nil, "not a pack")
} else {
    check(false, "a made Character's pack builds")
}

// 4. Voice catalog: every entry has a language, and the picker puts the UI language first.
let catalog = VoiceCatalogEntry.all
check(Set(catalog.map(\.id)).count == catalog.count, "voice ids are unique")
check(catalog.contains { $0.language == .en } && catalog.contains { $0.language == .zh }, "catalog has voices in both languages")
let englishFirst = VoiceCatalogEntry.sorted(catalog, preferring: .en)
check(englishFirst.first?.language == .en && englishFirst.count == catalog.count, "English UI lists English voices first")
check(VoiceCatalogEntry.sorted(catalog, preferring: .zh).first?.id == "wanwanxiaohe", "Chinese UI keeps catalog order")

// 5. Switching the UI language suggests a voice only when the box speaks the other language.
check(VoiceCatalogEntry.language(ofVoice: "builtin") == .en, "the built-in voice is English")
check(VoiceCatalogEntry.language(ofVoice: "hsiaoyu") == nil, "an unknown voice has no language")
check(VoiceCatalogEntry.switchSuggestion(boxVoice: "builtin", to: .zh, bundled: catalog)?.id == "wanwanxiaohe", "English box, Chinese UI: suggest the first Chinese voice")
check(VoiceCatalogEntry.switchSuggestion(boxVoice: "wanwanxiaohe", to: .en, bundled: catalog)?.id == "ada", "Chinese box, English UI: suggest Ada")
check(VoiceCatalogEntry.switchSuggestion(boxVoice: "ada", to: .en, bundled: catalog) == nil, "the box already speaks the UI language")
check(VoiceCatalogEntry.switchSuggestion(boxVoice: "hsiaoyu", to: .zh, bundled: catalog) == nil, "unknown box voice: don't guess")
check(VoiceCatalogEntry.switchSuggestion(boxVoice: "builtin", to: .zh, bundled: catalog.filter { $0.language == .en }) == nil, "no Chinese pack bundled: nothing to offer")
check(VoiceCatalogEntry.switchSuggestion(boxVoice: "wanwanxiaohe", to: .en, bundled: catalog.filter { $0.id == "luna" })?.id == "luna", "skip Characters this build doesn't ship")

// "Report a problem" opens a new issue with the versions in its body, "+" and line breaks intact.
let report = IssueReport.url(summary: "App 0.3.5 (12)\nmacOS 15.1+beta")
let reportBody = URLComponents(url: report, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "body" }?.value
check(report.absoluteString.hasPrefix("https://github.com/second-state/vibebuddy/issues/new?body="), "report: a new issue on GitHub")
check(reportBody?.contains("App 0.3.5 (12)\nmacOS 15.1+beta") == true && !report.absoluteString.contains("+"), "report: the versions survive the URL")

// Exported diagnostics leave out what is the user's own; the same log and result as desktop/src/redaction.rs.
let privateLog = [
    "INFO x: \u{1B}[3mdevice message\u{1B}[0m TITLE CC:SECRET PLAN\n",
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
].joined()
let redactedLog = [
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
].joined()
check(LogRedaction.redact(privateLog, home: "/Users/ann") == redactedLog, "diagnostics: titles, names, keys and folders go, the rest stays")

// The bundle's file name moved from "Vibe Buddy.app" to "VibeBuddy.app"; only installed copies follow.
let applications = URL(fileURLWithPath: "/Applications")
let oldBundle = applications.appendingPathComponent(BundleName.old)
let newBundle = applications.appendingPathComponent(BundleName.current)
check(BundleName.step(for: oldBundle, exists: { _ in false }) == .rename(to: newBundle), "bundle: an old copy alone is renamed")
check(BundleName.step(for: oldBundle, exists: { $0 == newBundle }) == .replaceWith(newBundle), "bundle: an old copy gives way to a new one")
check(BundleName.step(for: newBundle, exists: { $0 == oldBundle }) == .removeOld(oldBundle), "bundle: a new copy removes the old one")
check(BundleName.step(for: newBundle, exists: { _ in false }) == .none, "bundle: a new copy alone stays")
let devBuild = URL(fileURLWithPath: "/Users/me/vibe-buddy/app/build").appendingPathComponent(BundleName.old)
check(BundleName.step(for: devBuild, exists: { _ in false }) == .none, "bundle: a build outside Applications is left alone")

// 6. The resident session's info and history, as the daemon writes them (the Conversation tab).
do {
    let info = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"thread_id":null}"#.utf8))
    check(info.enabled && info.threadId == nil && info.revision == nil, "resident info decodes, without a revision from an older daemon")
    let revised = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"revision":7,"thread_id":"t1"}"#.utf8))
    check(revised.revision == 7 && revised.threadId == "t1" && revised.problem == nil, "resident info carries its revision")
    let switchedOff = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":false,"forced":false,"thread_id":null}"#.utf8))
    check(!switchedOff.enabled && switchedOff.forced == false && info.forced == nil, "resident info says whether the variable forces voice on; an older daemon doesn't")
    let missing = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"problem":"codex_missing","ready":false,"revision":0,"thread_id":null}"#.utf8))
    check(missing.problem == .codexMissing, "resident info says Codex is missing")
    let loggedOut = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"problem":"codex_logged_out","ready":false,"revision":0,"thread_id":null}"#.utf8))
    check(loggedOut.problem == .codexLoggedOut, "resident info says Codex is logged out")
    let link = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"problem":"codex_auth_link_unavailable","ready":false,"revision":0,"thread_id":null}"#.utf8))
    check(link.problem == .codexAuthLinkUnavailable, "resident info distinguishes a failed auth link from a logged-out account")
    let later = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"problem":"something_new","ready":false,"revision":0,"thread_id":null}"#.utf8))
    check(later.problem == .other("something_new"), "an unknown problem still decodes")
    check(later.brainSetting == nil && later.anthropicKeySet == nil, "an older daemon has no brain setting")
    let claude = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"problem":null,"ready":true,"revision":3,"thread_id":"s1","brain":"claude","brain_setting":"auto","anthropic_key_set":true}"#.utf8))
    check(claude.brain == "claude" && claude.brainSetting == .auto && claude.anthropicKeySet == true, "resident info says Claude Code answers")
    let noKey = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"problem":"anthropic_key_missing","ready":false,"revision":0,"thread_id":null,"brain":null,"brain_setting":"claude","anthropic_key_set":false}"#.utf8))
    check(noKey.problem == .anthropicKeyMissing && noKey.brainSetting == .claude, "resident info says the Anthropic API key is missing")
    let noClaude = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"problem":"claude_missing","brain_setting":"something_new"}"#.utf8))
    check(noClaude.problem == .claudeMissing && noClaude.brainSetting == nil, "resident info says Claude Code is missing; an unknown setting is nil")
    check(claude.voiceOff == nil && claude.voiceOffNote == nil, "an older daemon says nothing about voice being off")
    let bridge = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"problem":null,"ready":true,"voice_off":"bridge_firmware"}"#.utf8))
    check(bridge.voiceOff == "bridge_firmware" && bridge.voiceOffNote?.contains("UART bridge") == true, "resident info says the bridge's firmware can't carry voice")
    let unknownOff = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"voice_off":"something_new"}"#.utf8))
    check(unknownOff.voiceOffNote == nil, "a reason this App doesn't know says nothing")
    let ownKey = try StatusCoding.decoder().decode(ResidentInfo.self, from: Data(#"{"enabled":true,"voice_off":"own_key"}"#.utf8))
    check(ownKey.voiceOffNote?.contains("General page") == true, "resident info says voice commands need the user's own Groq key")
    let keys = try StatusCoding.decoder().decode(VoiceKeysStatus.self, from: Data(#"{"elevenlabs":{"set":true,"refused":false},"volc":{"set":false,"refused":false},"groq":{"set":true,"refused":true}}"#.utf8))
    check(keys.groq == .init(set: true, refused: true), "the status says whether a Groq key is set and refused")
    let older = try StatusCoding.decoder().decode(VoiceKeysStatus.self, from: Data(#"{"elevenlabs":{"set":false,"refused":false},"volc":{"set":false,"refused":false}}"#.utf8))
    check(older.groq == nil, "a daemon before Groq keys says nothing about one")
    check(older.recognition == nil && older.synthesis == nil, "a daemon before speech servers says nothing about them")
    let servers = try StatusCoding.decoder().decode(VoiceKeysStatus.self, from: Data(#"{"elevenlabs":{"set":false,"refused":false},"volc":{"set":false,"refused":false},"recognition":{"set":false,"refused":false},"synthesis":{"set":true,"refused":true,"url":"http://127.0.0.1:8880/v1","model":"kokoro","voice":"af_sky"}}"#.utf8))
    check(servers.recognition == .init(set: false) && servers.synthesis?.refused == true, "the status says which speech servers are set and refused")
    check(servers.synthesis?.summary == "kokoro · af_sky · http://127.0.0.1:8880/v1", "a speech server is summed up without its key")
    check(older.qwen == nil, "a daemon before Qwen says nothing about it")
    let qwen = try StatusCoding.decoder().decode(VoiceKeysStatus.self, from: Data(#"{"elevenlabs":{"set":false,"refused":false},"volc":{"set":false,"refused":false},"qwen":{"set":true,"refused":true,"region":"international","voice":"a","voices":["a","b"]}}"#.utf8)).qwen
    check(qwen?.key == .init(set: true, refused: true) && qwen?.region == "international" && qwen?.voices == ["a", "b"], "the status says how Qwen is set")
    let catalog = try JSONDecoder().decode([CharacterVoice].self, from: Data(#"[{"id":"ada","provider":"elevenlabs","voice":"t","language":"en","gender":"female","name":"Ada","own":false},{"id":"wanwanxiaohe","provider":"volc","voice":"z","language":"zh","gender":"female","name":"Xiaohe","own":false}]"#.utf8))
    check(VoiceKeysStatus.offered(catalog, keys: older).map(\.id) == ["ada"], "Volcano Engine voices aren't offered without a key for it")
    check(VoiceKeysStatus.offered(catalog, keys: older, kept: "wanwanxiaohe").count == 2, "a Volcano Engine voice already chosen stays")
    check(VoiceKeysStatus.offered(catalog, keys: VoiceKeysStatus(elevenlabs: .init(set: false), volc: .init(set: true))).count == 2, "a user with a Volcano Engine key still sees its voices")
    let history = try StatusCoding.decoder().decode(ResidentHistory.self, from: Data(#"{"exchanges":[{"replies":["现在没有 Agent 在工作。"],"said":"现在有几个agent在工作呀"},{"replies":["a","b"],"said":"two","at":"2026-10-29T03:05:00Z"}],"thread_id":"t1"}"#.utf8))
    check(history.threadId == "t1" && history.exchanges.count == 2, "resident history decodes")
    check(history.exchanges.last == ResidentExchange(said: "two", replies: ["a", "b"], at: Date(timeIntervalSince1970: 1_793_243_100)), "exchanges keep their order, every reply and when")
    check(history.exchanges.first?.at == nil, "an exchange without a time decodes")
} catch {
    check(false, "resident JSON fails to decode: \(error)")
}

// 7. korekore (ADR-0021): the sprites scaled whole times as drawn.
do {
    let kore = KorekoreSprites.koreNormal
    check(kore.width == 20 && kore.height == 18 && kore.pixels.count == 360, "Kore is 20 x 18")
    let rgba = kore.rgba(scale: 3)
    let at = { (x: Int, y: Int) in Array(rgba[(y * 60 + x) * 4..<(y * 60 + x) * 4 + 4]) }
    check(rgba.count == 60 * 54 * 4, "scale 3 triples both sides")
    check(at(12, 0) == [0xF0, 0x58, 0x7F, 0xFF] && at(14, 2) == [0xF0, 0x58, 0x7F, 0xFF], "the pink key covers 3 x 3")
    check(at(0, 0) == [0, 0, 0, 0], "transparent stays transparent")
    let tag = KorekoreSprites.tagYourVibebuddy.rgba(scale: 1, tint: 0xE2466F)
    check(stride(from: 0, to: tag.count, by: 4).allSatisfy { tag[$0 + 3] == 0 || Array(tag[$0..<$0 + 4]) == [0xE2, 0x46, 0x6F, 0xFF] }, "a tint recolours what is drawn")
    check(KorekoreSprites.all.values.allSatisfy { s in s.pixels.count == s.width * s.height && s.pixels.allSatisfy { Int($0) <= s.palette.count } }, "every sprite is whole")
}

// 8. korekore's picture of the box (ADR-0021), drawn from the status's Activities.
do {
    let json = #"""
    {"daemon":{"build":"x"},"device":{"connected":true,"bridge":false,"mode":"duty","network":true},
     "today":{"done":7,"asks":3,"busy_seconds":15120},"hooks":{},"config":{"notify_link":true},
     "activities":[{"agent":"codex","title":"CX:Review changes","project":"vibebuddy","state":"needs_input","host":"app","state_for_s":3,"last_event_s":3},
                   {"agent":"claude-code","title":"CC:Add Chinese","state":"working","host":"none","state_for_s":9,"last_event_s":9},
                   {"agent":"github-actions","title":"CI:App tests","state":"working","host":"github","state_for_s":1,"last_event_s":1},
                   {"agent":"pi","title":"PI:Older","state":"working","host":"none","state_for_s":1,"last_event_s":1}]}
    """#
    let status = try StatusCoding.decoder().decode(Status.self, from: Data(json.utf8))
    check(status.activities?.count == 4, "activities decode")
    let picture = BoxPicture.derive(status: status, daemonAlive: true)
    check(picture.mood == .input && picture.link == .lan, "an Activity waiting on you makes the box ask; linked over the network")
    check(picture.tickets.map(\.icon) == ["cx", "cc", "ci"] && picture.tickets.first?.title == "Review changes", "the newest three, by tile, without prefix")
    check(BoxPicture.derive(status: status, daemonAlive: false).mood == .noLink, "no daemon, no link")
    var away = status
    away.device.connected = false
    away.device.busy = BoxBusy(owner: "omarchy", reason: "linked")
    check(BoxPicture.derive(status: away, daemonAlive: true).awayWith == "omarchy" && picture.awayWith == nil, "a box with another computer is away, not waiting")
    check(BoxPicture.cardTitle("Fix: the build") == "Fix: the build", "only a short capital prefix is dropped")
    check(BoxPicture.busy(15120) == "4h12m" && BoxPicture.busy(2100) == "35m", "busy time reads 4h12m")
    let old = try StatusCoding.decoder().decode(Status.self, from: Data(sample.utf8))
    check(old.activities == nil && BoxPicture.derive(status: old, daemonAlive: true).mood == .pomodoro, "an older daemon without activities still decodes; its box is in a Pomodoro")
} catch {
    check(false, "korekore status fails to decode: \(error)")
}

if failures > 0 {
    print("\(failures) failure(s)")
    exit(1)
}
print("self-test passed")
