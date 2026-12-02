import KorekoreUI
import SwiftUI
import VibeBuddyCore

/// The Character page (canvas: "Mac · Character (sidebar)"; the write and Make-your-own states on "App · Device &
/// firmware states" and "App · Agents, Conversation, Character states"). What it does is the current Character
/// tab's, in the korekore look.
struct KorekoreCharacterPage: View {
    @ObservedObject var model: AppModel
    @State private var makingCharacter = false

    private var connected: Bool { model.status?.device.connected ?? false }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                KorekoreVolumeCard(model: model)
                KorekoreDecorationCard(model: model)
                if let operation = model.operation, operation.kind == .voicePack {
                    writeProgress(operation)
                }
                if let making = model.status?.making {
                    KorekoreMakingRow(model: model, making: making)
                }
                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 12, alignment: .top), count: 3), spacing: 12) {
                    // A box of a company edition (ADR-0026) has the company Character first, then the robot, then Kore.
                    // A company Character drawn as the robot takes the robot's place.
                    if let edition = model.edition {
                        editionCard(edition)
                        if edition.showsRobot(wearingRobot: model.wearsRobot) {
                            robotCard
                        }
                        koreCard
                    } else {
                        koreCard
                        robotCard
                    }
                    ForEach(Resources.bundledVoices) { entry in
                        voiceCard(entry)
                    }
                    ForEach(model.madeCharacters) { made in
                        KorekoreMadeCard(model: model, made: made)
                    }
                    // Drawings of the user's own, kept or on the box.
                    if model.status?.device.voice == CustomCharacter.id || model.savedCustomCharacter != nil {
                        KorekoreCustomCard(model: model)
                    }
                    makeYourOwn
                }
                .padding(.bottom, Theme.Sticker.sm)
            }
            .padding(.bottom, 8)
        }
        .scrollIndicators(.never)
        .onAppear { model.refreshMadeCharacters() }
        .sheet(isPresented: $makingCharacter) { KorekoreMakeSheet(model: model) }
    }

    private func writeProgress(_ operation: DeviceOperation) -> some View {
        Group {
            switch operation.state {
            case .running:
                KCard {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            KHeading(String(localized: "Writing the character to the box…"))
                            Spacer()
                            KTag(operation.progress.formatted(.percent.precision(.fractionLength(0))), color: Theme.Colors.ink)
                        }
                        KBar(operation.progress)
                    }
                }
            case .failed:
                KCard(fill: Theme.Colors.cream) {
                    KNote(String(localized: "The character didn't finish writing, so the box keeps its built-in voice for now. Write it again when you're ready."))
                }
            case .done, .replug:
                EmptyView()
            }
        }
    }

    /// A Character card: the look on a dark stage 104 px high, the name, ▷ and Use, one line about who it is. The
    /// one the box wears has a 3 px `kore-pink` outline and IN USE.
    private func card<Stage: View>(name: String, summary: String, inUse: Bool, previewID: String?, use: (() -> Void)?,
                                   playOnBox: (() -> Void)? = nil,
                                   stageFill: Color = Theme.Colors.boxCard, @ViewBuilder stage: () -> Stage) -> some View {
        KCard(padding: EdgeInsets(top: 9, leading: 9, bottom: 9, trailing: 9),
              outline: inUse ? Theme.Colors.korePink : Theme.Colors.ink,
              stroke: inUse ? Theme.Stroke.bold : Theme.Stroke.base) {
            VStack(alignment: .leading, spacing: 6) {
                ZStack(alignment: .bottom) {
                    Color.clear
                    stage()
                }
                    .frame(maxWidth: .infinity)
                    .frame(height: 104)
                    .background(stageFill, in: RoundedRectangle(cornerRadius: Theme.Radius.sm))
                    .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.sm))
                HStack(spacing: 5) {
                    Text(verbatim: name).font(.rounded(16)).lineLimit(1)
                    Spacer(minLength: 4)
                    if inUse {
                        KTag(String(localized: "In use"), color: Theme.Colors.korePinkText)
                    } else {
                        if let previewID {
                            KorekorePreviewButton(model: model, voice: previewID, name: name)
                        }
                        if let playOnBox {
                            KorekorePlayButton(playing: false, label: String(localized: "Play \(name) on the box"), action: playOnBox)
                                .disabled(model.operationRunning || !connected)
                        }
                        if let use {
                            Button(String(localized: "Use"), action: use).kButton()
                                .disabled(model.operationRunning || !connected)
                        }
                    }
                }
                Text(verbatim: summary).font(.rounded(12, weight: 400)).foregroundStyle(Theme.Colors.muted)
                    .lineLimit(2, reservesSpace: true)
            }
        }
    }

    /// Kore becomes a Character of its own in a later change (ADR-0021); until then the card says so.
    private var koreCard: some View {
        KCard(padding: EdgeInsets(top: 9, leading: 9, bottom: 9, trailing: 9)) {
            VStack(alignment: .leading, spacing: 6) {
                Sprite(name: "kore-normal", scale: 4)
                    .frame(maxWidth: .infinity)
                    .frame(height: 104)
                    .background(Theme.Colors.ink, in: RoundedRectangle(cornerRadius: Theme.Radius.sm))
                HStack {
                    Text(verbatim: "Kore").font(.rounded(16))
                    Spacer()
                    KTag(String(localized: "Coming soon"))
                }
                Text("The box itself. “Kore kore!”").font(.rounded(12, weight: 400)).foregroundStyle(Theme.Colors.muted)
                    .lineLimit(2, reservesSpace: true)
            }
        }
    }

    /// The company Character (ADR-0026), from the box's own copy: ▶ has the box say its line, and Use puts it back on.
    private func editionCard(_ edition: EditionCard) -> some View {
        card(name: edition.name, summary: edition.summary, inUse: model.status?.device.voice == edition.id, previewID: nil,
             use: model.restoreEdition, playOnBox: model.previewEdition) {
            if let frame = model.editionFrame {
                Image(nsImage: LookImages.figure(frame)).interpolation(.none).padding(.bottom, 2)
            } else if let face = Resources.robotFace {
                Image(nsImage: LookImages.figure(face)).interpolation(.none).padding(.bottom, 8)
            }
        }
    }

    private var robotCard: some View {
        card(name: "VibeBuddy", summary: String(localized: "The original robot"),
             inUse: model.wearsRobot && !model.robotBorrowsVoice, previewID: AppModel.robotID, use: model.writeRobot) {
            if let face = Resources.robotFace {
                Image(nsImage: LookImages.figure(face)).interpolation(.none).padding(.bottom, 8)
            }
        }
    }

    private func voiceCard(_ entry: VoiceCatalogEntry) -> some View {
        card(name: entry.name, summary: entry.summary, inUse: model.status?.device.voice == entry.id,
             previewID: entry.id, use: { model.writeVoice(entry.id) }) {
            if let frame = Resources.voicePack(entry.id)?.look.flatMap(LookBuilder.frames(of:))?.first {
                Image(nsImage: LookImages.figure(frame)).interpolation(.none).padding(.bottom, 2)
            }
        }
    }

    /// One way in to a Character of the user's own: their drawings, their lines, a voice they pick. Drawings alone go
    /// straight to the box; new lines or another voice are made first (KorekoreMakeSheet).
    private var makeYourOwn: some View {
        Button { makingCharacter = true } label: {
            dashed(String(localized: "Make your own"), String(localized: "Your drawings, your lines, a voice you pick"))
        }
        .buttonStyle(.plain)
        .disabled(model.status == nil)
    }

    /// The dashed card that starts something new.
    private func dashed(_ title: String, _ detail: String) -> some View {
        VStack(spacing: 6) {
            Text(verbatim: "+").font(.pixel(32)).foregroundStyle(Theme.Colors.korePinkText)
            Text(verbatim: title).font(.rounded(14))
            Text(verbatim: detail).font(.rounded(12, weight: 400)).foregroundStyle(Theme.Colors.muted)
        }
        .foregroundStyle(Theme.Colors.ink)
        .padding(9)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .overlay(RoundedRectangle(cornerRadius: Theme.Radius.md)
            .strokeBorder(Theme.Colors.ink, style: StrokeStyle(lineWidth: Theme.Stroke.base, dash: [6, 4])))
        .contentShape(Rectangle())
    }
}

/// The decoration the box draws over its screens (ADR-0022), as a strip under the volume so it stays near the top
/// however many Characters there are: one preview playing the firmware's own frames over the box screens in use,
/// and a button for each decoration. Pointing at one previews it; clicking writes it. The one in use is the one the
/// box last said.
struct KorekoreDecorationCard: View {
    @ObservedObject var model: AppModel
    @State private var pointed: String?

    private static let choices = [
        ("off", String(localized: "Off")), ("thanksgiving", String(localized: "Thanksgiving")),
        ("christmas", String(localized: "Christmas")),
    ]
    /// Loaded once a set of screens: the strips don't change while the app runs.
    @MainActor private static var frames: [String: [NSImage]] = [:]

    private var device: DeviceState? { model.status?.device }
    private var connected: Bool { device?.connected ?? false }
    private var current: String? { device?.decoration }

    var body: some View {
        let shown = Self.frames(pointed ?? current ?? "off", screens: device?.screens ?? "robot")
        KCard(padding: EdgeInsets(top: 10, leading: 10, bottom: 10, trailing: 14)) {
            HStack(spacing: 14) {
                TimelineView(.periodic(from: .now, by: 0.15)) { context in
                    if !shown.isEmpty {
                        let index = Int(context.date.timeIntervalSinceReferenceDate / 0.15) % shown.count
                        Image(nsImage: shown[index]).resizable().interpolation(.none)
                    }
                }
                .frame(width: 160, height: 120)
                .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.sm))
                .overlay(RoundedRectangle(cornerRadius: Theme.Radius.sm).strokeBorder(Theme.Colors.ink, lineWidth: Theme.Stroke.base))
                VStack(alignment: .leading, spacing: 8) {
                    Text("Decoration").font(.rounded(13, weight: 700))
                    HStack(spacing: 6) {
                        ForEach(Self.choices, id: \.0) { name, label in
                            Button(label) { if name != current { model.setDecoration(name) } }
                                .kButton(name == current ? .ink : .paper, size: 13)
                                .onHover { inside in
                                    if inside { pointed = name } else if pointed == name { pointed = nil }
                                }
                        }
                    }
                    .disabled(!connected || current == nil || model.operationRunning)
                    // Firmware too old for the screens is too old for this as well; the Device page says how to update.
                    if connected, current == nil {
                        KNote(String(localized: "Update the box's firmware to choose a decoration."))
                    } else {
                        Text("Drawn over the box's screens, whatever Character it wears.")
                            .font(.rounded(12, weight: 400)).foregroundStyle(Theme.Colors.muted)
                    }
                }
                Spacer(minLength: 0)
            }
        }
    }

    @MainActor private static func frames(_ name: String, screens: String) -> [NSImage] {
        let key = "\(screens)-\(name)"
        if let loaded = frames[key] { return loaded }
        let loaded = Resources.decorationFrames(name, screens: screens)
        frames[key] = loaded
        return loaded
    }
}

/// Volume, and what the buddy calls you. The slider's value comes from the box's status and is sent on release; while
/// dragging, the status stream can't yank it back. Floor of 20: a saved zero would be a persistent mute.
struct KorekoreVolumeCard: View {
    @ObservedObject var model: AppModel
    @State private var level: Double = 65
    @State private var dragging = false

    private var connected: Bool { model.status?.device.connected ?? false }

    var body: some View {
        KRows {
            HStack(spacing: 14) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text("Volume").font(.rounded(13))
                        Spacer()
                        Text(verbatim: "\(Int(level))").font(.pixel(13))
                    }
                    GeometryReader { geometry in
                        KBar((level - 20) / 80)
                            .contentShape(Rectangle())
                            .gesture(DragGesture(minimumDistance: 0)
                                .onChanged { drag in
                                    dragging = true
                                    let fraction = min(1, max(0, drag.location.x / geometry.size.width))
                                    // 20 to 100 in steps of 5, as the box takes it.
                                    level = 20 + (fraction * 80 / 5).rounded() * 5
                                }
                                .onEnded { _ in
                                    dragging = false
                                    model.setVolume(Int(level))
                                })
                    }
                    .frame(height: 12)
                }
                Button(String(localized: "Play on box")) { model.setVolume(Int(level), preview: true) }.kButton(.sun, size: 13)
            }
            .padding(.vertical, 10)
            .padding(.horizontal, 14)
            .disabled(!connected || model.operationRunning)
            // Only the language the box's Character speaks: the robot says no one's name.
            if let language = model.boxLanguage {
                KDivider()
                HStack(spacing: 10) {
                    Text("What the buddy calls you").font(.rounded(13, weight: 700))
                    Spacer()
                    KMenu(selection: model.formOfAddress(language) ?? "",
                          options: [("", String(localized: "Nothing"))] + FormOfAddress.all.filter { $0.language == language }.map { ($0.id, $0.words) }) {
                        model.setFormOfAddress($0.isEmpty ? nil : $0, for: language)
                    }
                    .disabled(model.operationRunning)
                }
                .padding(.vertical, 8)
                .padding(.horizontal, 14)
            }
        }
        .onAppear(perform: sync)
        .onChange(of: model.status?.device.volume) { sync() }
    }

    private func sync() {
        guard !dragging, let volume = model.status?.device.volume else { return }
        level = Double(volume)
    }
}

/// ▶ (■ while it plays): a voice's lines, played on this computer.
struct KorekorePreviewButton: View {
    @ObservedObject var model: AppModel
    let voice: String
    let name: String

    var body: some View {
        KorekorePlayButton(playing: model.previewingVoice == voice, label: String(localized: "Preview \(name)")) { model.togglePreview(voice) }
            .disabled(model.operationRunning)
    }
}

/// The ▶ (■ while playing) pill of a Character card.
struct KorekorePlayButton: View {
    let playing: Bool
    let label: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: playing ? "stop.fill" : "play.fill")
                .font(.system(size: 9, weight: .heavy))
                .frame(width: 24, height: 22)
                .foregroundStyle(Theme.Colors.ink)
                .background(Theme.Colors.paper, in: Capsule())
                .overlay(Capsule().strokeBorder(Theme.Colors.ink, lineWidth: Theme.Stroke.base))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

/// A Character of the user's own (ADR-0009) as a Character card, like a made one: their first figure, ▶ and Use, a
/// trash can in the corner, and the Character lending its voice and lines. Make your own makes it; to change it,
/// delete it and make another.
struct KorekoreCustomCard: View {
    @ObservedObject var model: AppModel

    private var inUse: Bool { model.status?.device.voice == CustomCharacter.id }
    private var connected: Bool { model.status?.device.connected ?? false }
    private var lenderName: String {
        let lender = model.savedCustomCharacter?.lender
        return VoiceCatalogEntry.all.first { $0.id == lender }?.name ?? lender ?? ""
    }

    var body: some View {
        KCard(padding: EdgeInsets(top: 9, leading: 9, bottom: 9, trailing: 9),
              outline: inUse ? Theme.Colors.korePink : Theme.Colors.ink,
              stroke: inUse ? Theme.Stroke.bold : Theme.Stroke.base) {
            VStack(alignment: .leading, spacing: 6) {
                ZStack(alignment: .bottom) {
                    Color.clear
                    if let frame = model.savedCustomCharacter.flatMap({ LookBuilder.frames(of: $0.look) })?.first {
                        Image(nsImage: LookImages.figure(frame)).interpolation(.none).padding(.bottom, 2)
                    }
                }
                .frame(maxWidth: .infinity)
                .frame(height: 104)
                .background(Theme.Colors.boxCard, in: RoundedRectangle(cornerRadius: Theme.Radius.sm))
                .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.sm))
                // The trash can sits in the stage's corner, so the name keeps its room beside ▶ and Use.
                .overlay(alignment: .topTrailing) {
                    if !inUse, model.savedCustomCharacter != nil {
                        KorekoreTrashButton(action: confirmDelete).padding(6)
                    }
                }
                HStack(spacing: 5) {
                    Text("My character").font(.rounded(16)).lineLimit(1)
                    Spacer(minLength: 4)
                    if inUse {
                        KTag(String(localized: "In use"), color: Theme.Colors.korePinkText)
                    } else if let saved = model.savedCustomCharacter {
                        // ▶ plays the lender's lines in its voice: what the box says when it wears this Character.
                        KorekorePreviewButton(model: model, voice: saved.lender, name: String(localized: "My character"))
                        Button(String(localized: "Use")) { _ = model.writeCustomCharacter(look: saved.look, lender: saved.lender) }.kButton()
                            .disabled(model.operationRunning || !connected)
                    }
                }
                Text("Your drawings · voice: \(lenderName)").font(.rounded(12, weight: 400)).foregroundStyle(Theme.Colors.muted)
                    .lineLimit(2, reservesSpace: true)
            }
        }
    }

    private func confirmDelete() {
        KorekoreAlert.ask(title: String(localized: "Delete your own character? This can't be undone."),
                          message: inUse ? String(localized: "The box goes back to \(lenderName).") : nil,
                          buttons: [String(localized: "Delete"), String(localized: "Cancel")], warning: true) { [model] answer in
            if answer.button == 0 { model.deleteCustomCharacter() }
        }
    }
}

/// The Character the user draws and names: its id in the daemon, and the prompt that the page copies for an image
/// model.
enum CustomCharacter {
    static let id = "custom"
    static let prompt = "Pixel art game sprite sheet of [describe your character]: one image, a 2 × 2 grid of the same character in exactly the same pose, with clear white space between the four. Chibi proportions, standing, front view, full body, arms down, flat colors, thick dark outline, limited 16-color palette, plain solid white background. Top left: normal. Top right: eyes closed. Bottom left: a big happy smile. Bottom right: a sad face."
}
