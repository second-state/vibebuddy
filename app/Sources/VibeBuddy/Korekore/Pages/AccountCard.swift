import KorekoreUI
import SwiftUI
import VibeBuddyCore

/// The account (ADR-0018), then speech recognition and spoken replies, at the top of the General page: for each of the
/// two, the ways to pick from, and below only what the picked one needs. The design has no Account page or sidebar
/// tile, so they sit with the other settings.
struct KorekoreAccountCard: View {
    @ObservedObject var model: AppModel
    /// The browser is open on the sign-in page; cleared when the status says signed in.
    @State private var waiting = false
    /// A plan button's request is running: a second click would open a second Checkout.
    @State private var planBusy = false
    /// What the plan row says while the App waits for Stripe to confirm a payment.
    @State private var paying: String?
    /// Reads the account every few seconds after Checkout opens, since the plan changes only when Stripe's payment
    /// reaches the service, which can be after the App comes back.
    @State private var watching: Task<Void, Never>?

    private var account: AccountStatus? { model.status?.account }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Account").font(.rounded(15)).padding(.leading, 4)
            KRows {
                if model.status == nil {
                    row { KNote(String(localized: "The daemon isn't running. Restart it on the Advanced tab.")) }
                } else if let account, account.available {
                    if account.signedIn {
                        signedIn(account)
                    } else {
                        row {
                            KNote(String(localized: "Signing in opens your browser."))
                                .frame(maxWidth: .infinity, alignment: .leading)
                            if waiting { KTag(String(localized: "Waiting for the browser…"), color: Theme.Colors.waitText) }
                            Button(String(localized: "Sign in")) { signIn() }.kButton(.sun)
                        }
                    }
                } else {
                    row { KNote(String(localized: "Signing in isn't available in this version of VibeBuddy.")) }
                }
            }
            // A daemon older than the choices doesn't report them.
            if let status = model.status, let keys = status.voiceKeys, let recognition = status.recognition, let reply = status.replyVoice {
                Text("Speech recognition").font(.rounded(15)).padding(.leading, 4)
                recognitionCard(recognition, keys)
                Text("Spoken replies").font(.rounded(15)).padding(.leading, 4)
                repliesCard(reply, keys)
                // The Character's card has these otherwise.
                if reply.way != "character" {
                    Text("Keys for making characters").font(.rounded(15)).padding(.leading, 4)
                    KRows {
                        row { KNote(String(localized: "Making a character of your own can use these keys. Spoken replies don't use them while another way is picked above.")) }
                        characterKeys(keys)
                    }
                }
            }
        }
        .onChange(of: account?.signedIn) { _ in waiting = false }
        .onDisappear { watching?.cancel(); paying = nil }
        // Reading the plan and the voice credit costs a request to the service, so only when the page is shown.
        .task { if account?.signedIn == true { try? await model.client.refreshAccount() } }
        // Back from Stripe's pages in the browser: read the plan and the voice credit again.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            if account?.signedIn == true { Task { try? await model.client.refreshAccount() } }
        }
    }

    /// What hears voice commands: four ways, and what the picked one needs.
    private func recognitionCard(_ recognition: RecognitionStatus, _ keys: VoiceKeysStatus) -> some View {
        // Our service is left out of a build without it, unless it is what is used.
        let ours = account?.available == true || recognition.choice == "service"
        let ways = (ours ? [("service", String(localized: "VibeBuddy's service"))] : []) + [
            ("groq", "Groq"),
            ("server", String(localized: "Your own server")),
            ("computer", String(localized: "On this computer")),
        ]
        return KRows {
            row { KNote(String(localized: "What turns your voice commands into text. Your recordings go only to the one you pick.")) }
            KDivider()
            waysRow(ways, picked: recognition.choice, pick: recognize)
            KDivider()
            switch recognition.choice {
            case "service":
                row { KNote(String(localized: "VibeBuddy's voice service recognizes your speech and uses your voice credit.")) }
                if account?.signedIn != true {
                    KDivider()
                    row { warning(String(localized: "It needs this computer signed in. Sign in above.")) }
                }
            case "groq":
                row { KNote(String(localized: "Your recordings go straight to Groq with your own key, from console.groq.com, billed to your account there. You don't need to sign in.")) }
                if let groq = keys.groq {
                    KDivider()
                    KorekoreOwnKeyRow(title: "Groq", key: groq,
                                      refused: String(localized: "Groq refused your own key. Voice commands stop until you set another one.")) { key in
                        await saveKey("groq", key)
                    }
                }
            case "server":
                row { KNote(String(localized: "Any speech recognition service that works like OpenAI's, or one running on this computer.")) }
                if let server = keys.recognition {
                    KDivider()
                    KorekoreSpeechServerRow(title: String(localized: "Speech recognition server"), server: server, hasVoice: false,
                                            refused: String(localized: "This server refused the key. Voice commands fail until it takes one: clear it and set it again.")) { server in
                        await saveServer("recognition", server)
                    }
                }
            case "computer":
                modelRow(String(localized: "It needs no key and no sign-in, and your recordings stay here. It downloads about 77 MB once, and understands Chinese and English."), recognition.model)
                if recognition.model.state == "failed" {
                    KDivider()
                    failedRow(String(localized: "Speech recognition isn't ready: \(recognition.model.problem ?? "—")")) { recognize("computer") }
                }
            // One newer than this App.
            default: row { KNote(recognition.choice) }
            }
        }
    }

    /// What speaks the replies: the ways to pick from, and what the picked one needs.
    private func repliesCard(_ reply: ReplyVoiceStatus, _ keys: VoiceKeysStatus) -> some View {
        let ways = [
            ("character", String(localized: "The character's voice")),
            ("server", String(localized: "Your own server")),
            ("qwen", String(localized: "Qwen")),
            ("computer", String(localized: "On this computer")),
        ]
        return KRows {
            row { KNote(String(localized: "What speaks the buddy's replies to your voice commands. Their text goes only to the one you pick. The character's announcements don't change.")) }
            KDivider()
            waysRow(ways, picked: reply.way) { setReplyVoice(way: $0) }
            KDivider()
            switch reply.way {
            case "character":
                row { KNote(String(localized: "Each reply goes straight to the provider of the character's voice with your own key, billed to your account there. You don't need to sign in.")) }
                if !keys.elevenlabs.set && !keys.volc.set {
                    KDivider()
                    row { warning(String(localized: "You have no key yet, so replies stay text. Set one, or pick On this computer, which needs none.")) }
                }
                characterKeys(keys)
            case "server":
                row { KNote(String(localized: "Any speech service that works like OpenAI's, or one running on this computer. Replies use a voice of its own, not the character's.")) }
                if let server = keys.synthesis {
                    KDivider()
                    KorekoreSpeechServerRow(title: String(localized: "Speech server"), server: server, hasVoice: true,
                                            refused: String(localized: "This server refused the key. Replies stay silent until it takes one: clear it and set it again.")) { server in
                        await saveServer("synthesis", server)
                    }
                }
            case "qwen":
                row { KNote(String(localized: "Each reply goes straight to Alibaba Cloud with your own key from Model Studio, billed to your account there. Replies use the voice you pick below, not the character's.")) }
                if let qwen = keys.qwen { qwenRows(qwen) }
            case "computer":
                modelRow(String(localized: "It needs no key, and the text of your replies stays here. Replies use the voice you pick below, not the character's. It downloads about 7 MB once."), reply.model)
                KDivider()
                voicesRow(reply.voices, picked: reply.voice) { setReplyVoice(voice: $0) }
                if reply.model.state == "failed" {
                    KDivider()
                    failedRow(String(localized: "The voice isn't ready, so replies stay text: \(reply.model.problem ?? "—")")) { setReplyVoice(way: "computer") }
                }
            // One newer than this App.
            default: row { KNote(reply.way) }
            }
        }
    }

    /// The user's own Qwen key, where it is from, and Qwen's voices, each after a divider.
    @ViewBuilder private func qwenRows(_ qwen: VoiceKeysStatus.Qwen) -> some View {
        if !qwen.set {
            KDivider()
            row { warning(String(localized: "You have no Qwen key yet, so replies stay text.")) }
        }
        KDivider()
        KorekoreOwnKeyRow(title: String(localized: "Qwen"), key: qwen.key,
                          refused: String(localized: "Alibaba Cloud refused your own key. Replies stay silent until you set another one or change where it is from.")) { key in
            await saving { try await model.client.setQwenKey(key) }
        }
        KDivider()
        row {
            Text("The key is from").font(.rounded(14)).frame(maxWidth: .infinity, alignment: .leading)
            ForEach([("china", String(localized: "China (Beijing)")), ("international", String(localized: "International (Singapore)"))], id: \.0) { region, label in
                Button(label) { setQwen(["region": region]) }.kButton(region == qwen.region ? .sun : .paper)
            }
        }
        KDivider()
        voicesRow(qwen.voices, picked: qwen.voice) { setQwen(["voice": $0]) }
    }

    private func voicesRow(_ voices: [String], picked: String, pick: @escaping (String) -> Void) -> some View {
        row {
            Text("Voice").font(.rounded(14)).frame(maxWidth: .infinity, alignment: .leading)
            ForEach(voices, id: \.self) { voice in
                Button(replyVoiceName(voice)) { pick(voice) }.kButton(voice == picked ? .sun : .paper)
            }
        }
    }

    /// The keys of the Characters' voices, each after a divider.
    @ViewBuilder private func characterKeys(_ keys: VoiceKeysStatus) -> some View {
        KDivider()
        KorekoreOwnKeyRow(title: "ElevenLabs", key: keys.elevenlabs,
                          refused: String(localized: "ElevenLabs refused your own key. Replies in its voices stay silent until you set another one.")) { key in
            await saveKey("elevenlabs", key)
        }
        if keys.showsVolc {
            KDivider()
            KorekoreOwnKeyRow(title: String(localized: "Volcano Engine"), key: keys.volc,
                              refused: String(localized: "Volcano Engine refused your own key. Replies in its voices stay silent until you set another one.")) { key in
                await saveKey("volc", key)
            }
        }
    }

    /// The ways to pick from, each as the daemon and the user name it, with the picked one filled.
    private func waysRow(_ ways: [(String, String)], picked: String, pick: @escaping (String) -> Void) -> some View {
        HStack(spacing: 8) {
            ForEach(ways, id: \.0) { way, label in
                Button(label) { pick(way) }.kButton(way == picked ? .sun : .paper)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 12)
        .padding(.horizontal, 16)
    }

    /// What a model on this computer does, and how far it is.
    private func modelRow(_ about: String, _ model: ReplyVoiceStatus.Model) -> some View {
        row {
            KNote(about).frame(maxWidth: .infinity, alignment: .leading)
            if model.state == "ready" {
                KTag(String(localized: "Ready"), color: Theme.Colors.doneText)
            } else if model.state == "preparing" {
                if let percent = model.percent {
                    KTag(String(localized: "Downloading… \("\(percent)%")"), color: Theme.Colors.waitText)
                } else {
                    KTag(String(localized: "Getting ready…"), color: Theme.Colors.waitText)
                }
            }
        }
    }

    /// What is missing before the picked way works. Not a tag: its capitals make an address hard to read.
    private func warning(_ message: String) -> some View {
        Text(verbatim: message)
            .font(.rounded(13, weight: 400)).foregroundStyle(Theme.Colors.korePinkText)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func failedRow(_ message: String, again: @escaping () -> Void) -> some View {
        row {
            warning(message)
            Button(String(localized: "Try again")) { again() }.kButton()
        }
    }

    private func recognize(_ choice: String) {
        Task {
            do { try await model.client.setRecognition(choice) } catch {
                model.lastError = String(localized: "Couldn't change speech recognition: \(error.localizedDescription)")
            }
        }
    }

    /// A voice of this computer or of Qwen's, as the user reads it; one newer than this App by its id.
    private func replyVoiceName(_ voice: String) -> String {
        switch voice {
        case "suqing": String(localized: "Suqing (female)")
        case "linxi": String(localized: "Linxi (female)")
        case "luchuan": String(localized: "Luchuan (male)")
        case "longanhuan_v3.1": String(localized: "Anhuan (female)")
        case "longanlingxin_v3.1": String(localized: "Lingxin (female)")
        case "longanfengyue_v3.1": String(localized: "Fengyue (female)")
        case "xunanchuan_v3.1": String(localized: "Nanchuan (male)")
        case "loongbella_v3.1": String(localized: "Bella (female)")
        default: voice
        }
    }

    /// The status stream then shows the change.
    private func setReplyVoice(way: String? = nil, voice: String? = nil) {
        changeVoice { try await model.client.setReplyVoice(way: way, voice: voice) }
    }

    private func setQwen(_ change: [String: String]) {
        changeVoice { try await model.client.setQwen(change) }
    }

    private func changeVoice(_ change: @escaping () async throws -> Void) {
        Task {
            do { try await change() } catch {
                model.lastError = String(localized: "Couldn't change the voice for replies: \(error.localizedDescription)")
            }
        }
    }

    @ViewBuilder private func signedIn(_ account: AccountStatus) -> some View {
        row {
            Text(verbatim: signedInText).font(.rounded(14)).frame(maxWidth: .infinity, alignment: .leading)
            Button(String(localized: "Sign out")) { signOut() }.kButton()
            Button(String(localized: "Delete account…")) { confirmDelete() }.kButton()
        }
        // The plan row shows with its button: Upgrade while the Paid plan is offered, and Manage plan always on Paid.
        if account.showsPlanRow, let plan = account.plan {
            KDivider()
            row {
                Text("Plan").font(.rounded(14))
                Spacer()
                if let paying, !plan.paid { KTag(paying, color: Theme.Colors.waitText) }
                KTag(plan.paid ? String(localized: "Paid plan") : String(localized: "Free"), color: plan.paid ? Theme.Colors.doneText : Theme.Colors.ink)
                switch account.planButton {
                case .upgrade: Button(String(localized: "Upgrade")) { openPlanPage(.upgrade) }.kButton(.sun).disabled(planBusy)
                case .managePlan: Button(String(localized: "Manage plan")) { openPlanPage(.managePlan) }.kButton().disabled(planBusy)
                case nil: EmptyView()
                }
            }
        }
        // Nothing before the first use of our voice service.
        if let credit = account.voiceCredit {
            KDivider()
            row { KTag(String(localized: "Voice credit \(credit)")) }
        }
    }

    private func row<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        HStack(spacing: 12) { content() }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 12)
            .padding(.horizontal, 16)
    }

    private var signedInText: String {
        if let login = account?.githubLogin { return String(localized: "Signed in with GitHub as \(login)") }
        if let id = account?.githubID { return String(localized: "Signed in with GitHub (user \(id))") }
        return String(localized: "Signed in as \(account?.email ?? "")")
    }

    /// The status stream then shows the key as set or not; true when the daemon took it.
    private func saveKey(_ provider: String, _ key: String?) async -> Bool {
        await saving { try await model.client.setVoiceKey(provider, key) }
    }

    private func saving(_ change: () async throws -> Void) async -> Bool {
        do {
            try await change()
            return true
        } catch {
            model.lastError = String(localized: "Couldn't save your own key: \(error.localizedDescription)")
            return false
        }
    }

    private func saveServer(_ service: String, _ server: [String: String]?) async -> Bool {
        do {
            try await model.client.setSpeechServer(service, server)
            return true
        } catch {
            model.lastError = String(localized: "Couldn't save the server: \(error.localizedDescription)")
            return false
        }
    }

    /// Each click starts a new sign-in; the daemon drops any unfinished one.
    private func signIn() {
        Task {
            do {
                let url = try await model.client.signIn()
                NSWorkspace.shared.open(url)
                waiting = true
            } catch {
                waiting = false
                model.lastError = String(localized: "Couldn't sign in: \(error.localizedDescription)")
            }
        }
    }

    /// Opens Checkout or the Customer Portal in the browser; the account is read again when the App comes back.
    private func openPlanPage(_ button: AccountStatus.PlanButton) {
        planBusy = true
        Task {
            let answer = await model.client.planPage(button)
            planBusy = false
            switch answer {
            case .open(let url):
                NSWorkspace.shared.open(url)
                if button == .upgrade { watchForPaid(String(localized: "Waiting for the payment…")) }
            // The daemon has read the account again. Still Free: Stripe has the payment, the service not yet.
            case .conflict("already_paid"):
                if model.status?.account?.plan?.paid != true { watchForPaid(String(localized: "Your payment is being processed.")) }
            // The status shows signed out.
            case .notSignedIn: break
            case .conflict: model.lastError = String(localized: "This Paid plan can't be managed here.")
            case .notOffered: model.lastError = String(localized: "The Paid plan isn't offered here.")
            case .failed(let message):
                model.lastError = String(localized: "Couldn't open the plan page: \(message ?? String(localized: "the daemon didn't say why"))")
            }
        }
    }

    /// Reads the account every 3 s for a minute, or until it is on the Paid plan.
    private func watchForPaid(_ note: String) {
        paying = note
        watching?.cancel()
        watching = Task {
            for _ in 0..<20 {
                try? await Task.sleep(for: .seconds(3))
                if Task.isCancelled || model.status?.account?.plan?.paid == true { break }
                try? await model.client.refreshAccount()
            }
            if !Task.isCancelled { paying = nil }
        }
    }

    private func signOut() {
        Task {
            do { try await model.client.signOut() } catch { model.lastError = String(localized: "Couldn't sign out: \(error.localizedDescription)") }
        }
    }

    private func confirmDelete() {
        KorekoreAlert.ask(title: String(localized: "Delete your VibeBuddy account?"),
                          message: String(localized: "This deletes the account and everything kept about it, and signs out on every computer. It can't be undone."),
                          buttons: [String(localized: "Delete account"), String(localized: "Cancel")], warning: true) { [model] answer in
            guard answer.button == 0 else { return }
            Task {
                do { try await model.client.deleteAccount() } catch { model.lastError = String(localized: "Couldn't delete the account: \(error.localizedDescription)") }
            }
        }
    }
}

/// One provider's own key for spoken replies (ADR-0023). It is typed once and never shown again: the daemon only says
/// whether it has one.
struct KorekoreOwnKeyRow: View {
    let title: String
    let key: VoiceKeysStatus.Key
    let refused: String
    /// Sends the key, or nil to clear it; true when the daemon took it.
    let save: (String?) async -> Bool
    @State private var draft = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 10) {
                Text(verbatim: title).font(.rounded(14))
                Spacer()
                if key.set {
                    KTag(String(localized: "Set"), color: Theme.Colors.doneText)
                    Button(String(localized: "Clear")) { Task { _ = await save(nil) } }.kButton()
                } else {
                    KField(String(localized: "Your own key"), text: $draft, secure: true)
                        .frame(maxWidth: 240)
                        .onSubmit { submit() }
                    Button(String(localized: "Save")) { submit() }.kButton(.sun)
                        .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            if key.refused {
                KTag(refused, color: Theme.Colors.korePinkText)
            }
        }
        .padding(.vertical, 11)
        .padding(.horizontal, 16)
    }

    private func submit() {
        let typed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty else { return }
        Task { if await save(typed) { draft = "" } }
    }
}

/// A speech server of the user's own (ADR-0029): typed and saved whole, then shown without its key, with Clear.
struct KorekoreSpeechServerRow: View {
    let title: String
    let server: VoiceKeysStatus.Server
    /// It speaks, so it needs a voice too.
    let hasVoice: Bool
    let refused: String
    /// Sends the server, or nil to clear it; true when the daemon took it.
    let save: ([String: String]?) async -> Bool
    @State private var url = ""
    @State private var model = ""
    @State private var voice = ""
    @State private var key = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Text(verbatim: title).font(.rounded(14))
                Spacer()
                if server.set {
                    KTag(String(localized: "Set"), color: Theme.Colors.doneText)
                    Button(String(localized: "Clear")) { Task { _ = await save(nil) } }.kButton()
                }
            }
            if server.set {
                KNote(server.summary)
                if server.refused {
                    KTag(refused, color: Theme.Colors.korePinkText)
                }
            } else {
                HStack(spacing: 10) {
                    KField(String(localized: "Address, ending in /v1"), text: $url).onSubmit { submit() }
                    KField(String(localized: "Model"), text: $model).onSubmit { submit() }
                }
                HStack(spacing: 10) {
                    if hasVoice {
                        KField(String(localized: "Voice ID"), text: $voice).onSubmit { submit() }
                    }
                    KField(String(localized: "Key, if it needs one"), text: $key, secure: true).onSubmit { submit() }
                    Button(String(localized: "Save")) { submit() }.kButton(.sun).disabled(!complete)
                }
            }
        }
        .padding(.vertical, 11)
        .padding(.horizontal, 16)
    }

    /// Everything the server needs is typed; the daemon checks the address.
    private var complete: Bool {
        let typed = { (text: String) in !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        return typed(url) && typed(model) && (!hasVoice || typed(voice))
    }

    private func submit() {
        guard complete else { return }
        var typed = ["url": url, "model": model, "key": key]
        if hasVoice { typed["voice"] = voice }
        Task {
            if await save(typed) { (url, model, voice, key) = ("", "", "", "") }
        }
    }
}
