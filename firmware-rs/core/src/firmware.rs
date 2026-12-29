//! The firmware's main program: dispatch between the serial line protocol, keys, pomodoro,
//! leisure, voice and screen. Mirrors vibebuddy_fw.c in the C firmware. All hardware sits
//! behind [`Board`], so the whole chain runs as tests on the Mac: feed a JSON line, then see
//! what it replied, drew and played.
//!
//! Every line of serial output matches the C firmware verbatim, so the Mac's parsing needs no change.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use serde_json::{Map, Value};
use vibebuddy_protocol::{Event, ProtocolError, VERSION};

use crate::audio::{ES8311_ADDRESS, Occasion, SAMPLE_RATE, Sound, clamp_volume, VOLUME_DEFAULT};
use crate::mic;
use alloc::boxed::Box;
use crate::buttons::{ButtonEvent, Buttons, Levels};
use crate::decoration::Decoration;
use crate::edition::{self, Edition};
use crate::display::{Display, LinkPath, MAX_STATS, MAX_TASKS, Mode, Panel, PanelKind, SNAPSHOT_LINE_BYTES, Scene, Screen, Screens, Snapshot, State, Target, TaskInput, Tone};
use crate::leisure::{Leisure, Tier};
use crate::menu::{self, Action as MenuAction, ComputersRow, Context as MenuContext, Menu, Row, View};
use crate::pomodoro::{Phase, Pomodoro, Run, Transition};
use crate::relay_box;
use crate::storage::{Flash, Region, Settings, SettingsStore, find_partition};
use crate::text;
use crate::spoken_reply::ReplyAudio;
use crate::agent_icon::AgentIcon;
use crate::touch::{self, Direction, Gesture, Gestures};
use crate::voice_pack::{crc32, decode_base64};
use crate::lines::LinePicker;
use crate::lan::{Conn, Lan, Output as LanOutput};
use crate::noise::Sealer;
use crate::link::{self, Link, LinkStore, PairError, Wifi};
use crate::look::Look;
use crate::voices::{Pick, Voices, VoiceError};
use crate::transfer::{self, Transfer};
use crate::ota;
use crate::voice_command::{self, Out as VoiceOut, VoiceCommand};

/// Longest line taken from a computer: a transfer chunk of 3072 bytes is about 4.2 KB as a line (ADR-0016).
pub const MAX_LINE_BYTES: usize = 4608;
const LINE_BUFFER_BYTES: usize = MAX_LINE_BYTES + 2;
/// With no message for longer than this, the link to the Mac counts as lost.
const LINK_TIMEOUT_MS: u32 = 15000;
/// How long a company edition's boot logo shows after a power-on, from when the backlight turns on (ADR-0026).
const LOGO_MS: u32 = 2000;
/// After task.done, return to idle on our own after this long.
const DONE_TO_IDLE_MS: u32 = 5000;
/// voice.begin waits at most this long for the line being played to finish; the longest line is under 7 seconds.
const AUDIO_DRAIN_MS: u32 = 10000;
/// A transfer whose computer has said nothing about it this long is given up, so the keys and the screen come back:
/// the daemon waits 3 minutes for a dropped link before it gives up itself (ADR-0016).
const TRANSFER_ABANDONED_MS: u32 = 5 * 60_000;
/// Task ends this close together speak once: a burst of three dones read out back to back is noise, and the
/// screen already shows every card. Longer than the longest line, so the window also covers its playback.
const MERGE_WINDOW_MS: u32 = 15000;
/// One screenshot line to a computer linked over the network this often: about 33 a second, under the
/// Relay's 50 messages a second (docs/relay-protocol.md) with room for the box's other output.
const SNAPSHOT_LINE_MS: u32 = 30;
/// Look bytes in one `CARD LOOK` line: as base64, 1536 characters, so a line stays under 2 KB.
const CARD_LOOK_BYTES: usize = 1152;
const CARD_LINE_BYTES: usize = 10 + CARD_LOOK_BYTES / 3 * 4 + 1;

/// Result of audio init: the codec model (ES8311 or NS4168) on success, or the step it got
/// stuck at on failure. Either is reported to the Mac as is.
pub type AudioStatus = Result<&'static str, &'static str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeError {
    /// The NS4168 variant has no codec, so the volume can't be adjusted.
    NotSupported,
    Failed,
}

/// Screenshot callback: gets the read-only framebuffer and a way to write to the serial port.
pub type FrameAction<'a> = dyn FnMut(&[u8], &mut dyn FnMut(&[u8])) + 'a;

/// Everything the device layer provides.
pub trait Board: Screen {
    /// Monotonic millisecond count; wraparound is allowed.
    fn now_ms(&self) -> u32;
    /// Writes to both UART0 and USB Serial/JTAG. These are only diagnostic channels and neither
    /// may hold up the main loop: if the side with no reader can't take a write, drop it.
    fn write(&mut self, bytes: &[u8]);
    fn flash(&mut self) -> &mut dyn Flash;
    /// Lends out the framebuffer (read-only) and serial output together: a screenshot reads the frame while writing it out.
    fn with_frame_and_output(&mut self, action: &mut FrameAction);

    /// Initializes the display hardware (backlight stays off).
    fn init_display(&mut self) -> bool;
    /// Initializes I2S and the codec, and turns sound on at the given volume.
    fn init_audio(&mut self, volume: u32) -> AudioStatus;
    /// Initializes the keys and returns the state of all three at that moment.
    fn init_buttons(&mut self) -> Option<Levels>;

    /// K0's level and the levels of K1 and K2 on the expander (true means pressed); None if the expander read fails.
    fn read_buttons(&mut self) -> (bool, Option<(bool, bool)>);

    /// Looks for a touchscreen and returns its chip's name; None on a box without one (ADR-0019).
    fn init_touch(&mut self) -> Option<&'static str> {
        None
    }
    /// The touch controller's report ([`touch::parse_report`]); None if the read fails.
    fn read_touch(&mut self) -> Option<[u8; touch::REPORT_BYTES]> {
        None
    }

    /// Queues a sound to play after whatever is already queued. Returns Err when the queue is full.
    fn play(&mut self, sound: Sound) -> Result<(), ()>;
    /// Stops what is playing and clears the queue.
    fn stop_audio(&mut self);
    /// Still making sound: something is queued, playing, or not yet flushed to silence in DMA.
    fn audio_busy(&self) -> bool;
    fn set_volume(&mut self, level: u32) -> Result<(), VolumeError>;

    /// Writes a line to one network connection; the device layer owns the sockets ([`crate::lan`]).
    fn lan_send(&mut self, _conn: Conn, _bytes: &[u8]) {}
    fn lan_close(&mut self, _conn: Conn) {}
    /// From now on [`Board::write`] also goes to this connection, the computer linked over the network, each
    /// line sealed with this sealer ([`crate::noise::SealedLines`]).
    fn lan_peer(&mut self, _peer: Option<(Conn, Sealer)>) {}
    /// Seals one line for the computer linked over the network and writes it to its connection only.
    fn lan_peer_send(&mut self, _line: &[u8]) {}
    /// From now on [`Board::write`] also goes to the computer linked through the Relay, each line sealed with
    /// this sealer and sent as `data`; None stops it.
    fn relay_peer(&mut self, _sealer: Option<Sealer>) {}
    /// The computer linked over the network or the Relay can take `bytes` more right now without any being
    /// dropped; true when none is linked. A screenshot waits on it rather than lose half a line.
    fn peer_can_take(&self, _bytes: usize) -> bool {
        true
    }
    /// 32 bytes of hardware randomness for a new key; None where there is none, and then the box keeps its key.
    fn random(&mut self) -> Option<[u8; 32]> {
        None
    }
    /// Starts the box again from the top, as after power-on.
    fn restart(&mut self) {}
    /// This boot came from power being switched on: not from the serial port, which restarts the box each time a
    /// computer opens it, nor a restart the firmware asked for, a watchdog or a brownout. A company edition's boot
    /// logo shows only then (ADR-0026).
    fn powered_on(&self) -> bool {
        false
    }

    /// One register read on the codec's I2C bus; None when nothing acknowledges. For the microphone
    /// diagnostic ([`crate::mic`]).
    fn i2c_read(&mut self, _address: u8, _register: u8) -> Option<u8> {
        None
    }
    fn i2c_write(&mut self, _address: u8, _register: u8, _value: u8) -> Result<(), ()> {
        Err(())
    }
    /// Starts capturing `bytes` of I2S input (24 kHz, 16-bit, two slots, little endian). Err where the
    /// board has no input.
    fn mic_start(&mut self, _bytes: usize) -> Result<(), ()> {
        Err(())
    }
    /// The capture once all of it is in, or why it stopped short; None while it is still running.
    fn mic_take(&mut self) -> Option<Result<Vec<u8>, &'static str>> {
        None
    }

    /// Starts the microphone for a voice command ([`crate::voice_command`]): the left slot (the ES8311's ADC)
    /// at 24 kHz, without end, until [`Board::voice_stop`]. Err where the board can't record.
    fn voice_start(&mut self) -> Result<(), ()> {
        Err(())
    }
    /// Appends the samples recorded since the last call, without waiting.
    fn voice_take(&mut self, _samples: &mut Vec<i16>) {}
    fn voice_stop(&mut self) {}
    /// Writes one line of an audio stream (`VOICE DATA`) to the links that can carry one, and drops it whole
    /// where it doesn't fit right now rather than wait: a gap in `seq` is what the computer expects then.
    fn write_stream(&mut self, line: &[u8]) {
        self.write(line);
    }
    /// `device.baud` from the computer on the cable: say `BAUD SWITCH <rate>` on the UART and move it to that rate,
    /// on trial ([`crate::uart_rate`]). Boards without a UART bridge ignore it.
    fn set_uart_rate(&mut self, _rate: u32) {}
    /// Hands a spoken reply's audio to the player ([`crate::spoken_reply`]), which the speaker plays from while
    /// no announcement is playing, through the same output and at the same volume.
    fn reply_audio(&mut self, _audio: ReplyAudio) {}
    /// A spoken reply is making sound right now.
    fn reply_speaking(&self) -> bool {
        false
    }
}

/// The codec's registers through the board's I2C, for register sequences in core.
struct BoardI2c<'a, B: Board> {
    board: &'a mut B,
    address: u8,
}

impl<B: Board> crate::audio::Registers for BoardI2c<'_, B> {
    type Error = ();
    fn read(&mut self, register: u8) -> Result<u8, ()> {
        self.board.i2c_read(self.address, register).ok_or(())
    }
    fn write(&mut self, register: u8, value: u8) -> Result<(), ()> {
        self.board.i2c_write(self.address, register, value)
    }
}

/// Where the microphone diagnostic is.
enum MicState {
    Idle,
    /// Capturing since this time.
    Recording { since: u32 },
    /// Streaming the capture out as `MIC DATA` lines, one per poll.
    Sending { capture: Vec<u8>, sent: usize },
}

/// What the box is linked to without the Relay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalLink {
    None,
    /// A computer talks over the cable; its key once it has paired.
    Usb(Option<[u8; 32]>),
    Lan([u8; 32]),
}

pub struct Firmware {
    pomodoro: Pomodoro,
    leisure: Leisure,
    display: Display,
    voices: Voices,
    /// The company edition the factory wrote to this box (ADR-0026); None for an ordinary box.
    edition: Option<Edition>,
    /// The company Character's lines, read from the edition partition, for the card's play button.
    edition_voices: Option<Box<Voices>>,
    /// The card going a line at a time to a computer linked over the network, and when the next line is due.
    card: Option<(alloc::vec::IntoIter<alloc::string::String>, u32)>,
    /// Copying the company Character's pack back to voices: the next offset to copy (None while erasing), and the
    /// last percent reported.
    restore: Option<(Option<u32>, u8)>,
    picker: LinePicker,
    buttons: Option<Buttons>,
    /// The touchscreen's chip, taps so far and when to read it next; None on a box without one.
    touch: Option<(&'static str, Gestures, u32)>,
    settings: Option<SettingsStore>,
    /// The box's key and paired computers, and where they are kept; None without a link partition.
    link: Option<(LinkStore, Link)>,
    /// Hardware entropy for making the box's key on its first boot.
    entropy: [u8; 32],
    /// Connections over the local network and which computer is linked through one.
    lan: Lan,
    /// The line being handled came over the network rather than the cable: pairing and Wi-Fi are refused.
    remote: bool,
    /// A screenshot on its way to a computer linked over the network, and when its next line is due.
    snapshot: Option<(Snapshot, u32)>,
    /// The Wi-Fi network changed and the device layer hasn't picked it up yet.
    wifi_changed: bool,
    relay_changed: bool,
    /// The box is on its Wi-Fi network, as the device layer reports.
    wifi_joined: bool,
    /// The address the box has on Wi-Fi while joined, repeated in answer to hello.
    wifi_address: Option<alloc::string::String>,
    /// The Relay has welcomed the box on the socket that is open now.
    relay_up: bool,
    /// The computer on the cable asked which networks the box can hear.
    scan_requested: bool,
    /// The computer on the cable, once it has paired: what the box reports to the Relay as its USB link.
    cable_key: Option<[u8; 32]>,
    volume: u32,
    audio_ready: bool,
    build: Vec<u8>,
    /// The firmware version, which orders releases (ADR-0010); the build ID only identifies the exact build.
    version: alloc::string::String,
    /// The Mac side's build stamp, from the heartbeat. Kept when the link drops: which version was
    /// connected last is exactly what's worth knowing then.
    daemon_build: Vec<u8>,

    line: Vec<u8>,
    discarding: bool,
    last_message_ms: u32,
    link_lost: bool,
    ready_deadline: Option<u32>,
    /// Mute: long-press K2 to toggle; not persisted. Mute it for a meeting and forget, and the
    /// device would stay silent for days; coming back with sound after a restart is safer than
    /// remembering, and the MUTE badge on screen is the reminder.
    muted: bool,
    menu: Menu,
    /// voice.begin arrived and we are waiting for playback to stop before erasing the partition: total bytes and when the wait began.
    pending_voice_begin: Option<(u32, u32)>,
    /// A firmware image or a Character pack coming in over the link (ADR-0016).
    transfer: Transfer,
    /// A Character pack transfer set the current pack aside, since when (for the line playing to finish first);
    /// the pack is loaded again whenever that transfer ends, however it ends.
    pack_set_aside: Option<u32>,
    /// When the computer last said anything about the transfer: one gone for [`TRANSFER_ABANDONED_MS`] is given up.
    transfer_heard: u32,
    /// The last task end that was spoken: whether it was a failure, and when.
    last_end_spoken: Option<(bool, u32)>,

    /// The level, backlight state and hour last reported to the Mac; each is reported as a line only when it changes.
    reported_tier: Tier,
    reported_lights_out: bool,
    reported_hour: i32,
    reported_look: alloc::string::String,
    mic: MicState,
    /// Voice commands: whether the computer offers them, the turn and its overlay.
    voice: VoiceCommand,
    /// The microphone is running for a voice command.
    voice_mic: bool,
    /// K0 is down and the microphone already runs for the turn a long press would start.
    pre_roll: bool,
    /// Samples taken from the board that the turn hasn't had yet, when the turn started and how many it has
    /// had: what was heard before the long press goes out at most `CATCH_UP` times as fast as real time.
    voice_waiting: Vec<i16>,
    voice_fed: (u32, u32),
    /// The turn whose spoken replies are played; None once they were stopped (an announcement, mute, K2, the
    /// overlay closing), and the rest of that turn's audio is then ignored.
    reply_turn: Option<u32>,
    /// The newest spoken brief (docs/briefs.md) since the last hello, and whether the box plays it. Decided at its
    /// first piece: one dropped or stopped doesn't start again in the middle of its sentence.
    brief: Option<(u32, bool)>,
    /// An Agent's news that came while the voice overlay was up: it doesn't take the screen from a conversation
    /// the user is having, the overlay marks it, and it is announced once the overlay closes. The worst one wins.
    voice_held: Option<Occasion>,
}

/// Borrows the Firmware's pomodoro and leisure director to build the context for one frame.
macro_rules! scene {
    ($self:ident, $now:expr) => {
        Scene { now_ms: $now, pomodoro: &$self.pomodoro, leisure: &$self.leisure }
    };
}

fn task_state(status: &str) -> State {
    match status {
        "input_required" => State::InputRequired,
        "done" => State::Done,
        "failed" => State::Failed,
        _ => State::Working,
    }
}

/// A subset of strtoul: skip leading whitespace and read the leading decimal digits; no digits means 0.
fn leading_number(text: &str) -> u32 {
    text.trim_start().bytes().take_while(u8::is_ascii_digit).fold(0u32, |value, digit| {
        value.wrapping_mul(10).wrapping_add((digit - b'0') as u32)
    })
}

/// Both the envelope's extra fields (BTreeMap) and task cards (JSON objects) can be looked up by key.
trait Fields {
    fn field(&self, key: &str) -> Option<&Value>;
}

impl Fields for Map<alloc::string::String, Value> {
    fn field(&self, key: &str) -> Option<&Value> {
        self.get(key)
    }
}

impl Fields for BTreeMap<alloc::string::String, Value> {
    fn field(&self, key: &str) -> Option<&Value> {
        self.get(key)
    }
}

fn number(fields: &impl Fields, key: &str) -> Option<f64> {
    fields.field(key).and_then(Value::as_f64)
}

/// Exactly `N` bytes from lowercase or uppercase hex.
fn decode_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digits = text.as_bytes();
    if digits.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (index, pair) in digits.chunks(2).enumerate() {
        let value = |digit: u8| (digit as char).to_digit(16);
        out[index] = (value(pair[0])? * 16 + value(pair[1])?) as u8;
    }
    Some(out)
}

fn string<'a>(fields: &'a impl Fields, key: &str) -> Option<&'a str> {
    fields.field(key).and_then(Value::as_str)
}

/// The diagnostic name of an occasion in `AUDIO QUEUED` lines.
fn occasion_label(occasion: Occasion) -> &'static str {
    match occasion {
        Occasion::InputRequired => "INPUT_REQUIRED",
        Occasion::Done => "DONE",
        Occasion::Failed => "FAILED",
        Occasion::FocusDone => "FOCUS_DONE",
        Occasion::BreakDone => "BREAK_DONE",
        Occasion::FirstDone => "FIRST_DONE",
        Occasion::Milestone => "MILESTONE",
        Occasion::LateNightDone => "LATE_NIGHT_DONE",
        Occasion::LateNightInput => "LATE_NIGHT_INPUT",
        Occasion::GreetingMorning => "GREETING_MORNING",
        Occasion::GreetingAfternoon => "GREETING_AFTERNOON",
        Occasion::GreetingEvening => "GREETING_EVENING",
        Occasion::LongSession => "LONG_SESSION",
        Occasion::WelcomeBack => "WELCOME_BACK",
    }
}

/// Holds a byte from the UART until its line is whole, for [`Firmware::receive`]; true once `byte` ended the line.
/// It keeps as much as `receive` takes, so a transfer chunk gets through whole and an overlong line still arrives as
/// overlong. The newline always goes in: without it the line would run into the next.
pub fn hold_line_byte(line: &mut Vec<u8>, byte: u8) -> bool {
    if byte == b'\n' || line.len() < LINE_BUFFER_BYTES {
        line.push(byte);
    }
    byte == b'\n'
}

impl Firmware {
    pub fn new(seed: u32, now_ms: u32, build: &[u8], version: &str) -> Self {
        Self {
            pomodoro: Pomodoro::new(),
            leisure: Leisure::new(seed, now_ms),
            display: {
                let mut display = Display::new();
                display.set_key_hints(true);
                display
            },
            voices: Voices::new(),
            edition: None,
            edition_voices: None,
            card: None,
            restore: None,
            picker: LinePicker::new(seed ^ 0x9E37_79B9),
            buttons: None,
            touch: None,
            settings: None,
            link: None,
            // Good enough for tests and the simulator; the device passes hardware entropy.
            entropy: core::array::from_fn(|index| (seed.rotate_left(index as u32 % 32) >> (index % 4 * 8)) as u8 ^ index as u8),
            lan: Lan::new(),
            remote: false,
            snapshot: None,
            wifi_changed: false,
            relay_changed: false,
            wifi_joined: false,
            wifi_address: None,
            relay_up: false,
            scan_requested: false,
            cable_key: None,
            volume: VOLUME_DEFAULT,
            audio_ready: false,
            build: build.to_vec(),
            version: version.into(),
            daemon_build: Vec::new(),
            line: Vec::with_capacity(LINE_BUFFER_BYTES),
            discarding: false,
            last_message_ms: now_ms,
            link_lost: false,
            ready_deadline: None,
            muted: false,
            menu: Menu::new(),
            pending_voice_begin: None,
            transfer: Transfer::new(),
            pack_set_aside: None,
            transfer_heard: 0,
            last_end_spoken: None,
            reported_tier: Tier::Alert,
            reported_lights_out: false,
            reported_hour: -1,
            reported_look: alloc::string::String::from("ROBOT"),
            mic: MicState::Idle,
            voice: VoiceCommand::new(),
            voice_mic: false,
            pre_roll: false,
            voice_waiting: Vec::new(),
            voice_fed: (0, 0),
            reply_turn: None,
            brief: None,
            voice_held: None,
        }
    }

    /// Hardware entropy for the box's key, which is made on the first boot that finds none.
    pub fn with_entropy(mut self, entropy: [u8; 32]) -> Self {
        self.entropy = entropy;
        self
    }

    fn write_literal<B: Board>(board: &mut B, text: &str) {
        board.write(text.as_bytes());
    }

    /// One `label value` line, with CR and LF in value replaced by spaces.
    fn write_value_line<B: Board>(board: &mut B, label: &str, value: &[u8]) {
        board.write(label.as_bytes());
        let mut start = 0;
        for (index, &byte) in value.iter().enumerate() {
            if byte == b'\r' || byte == b'\n' {
                board.write(&value[start..index]);
                board.write(b" ");
                start = index + 1;
            }
        }
        board.write(&value[start..]);
        board.write(b"\n");
    }

    /// Boot: initialize each part in the C firmware's order and report the same lines.
    pub fn boot<B: Board>(&mut self, board: &mut B) {
        let now = board.now_ms();
        // Restore yesterday's record too: whether the day changed is only known once a heartbeat brings the date.
        let settings_region = find_partition(board.flash(), "nvs");
        let mut screens = Screens::Robot;
        let mut decoration = Decoration::Off;
        let loaded = settings_region.map(|region| SettingsStore::open(board.flash(), region));
        match loaded {
            Some(Ok((store, found))) => {
                let tally = found.map(|settings| settings.tally).unwrap_or_default();
                if let Some(settings) = found {
                    self.volume = clamp_volume(settings.volume);
                    screens = settings.screens;
                    decoration = settings.decoration;
                }
                self.pomodoro.restore_tally(tally);
                self.settings = Some(store);
                let line = text!(48, "TALLY LOADED {} {}S DAY {}\n", tally.completed % 10000, tally.focus_s % 1_000_000, tally.day % 100_000_000);
                board.write(line.as_bytes());
            }
            _ => Self::write_literal(board, "TALLY LOAD ERROR\n"),
        }
        self.load_link(board);

        // Read before the screen starts, so that a boot logo can be its first frame.
        self.edition = find_partition(board.flash(), "edition").and_then(|region| edition::read(board.flash(), region));
        self.edition_voices = self.edition.map(|edition| {
            let mut voices = Box::new(Voices::new());
            let _ = voices.init(board.flash(), Some(edition.pack()));
            voices
        });
        let display_ok = board.init_display() && {
            let logo = board.powered_on() && self.edition.and_then(|edition| edition.logo()).is_some_and(|logo| Self::draw_logo(board, logo));
            if logo {
                // Keeps start from drawing over the logo.
                self.display.hold_splash(now.wrapping_add(LOGO_MS));
            }
            let started = self.display.start(board, &scene!(self, now)).is_ok();
            if logo {
                // start turned on the backlight: the logo shows its full time from now.
                self.display.hold_splash(board.now_ms().wrapping_add(LOGO_MS));
            }
            started
        };
        if display_ok {
            self.display.set_screens(board, &scene!(self, now), screens);
            self.display.set_decoration(board, &scene!(self, now), decoration);
        }
        if display_ok {
            Self::write_value_line(board, "DISPLAY READY BUILD ", &self.build);
        } else {
            Self::write_literal(board, "DISPLAY ERROR\n");
        }
        Self::write_value_line(board, "FIRMWARE VERSION ", self.version.as_bytes());
        Self::announce_updates(board);
        Self::announce_briefs(board);
        self.announce_key(board);

        let voices_region = find_partition(board.flash(), "voices");
        match self.voices.init(board.flash(), voices_region) {
            Ok(()) => Self::write_value_line(board, "VOICES ", self.voices.current_id().as_bytes()),
            Err(_) => Self::write_literal(board, "VOICES NO PARTITION\n"),
        }
        self.announce_edition(board);
        self.load_look(board);

        match board.init_audio(self.volume) {
            Ok(codec) => {
                self.audio_ready = true;
                Self::write_literal(board, "AUDIO READY\n");
                Self::write_value_line(board, "AUDIO CODEC ", codec.as_bytes());
                self.announce_volume(board);
            }
            Err(step) => Self::write_value_line(board, "AUDIO ERROR ", step.as_bytes()),
        }

        match board.init_buttons() {
            Some(levels) => {
                self.buttons = Some(Buttons::new(levels, board.now_ms()));
                Self::write_literal(board, "BUTTONS READY\n");
            }
            None => Self::write_literal(board, "BUTTONS ERROR\n"),
        }
        self.touch = board.init_touch().map(|chip| (chip, Gestures::new(), board.now_ms()));
        self.display.set_touch(self.touch.is_some());
        self.announce_touch(board);

        self.last_message_ms = board.now_ms();
        board.write(b"READY vibebuddy-fw ");
        Self::write_value_line(board, "", self.version.as_bytes());
    }

    /// Bytes received on the serial port; both UART and USB feed in here.
    pub fn receive<B: Board>(&mut self, board: &mut B, bytes: &[u8]) {
        for &byte in bytes {
            if byte == b'\n' {
                if self.discarding {
                    Self::write_literal(board, "ERROR input_too_large\n");
                } else {
                    if self.line.last() == Some(&b'\r') {
                        self.line.pop();
                    }
                    if self.line.len() > MAX_LINE_BYTES {
                        Self::write_literal(board, "ERROR input_too_large\n");
                    } else {
                        self.last_message_ms = board.now_ms();
                        self.set_link_lost(board, false);
                        let line = core::mem::take(&mut self.line);
                        // A computer on the cable has the box (ADR-0011).
                        let outputs = self.lan.usb_line(board.now_ms());
                        self.apply_lan(board, outputs);
                        self.handle_line(board, &line);
                        self.line = line;
                    }
                }
                self.line.clear();
                self.discarding = false;
                continue;
            }
            if !self.discarding {
                if self.line.len() == LINE_BUFFER_BYTES - 1 {
                    self.discarding = true;
                } else {
                    self.line.push(byte);
                }
            }
        }
    }

    /// Called once per main loop pass: link-loss detection, delayed return to idle, keys, pomodoro, leisure, animation.
    /// A new network connection; `ephemeral` must be fresh randomness, the box's key for this session.
    pub fn lan_opened<B: Board>(&mut self, board: &mut B, conn: Conn, ephemeral: [u8; 32]) {
        let Some((_, link)) = &self.link else {
            // A box with no key can't prove itself or check anyone.
            return board.lan_close(conn);
        };
        let outputs = self.lan.opened(link, conn, ephemeral, board.now_ms());
        self.apply_lan(board, outputs);
    }

    pub fn lan_received<B: Board>(&mut self, board: &mut B, conn: Conn, bytes: &[u8]) {
        let Some((_, link)) = &self.link else { return };
        let outputs = self.lan.received(link, conn, bytes, board.now_ms());
        self.apply_lan(board, outputs);
    }

    pub fn lan_closed<B: Board>(&mut self, board: &mut B, conn: Conn) {
        let outputs = self.lan.closed(conn, board.now_ms());
        self.apply_lan(board, outputs);
    }

    /// What the box is linked to on its own, without the Relay: the Relay client reports it (docs/relay-protocol.md).
    pub fn local_link(&self, now: u32) -> LocalLink {
        if self.lan.cable_in_use(now) {
            LocalLink::Usb(self.cable_key)
        } else if let Some(key) = self.lan.linked_key() {
            LocalLink::Lan(key)
        } else {
            LocalLink::None
        }
    }

    /// The box's key and pairings, for the Relay client.
    pub fn link(&self) -> Option<&Link> {
        self.link.as_ref().map(|(_, link)| link)
    }

    /// The Relay linked a computer to the box, or ended that link.
    pub fn relay_linked(&mut self, now: u32, key: Option<[u8; 32]>) {
        self.lan.relay_linked(key, now);
    }

    /// A line from the computer linked through the Relay; like a line over the network, never cable-only commands.
    /// The computer on the cable has the box (ADR-0011): the Relay ends the other link once the box reports the
    /// cable, and until then its lines are dropped, so they don't put that computer's cards back on the screen.
    pub fn relay_line<B: Board>(&mut self, board: &mut B, line: &[u8]) {
        if self.lan.cable_in_use(board.now_ms()) {
            return;
        }
        self.apply_lan(board, alloc::vec![LanOutput::Line(line.to_vec())]);
    }

    /// The networks to join, most recently joined first, for the device layer.
    pub fn wifi(&self) -> &[Wifi] {
        self.link.as_ref().map_or(&[], |(_, link)| link.wifi.as_slice())
    }

    /// The Relay to connect to: what the computer on the cable last set, or the firmware's default.
    pub fn relay_url(&self) -> &str {
        self.link().and_then(|link| link.relay.as_deref()).unwrap_or(relay_box::DEFAULT_URL)
    }

    /// True once after the computer on the cable moved the box to another Relay: the device layer
    /// should drop its socket and connect to [`Self::relay_url`].
    pub fn take_relay_change(&mut self) -> bool {
        core::mem::take(&mut self.relay_changed)
    }

    /// The device layer joined the Wi-Fi network or lost it; shown in the menu's NETWORK view.
    pub fn set_wifi_joined(&mut self, joined: bool) {
        self.wifi_joined = joined;
        if !joined {
            self.wifi_address = None;
        }
    }

    /// The device layer joined this network: it becomes the first, the one the menu shows and an older firmware
    /// joins. The record is saved, and the computer told, only when the order changes. The device layer doesn't
    /// reconnect: it is on the network already.
    pub fn joined_wifi<B: Board>(&mut self, board: &mut B, ssid: &str) {
        self.wifi_joined = true;
        let Some((store, link)) = self.link.as_mut() else { return };
        if !link.joined_wifi(ssid) {
            return;
        }
        if store.save(board.flash(), link).is_err() {
            return Self::write_literal(board, "LINK SAVE ERROR\n");
        }
        self.report_wifi(board);
    }

    /// The device layer got an address on Wi-Fi (its `WIFI ADDRESS` line). The box reports that line once, as the
    /// network comes up; a computer that connects later (or a daemon that restarted) learns it from hello.
    pub fn set_wifi_address(&mut self, address: &str) {
        self.wifi_address = Some(alloc::string::String::from(address));
    }

    /// The Relay welcomed the box, or its socket closed; shown in the menu's NETWORK view.
    pub fn set_relay_up(&mut self, up: bool) {
        self.relay_up = up;
    }

    /// How the box is linked to its computer, for the screen; None without a link.
    pub fn link_path(&self, now: u32) -> Option<LinkPath> {
        if self.link_lost {
            return None;
        }
        match self.local_link(now) {
            LocalLink::Usb(_) => Some(LinkPath::Usb),
            LocalLink::Lan(_) => Some(LinkPath::Lan),
            LocalLink::None if self.lan.relay_link_active() => Some(LinkPath::Relay),
            LocalLink::None => None,
        }
    }

    /// The box uses the staging Relay.
    pub fn on_staging(&self) -> bool {
        self.relay_name() == b"STAGING"
    }

    /// What the top left of every screen shows: the link's icon, and whether `STG` follows it. `STG` only
    /// marks a link that goes through the staging Relay; over USB or the local network the Relay isn't in
    /// the way, and the NETWORK view still says which one the box uses.
    pub fn link_mark(&self, now: u32) -> (Option<LinkPath>, bool) {
        let path = self.link_path(now);
        (path, path == Some(LinkPath::Relay) && self.on_staging())
    }

    /// The Relay by name: `PROD` and `STAGING` for ours, the host for any other.
    fn relay_name(&self) -> &[u8] {
        match relay_box::url_host(self.relay_url()) {
            Some("relay.korekore.ai") => b"PROD",
            Some("relay-staging.korekore.ai") => b"STAGING",
            Some(host) => host.as_bytes(),
            None => b"?",
        }
    }

    /// True once after `device.wifi.scan`: the device layer scans and reports `WIFI SEEN` lines.
    pub fn take_scan_request(&mut self) -> bool {
        core::mem::take(&mut self.scan_requested)
    }

    /// True once after the network was set or forgotten: the device layer should reconnect.
    pub fn take_wifi_change(&mut self) -> bool {
        core::mem::take(&mut self.wifi_changed)
    }

    fn apply_lan<B: Board>(&mut self, board: &mut B, outputs: Vec<LanOutput>) {
        for output in outputs {
            match output {
                LanOutput::Send(conn, mut line) => {
                    line.push('\n');
                    board.lan_send(conn, line.as_bytes());
                }
                LanOutput::SendPeer(line) => board.lan_peer_send(line.as_bytes()),
                LanOutput::Close(conn) => board.lan_close(conn),
                LanOutput::Peer(None) => board.lan_peer(None),
                LanOutput::Peer(Some(conn)) => {
                    if let Some(sealer) = self.lan.take_sealer(conn) {
                        board.lan_peer(Some((conn, sealer)));
                    }
                }
                LanOutput::Line(line) => {
                    self.last_message_ms = board.now_ms();
                    self.set_link_lost(board, false);
                    self.remote = true;
                    self.handle_line(board, &line);
                    self.remote = false;
                }
            }
        }
    }

    pub fn poll<B: Board>(&mut self, board: &mut B) {
        // A transfer erases one block per pass, so the network and the screen keep running. A pack waits for the line
        // playing to finish first: it is read from the partition being erased (see continue_voice_begin).
        let draining = self.transfer.erasing() == Some(transfer::Kind::Character)
            && self.pack_set_aside.is_some_and(|since| board.audio_busy() && (board.now_ms().wrapping_sub(since) as i32) < AUDIO_DRAIN_MS as i32);
        if !draining && self.transfer.erasing().is_some() {
            match self.transfer.erase_step(board.flash()) {
                Ok(Some(offset)) if self.restore.is_some() => self.restore = self.restore.map(|(_, percent)| (Some(offset), percent)),
                Ok(Some(offset)) => Self::transfer_reply(board, "xfer.ready", Some(offset)),
                Ok(None) => {}
                Err(failure) if self.restore.is_some() => self.restore_failed(board, failure),
                Err(failure) => Self::transfer_error(board, failure),
            }
            self.after_transfer(board);
            self.show_overlay(board);
        }
        self.restore_step(board);
        if self.transfer.active() && board.now_ms().wrapping_sub(self.transfer_heard) >= TRANSFER_ABANDONED_MS {
            self.transfer.cancel();
            Self::write_literal(board, "XFER ABANDONED\n");
            self.after_transfer(board);
            self.show_overlay(board);
        }
        let now = board.now_ms();
        let outputs = self.lan.poll(now);
        self.apply_lan(board, outputs);
        if now.wrapping_sub(self.last_message_ms) as i32 >= LINK_TIMEOUT_MS as i32 {
            self.set_link_lost(board, true);
        }
        if let Some(deadline) = self.ready_deadline
            && now.wrapping_sub(deadline) as i32 >= 0
        {
            self.ready_deadline = None;
            match self.display.settle_after_done(board, &scene!(self, now)) {
                Ok(State::Working) => Self::write_literal(board, "DISPLAY STATE WORKING\n"),
                Ok(State::InputRequired) => Self::write_literal(board, "DISPLAY STATE INPUT REQUIRED\n"),
                Ok(_) => Self::write_literal(board, "DISPLAY STATE READY\n"),
                Err(()) => Self::write_literal(board, "DISPLAY ERROR\n"),
            }
        }
        self.continue_voice_begin(board);
        self.send_snapshot(board, now);
        self.send_card(board, now);
        self.tend_mic(board, now);
        self.tend_voice(board, now);
        if self.menu.expire(now) {
            Self::write_literal(board, "MENU CLOSED\n");
            self.show_overlay(board);
        }
        self.tick_buttons(board);
        self.tick_touch(board);
        let transition = self.pomodoro.tick(board.now_ms());
        self.handle_pomodoro_transition(board, transition);
        self.tend_leisure(board);
        let now = board.now_ms();
        // The cable goes quiet and links come and go without a line to the screen; this only redraws on a change.
        let (path, staging) = self.link_mark(now);
        self.display.set_link(board, &scene!(self, now), path, staging);
        self.display.tick(board, &scene!(self, now));
    }

    fn send_snapshot<B: Board>(&mut self, board: &mut B, now: u32) {
        let Some((snapshot, due)) = &mut self.snapshot else { return };
        if (now.wrapping_sub(*due) as i32) < 0 || !board.peer_can_take(SNAPSHOT_LINE_BYTES) {
            return;
        }
        match snapshot.next_line() {
            Some(mut line) => {
                // One write, so the newline can't be dropped apart from its line.
                line.push('\n');
                board.write(line.as_bytes());
                *due = now.wrapping_add(SNAPSHOT_LINE_MS);
            }
            None => self.snapshot = None,
        }
    }

    /// `device.mic.record`: report what answers on I2C where a microphone ADC could be, set the ES8311's
    /// microphone gain if there is one, and start capturing; `tend_mic` reports and sends the result.
    fn start_mic<B: Board>(&mut self, board: &mut B, fields: &BTreeMap<alloc::string::String, Value>) {
        if !matches!(self.mic, MicState::Idle) || self.voice_mic {
            return Self::write_literal(board, "MIC BUSY\n");
        }
        let ms = number(fields, "ms").map_or(mic::DEFAULT_MS, |ms| (ms.max(0.0) as u32).clamp(mic::MIN_MS, mic::MAX_MS));
        let gain = number(fields, "gain_db").map_or(mic::DEFAULT_GAIN_DB, |db| (db.max(0.0) as u32).min(mic::MAX_GAIN_DB));
        let mut es8311 = false;
        for (address, [high, low]) in mic::PROBES {
            let id = board.i2c_read(address, high).zip(board.i2c_read(address, low));
            es8311 |= address == ES8311_ADDRESS && id.is_some();
            let line = match id {
                Some((high, low)) => text!(32, "MIC PROBE 0x{:02X} ID {:02X}{:02X}\n", address, high, low),
                None => text!(32, "MIC PROBE 0x{:02X} NONE\n", address),
            };
            board.write(line.as_bytes());
        }
        if es8311 {
            let line = match mic::set_es8311_mic_gain(&mut BoardI2c { board: &mut *board, address: ES8311_ADDRESS }, gain) {
                Ok(()) => text!(24, "MIC GAIN {} DB\n", mic::mic_gain_register(gain) as u32 * 6),
                Err(()) => text!(24, "MIC GAIN ERROR\n"),
            };
            board.write(line.as_bytes());
        }
        match board.mic_start(mic::capture_bytes(ms)) {
            Ok(()) => {
                self.mic = MicState::Recording { since: board.now_ms() };
                board.write(text!(32, "MIC RECORDING {} MS\n", ms).as_bytes());
            }
            Err(()) => Self::write_literal(board, "MIC UNAVAILABLE\n"),
        }
    }

    fn tend_mic<B: Board>(&mut self, board: &mut B, now: u32) {
        match &mut self.mic {
            MicState::Idle => {}
            MicState::Recording { since } => {
                let since = *since;
                match board.mic_take() {
                    None => {}
                    Some(Err(reason)) => {
                        Self::write_value_line(board, "MIC ERROR ", reason.as_bytes());
                        self.mic = MicState::Idle;
                    }
                    Some(Ok(capture)) => {
                        // Much longer than asked for means samples were lost on the way in.
                        let line = text!(48, "MIC CAPTURED {} MS {} BYTES\n", now.wrapping_sub(since), capture.len());
                        board.write(line.as_bytes());
                        for (index, [left, right]) in mic::levels(&capture).iter().enumerate() {
                            let at = index as u32 * mic::LEVEL_WINDOW_MS;
                            let line = text!(64, "MIC LEVEL {} L {} {} R {} {}\n", at, left.rms, left.peak, right.rms, right.peak);
                            board.write(line.as_bytes());
                        }
                        let line = text!(48, "MIC BEGIN {} {} 16 {}\n", SAMPLE_RATE, mic::CHANNELS, capture.len());
                        board.write(line.as_bytes());
                        self.mic = MicState::Sending { capture, sent: 0 };
                    }
                }
            }
            // One line per pass, so the main loop keeps running while a minute of lines goes out over the UART.
            MicState::Sending { capture, sent } if *sent < capture.len() => {
                let end = (*sent + mic::DATA_CHUNK_BYTES).min(capture.len());
                let mut line = alloc::format!("MIC DATA {} ", *sent / mic::DATA_CHUNK_BYTES);
                line.push_str(&mic::encode_base64(&capture[*sent..end]));
                // One write, so the newline can't be dropped apart from its line.
                line.push('\n');
                board.write(line.as_bytes());
                *sent = end;
            }
            MicState::Sending { capture, .. } => {
                let line = text!(48, "MIC END {} {}\n", capture.len(), crc32(0, capture));
                board.write(line.as_bytes());
                self.mic = MicState::Idle;
            }
        }
    }

    fn set_link_lost<B: Board>(&mut self, board: &mut B, lost: bool) {
        if lost && !self.link_lost {
            // Whoever offered voice is gone; the next link offers it again if it can.
            self.set_voice_available(board, false, None, None);
        }
        self.link_lost = lost;
        let now = board.now_ms();
        self.display.set_link_lost(board, &scene!(self, now), lost);
    }

    fn set_mode<B: Board>(&mut self, board: &mut B, mode: Mode) {
        if self.display.mode() == mode {
            return;
        }
        let now = board.now_ms();
        self.display.set_mode(board, &scene!(self, now), mode);
        Self::write_value_line(board, "MODE ", mode.name().as_bytes());
    }

    fn refresh<B: Board>(&mut self, board: &mut B) {
        let now = board.now_ms();
        self.display.refresh(board, &scene!(self, now));
    }

    fn report_pomodoro<B: Board>(board: &mut B, what: &str) {
        Self::write_value_line(board, "POMODORO ", what.as_bytes());
    }

    /// Every announcement goes out through here: draw a line from the current Character's pool for
    /// the occasion, or fall back to the built-in line. When muted it only logs a line.
    fn announce<B: Board>(&mut self, board: &mut B, occasion: Occasion) {
        let label = occasion_label(occasion);
        if self.muted {
            Self::write_value_line(board, "AUDIO MUTED ", label.as_bytes());
            return;
        }
        // A firmware update is silent: the box restarts at its end, and the news comes again after (ADR-0016).
        if self.transfer.kind() == Some(transfer::Kind::Firmware) {
            Self::write_value_line(board, "AUDIO UPDATING ", label.as_bytes());
            return;
        }
        // While a write is about to start, the partition is no longer trusted.
        let pick = if self.pending_voice_begin.is_some() { None } else { self.voices.pick(occasion, &mut self.picker) };
        self.play_announcement(board, occasion, pick);
    }

    /// Plays the line picked for an occasion, or the built-in one for None.
    fn play_announcement<B: Board>(&mut self, board: &mut B, occasion: Occasion, pick: Option<Pick>) {
        let label = occasion_label(occasion);
        if self.muted {
            Self::write_value_line(board, "AUDIO MUTED ", label.as_bytes());
            return;
        }
        let (first, then) = match pick {
            Some(Pick { line, chime: Some(chime) }) => (Sound::Chime(chime), Some(Sound::Line(line))),
            Some(Pick { line, chime: None }) => (Sound::Line(line), None),
            None => match occasion.builtin() {
                Some(prompt) => (Sound::Builtin(prompt), None),
                None => {
                    Self::write_value_line(board, "AUDIO SILENT ", label.as_bytes());
                    return;
                }
            },
        };
        // An announcement or the Pomodoro chime wins over a spoken reply: the reply stops and the rest of its turn
        // stays text only. The announcement is the box's own news and is short; queued behind a reply it
        // could come half a minute late, and two voices taking turns would be one too many.
        self.stop_reply(board);
        // It also cuts off a brief that has begun; one still waiting to begin plays after it.
        if matches!(self.brief, Some((_, true))) {
            board.reply_audio(ReplyAudio::Skip);
        }
        let queued = self.audio_ready && board.play(first).is_ok() && then.is_none_or(|sound| board.play(sound).is_ok());
        if queued {
            Self::write_value_line(board, "AUDIO QUEUED ", label.as_bytes());
        } else {
            Self::write_literal(board, "AUDIO ERROR\n");
        }
    }

    /// Volume is the device's own fact and the app's slider is just a remote: report a line after a change, and on hello too.
    fn announce_volume<B: Board>(&self, board: &mut B) {
        let line = text!(24, "VOLUME {}\n", self.volume % 1000);
        board.write(line.as_bytes());
    }

    /// Which screens the box draws (ADR-0021): reported after a change, and on hello.
    fn announce_screens<B: Board>(&self, board: &mut B) {
        Self::write_value_line(board, "SCREENS ", self.display.screens().name());
    }

    /// Draws, saves and reports the screens the app picked. An unknown style changes nothing.
    fn set_screens<B: Board>(&mut self, board: &mut B, style: Option<&str>, now: u32) {
        if let Some(style) = style {
            match Screens::parse(style) {
                Some(screens) => {
                    self.display.set_screens(board, &scene!(self, now), screens);
                    if !self.save_settings(board) {
                        Self::write_literal(board, "SCREENS SAVE ERROR\n");
                    }
                }
                None => Self::write_literal(board, "SCREENS ERROR\n"),
            }
        }
        self.announce_screens(board);
    }

    /// Which decoration the box draws over its screens (ADR-0022): reported after a change, and on hello.
    fn announce_decoration<B: Board>(&self, board: &mut B) {
        Self::write_value_line(board, "DECORATION ", self.display.decoration().name());
    }

    /// Draws, saves and reports the decoration the app picked. An unknown one changes nothing.
    fn set_decoration<B: Board>(&mut self, board: &mut B, name: Option<&str>, now: u32) {
        if let Some(name) = name {
            match Decoration::parse(name) {
                Some(decoration) => {
                    self.display.set_decoration(board, &scene!(self, now), decoration);
                    if !self.save_settings(board) {
                        Self::write_literal(board, "DECORATION SAVE ERROR\n");
                    }
                }
                None => Self::write_literal(board, "DECORATION ERROR\n"),
            }
        }
        self.announce_decoration(board);
    }

    fn save_settings<B: Board>(&mut self, board: &mut B) -> bool {
        let settings = Settings { tally: self.pomodoro.tally(), volume: self.volume, screens: self.display.screens(), decoration: self.display.decoration() };
        match self.settings.as_mut() {
            Some(store) => store.save(board.flash(), &settings).is_ok(),
            None => false,
        }
    }

    /// When today's record changes, save it once and report a line to the Mac. It happens a few times a day.
    fn save_tally<B: Board>(&mut self, board: &mut B) {
        let tally = self.pomodoro.tally();
        let line = text!(48, "POMODORO TODAY {} {}S DAY {}\n", tally.completed % 10000, tally.focus_s % 1_000_000, tally.day % 100_000_000);
        board.write(line.as_bytes());
        if !self.save_settings(board) {
            Self::write_literal(board, "TALLY SAVE ERROR\n");
        }
    }

    /// Brings the pomodoro to the front; if it is already there, just redraws.
    fn show_pomodoro<B: Board>(&mut self, board: &mut B) {
        if self.display.mode() == Mode::Pomodoro {
            self.refresh(board);
        } else {
            self.set_mode(board, Mode::Pomodoro);
        }
    }

    fn tick_buttons<B: Board>(&mut self, board: &mut B) {
        let Some(buttons) = self.buttons.as_mut() else {
            return;
        };
        let (k0, expander) = board.read_buttons();
        let events = buttons.update(k0, expander, board.now_ms());
        for event in events.into_iter().flatten() {
            self.on_button(board, event);
        }
    }

    fn tick_touch<B: Board>(&mut self, board: &mut B) {
        let now = board.now_ms();
        let Some((_, gestures, next_read)) = self.touch.as_mut() else {
            return;
        };
        if (now.wrapping_sub(*next_read) as i32) < 0 {
            return;
        }
        *next_read = now.wrapping_add(touch::POLL_MS);
        let sample = board.read_touch().and_then(|report| touch::parse_report(&report));
        match gestures.update(sample, now) {
            Some(Gesture::Tap(point)) => self.on_tap(board, point),
            Some(Gesture::Swipe(direction)) => self.on_swipe(board, direction),
            None => {}
        }
    }

    /// A swipe up or down turns the task cards' page (#155). Like a tap, it counts as a key press for Leisure and
    /// Boredom, and in Leisure only calls the buddy back.
    fn on_swipe<B: Board>(&mut self, board: &mut B, direction: Direction) {
        let now = board.now_ms();
        Self::write_literal(board, if direction == Direction::Up { "SWIPE UP\n" } else { "SWIPE DOWN\n" });
        self.leisure.note_activity(now);
        if self.display.mode() == Mode::Leisure {
            self.leisure.tick(now);
            self.set_mode(board, Mode::Duty);
            return;
        }
        self.turn_page(board, direction == Direction::Up);
    }

    fn turn_page<B: Board>(&mut self, board: &mut B, forward: bool) {
        let now = board.now_ms();
        if let Some((page, pages)) = self.display.turn_page(board, &scene!(self, now), forward) {
            let line = text!(24, "CARDS PAGE {}/{}\n", page + 1, pages);
            board.write(line.as_bytes());
        }
    }

    /// A tap (ADR-0019). It counts as a key press for Leisure and Boredom, so in Leisure it only calls the buddy
    /// back, waking a screen dimmed for the night. Otherwise it acts on what it landed on: a menu row is selected
    /// and acted on, a key hint is that key, the dimmed screen around the menu closes it, the buddy is petted.
    /// Anything that changes state can also be done with the keys.
    fn on_tap<B: Board>(&mut self, board: &mut B, point: touch::Point) {
        let now = board.now_ms();
        let line = text!(24, "TAP {} {}\n", point.x, point.y);
        board.write(line.as_bytes());
        // A transfer's panel covers everything, and only a long K2 cancels it.
        if self.transfer.active() {
            return;
        }
        self.leisure.note_activity(now);
        if self.display.mode() == Mode::Leisure {
            self.leisure.tick(now);
            self.set_mode(board, Mode::Duty);
            return;
        }
        let Some(target) = self.display.target_at(point.x, point.y) else {
            return;
        };
        self.display.highlight(board, &scene!(self, now), target);
        match target {
            Target::Row(index) => {
                let action = self.menu.tap_row(index, self.menu_context(now), now);
                self.on_menu_action(board, action);
            }
            Target::Hint(index) => {
                let key = self.menu.view().and_then(|view| self.menu_panel(view, now).hints.get(index).map(|hint| hint.0));
                let event = match key {
                    Some(b"K0") => ButtonEvent::K0Short,
                    Some(b"K1") => ButtonEvent::K1Short,
                    Some(b"K2") => ButtonEvent::K2Short,
                    _ => return,
                };
                self.on_button(board, event);
            }
            // Tapping away from the menu closes it, as K2 does.
            Target::OutsidePanel => self.on_button(board, ButtonEvent::K2Short),
            Target::Buddy => self.display.pet(board, &scene!(self, now)),
            Target::PageLine => self.turn_page(board, true),
            // The daemon opens that card's agent, as K2 opens the most pressing one.
            Target::Card(index) => {
                if let Some(id) = self.display.card_id(index) {
                    let line = text!(80, "{{\"version\":1,\"event\":\"focus\",\"task\":\"{}\"}}\n", core::str::from_utf8(id).unwrap_or_default());
                    board.write(line.as_bytes());
                    self.stop_brief(board);
                }
            }
        }
    }

    /// Each of the three keys does one thing regardless of mode: K0 is the pomodoro key, K1
    /// switches between duty and pomodoro (long press opens the menu), and K2 asks the Mac to
    /// open the source. While the menu is open the keys are its own (menu.rs). In leisure mode any key first calls the buddy back to duty and then does
    /// its own job: leisure hides nothing that needs a look first.
    fn on_button<B: Board>(&mut self, board: &mut B, event: ButtonEvent) {
        let now = board.now_ms();
        if event == ButtonEvent::K0Down {
            return self.start_pre_roll(board);
        }
        // K0's next event ends the pre-roll: a long press records on from it; anything else stops the microphone.
        let pre_rolled = matches!(event, ButtonEvent::K0Short | ButtonEvent::K0Long | ButtonEvent::K0LongEnd) && core::mem::take(&mut self.pre_roll);
        if pre_rolled && event != ButtonEvent::K0Long {
            self.stop_voice_mic(board);
        }
        // While a transfer comes in only a long K2 counts: it cancels (ADR-0016).
        if self.transfer.active() {
            if event == ButtonEvent::K2Long {
                self.transfer.cancel();
                Self::transfer_error(board, transfer::Error::Cancelled);
                Self::write_literal(board, "XFER CANCELLED\n");
                self.after_transfer(board);
                self.show_overlay(board);
            }
            return;
        }
        // Letting go of K0 after a long press only ends a recording.
        if event == ButtonEvent::K0LongEnd {
            if self.voice.listening() {
                self.end_recording(board, now);
            }
            return;
        }
        // The voice command's overlay: while recording only K2 (cancel) counts; afterwards K2 closes it, a
        // long K0 starts the next command, and any other key closes it and then does its own job.
        if self.voice.is_open() {
            match event {
                ButtonEvent::K2Short => return self.close_voice(board),
                _ if self.voice.listening() => return,
                ButtonEvent::K0Long if self.voice.available() => {}
                _ => self.close_voice(board),
            }
        }
        if self.menu.is_open() {
            self.leisure.note_activity(now);
            let action = self.menu.key(event, self.menu_context(now), now);
            self.on_menu_action(board, action);
            return;
        }
        let mode_before = self.display.mode();
        self.leisure.note_activity(now);
        if mode_before == Mode::Leisure {
            self.leisure.tick(now);
            self.set_mode(board, Mode::Duty);
        }

        match event {
            ButtonEvent::K2Short => {
                // The user is on the way to the session: no need to go on about it.
                self.stop_brief(board);
                Self::write_literal(board, "{\"version\":1,\"event\":\"button\",\"button\":\"K2\",\"action\":\"press\"}\n");
                return;
            }
            ButtonEvent::K2Long => {
                self.toggle_mute(board);
                return;
            }
            ButtonEvent::K1Short => {
                self.set_mode(board, if mode_before == Mode::Pomodoro { Mode::Duty } else { Mode::Pomodoro });
                return;
            }
            ButtonEvent::K1Long => {
                self.menu.open(self.menu_context(now), now);
                Self::write_literal(board, "MENU OPEN\n");
                self.show_overlay(board);
                return;
            }
            ButtonEvent::K0Down | ButtonEvent::K0Short | ButtonEvent::K0Long | ButtonEvent::K0LongEnd => {}
        }

        // While the computer offers voice commands, a long K0 is push-to-talk; giving up a phase is then in
        // the menu (ADR-0017). With voice off and Pomodoro idle, it shows why voice is off, if the computer said.
        if event == ButtonEvent::K0Long {
            if self.voice.available() {
                self.start_recording(board, now, pre_rolled);
            } else if self.pomodoro.view(now).is_idle() && self.voice.show_why_off(now) {
                self.show_overlay(board);
            } else {
                self.stop_phase(board);
            }
            return;
        }
        let before = self.pomodoro.view(now);
        let break_phase = before.phase == Phase::Break;
        self.pomodoro.toggle(now);
        if before.run == Run::Pending {
            Self::report_pomodoro(board, if break_phase { "BREAK START" } else { "FOCUS START" });
            // Starting a phase brings the pomodoro to the front: the ring starting to move is the feedback.
            self.show_pomodoro(board);
            return;
        }
        // Pause and resume don't change scenes; the badge in the top right of the buddy scene flashes along.
        Self::report_pomodoro(board, if before.run == Run::Paused { "RESUMED" } else { "PAUSED" });
        self.refresh(board);
    }

    /// Gives up the current Pomodoro phase: K0 long, or STOP FOCUS in the menu.
    fn stop_phase<B: Board>(&mut self, board: &mut B) {
        let before = self.pomodoro.view(board.now_ms());
        if before.is_idle() {
            return;
        }
        self.pomodoro.stop();
        let skipped = before.phase == Phase::Break && before.run == Run::Pending;
        Self::report_pomodoro(board, if skipped { "BREAK SKIPPED" } else { "STOPPED" });
        self.refresh(board);
    }

    /// K2 long, or MUTE in the menu.
    fn toggle_mute<B: Board>(&mut self, board: &mut B) {
        self.muted = !self.muted;
        // Muting silences a reply at once; unmuting doesn't bring back the rest of that turn.
        if self.muted {
            self.stop_reply(board);
            self.stop_brief(board);
        }
        let now = board.now_ms();
        let muted = self.muted;
        self.display.set_muted(board, &scene!(self, now), muted);
        Self::write_literal(board, if muted { "MUTE ON\n" } else { "MUTE OFF\n" });
    }

    /// Sets, saves and reports the volume: the app's slider and the menu both land here.
    fn set_volume_level<B: Board>(&mut self, board: &mut B, level: u32) {
        let level = clamp_volume(level);
        let saved = match board.set_volume(level) {
            Ok(()) => {
                self.volume = level;
                self.save_settings(board)
            }
            Err(_) => false,
        };
        if !saved {
            Self::write_literal(board, "VOLUME ERROR\n");
        }
        self.announce_volume(board);
    }

    fn menu_context(&self, now: u32) -> MenuContext {
        MenuContext {
            phase_active: !self.pomodoro.view(now).is_idle(),
            paired: self.link.as_ref().map_or(0, |(_, link)| link.paired.len()),
            identity: self.link.is_some(),
        }
    }

    fn on_menu_action<B: Board>(&mut self, board: &mut B, action: MenuAction) {
        match action {
            MenuAction::None => return,
            MenuAction::Redraw => {}
            MenuAction::Close => Self::write_literal(board, "MENU CLOSED\n"),
            MenuAction::StopPhase => {
                Self::write_literal(board, "MENU CLOSED\n");
                self.show_overlay(board);
                self.stop_phase(board);
            }
            // The preview goes through announce, so it is silent when muted, like the app's.
            MenuAction::StepVolume => {
                self.set_volume_level(board, menu::next_volume(self.volume));
                self.announce(board, Occasion::Done);
            }
            MenuAction::ToggleMute => self.toggle_mute(board),
            MenuAction::ForgetComputers => self.forget_computers(board),
            MenuAction::NewIdentity => {
                Self::write_literal(board, "MENU CLOSED\n");
                self.show_overlay(board);
                return self.new_identity(board);
            }
        }
        self.show_overlay(board);
    }

    /// Something that needs the user takes the screen back from the menu and from a voice command (a
    /// recording is given up).
    fn close_overlays<B: Board>(&mut self, board: &mut B) {
        self.close_menu(board);
        if self.voice.is_open() {
            self.close_voice(board);
        }
    }

    fn close_menu<B: Board>(&mut self, board: &mut B) {
        if self.menu.is_open() {
            self.menu.close();
            Self::write_literal(board, "MENU CLOSED\n");
            self.show_overlay(board);
        }
    }

    /// An Agent's news during a voice command waits for the overlay to close; the worst of what waits is said.
    fn hold_for_voice<B: Board>(&mut self, board: &mut B, occasion: Occasion) {
        let rank = |occasion: Occasion| match occasion.fallback().unwrap_or(occasion) {
            Occasion::Failed => 2,
            Occasion::InputRequired => 1,
            _ => 0,
        };
        if self.voice_held.is_none_or(|held| rank(occasion) > rank(held)) {
            self.voice_held = Some(occasion);
        }
        Self::write_value_line(board, "AUDIO HELD ", occasion_label(occasion).as_bytes());
        self.show_overlay(board);
    }

    /// Once the voice overlay is gone, says what was held back during it.
    fn release_held<B: Board>(&mut self, board: &mut B) {
        if !self.voice.is_open()
            && let Some(occasion) = self.voice_held.take()
        {
            self.announce(board, occasion);
        }
    }

    /// The panel over the screen now: the menu, a voice command or a transfer.
    pub fn overlay(&self) -> Option<&Panel> {
        self.display.panel()
    }

    /// A transfer coming in covers everything else: how far along it is, and how to cancel it (ADR-0016).
    fn transfer_panel(&self) -> Option<Panel> {
        let kind = self.transfer.kind()?;
        let title: &[u8] = match kind {
            transfer::Kind::Firmware => b"UPDATING",
            transfer::Kind::Character => b"NEW CHARACTER",
        };
        let (percent, line) = match self.transfer.erasing() {
            Some(_) => (0, alloc::vec::Vec::from(&b"GETTING READY"[..])),
            None => {
                let percent = self.transfer.percent().unwrap_or(0);
                (percent, crate::text!(8, "{percent}%").as_bytes().to_vec())
            }
        };
        Some(Panel {
            kind: PanelKind::Progress(percent),
            title: title.to_vec(),
            lines: alloc::vec![(line, alloc::vec::Vec::new(), Tone::Plain)],
            selected: None,
            // A hint shows at most 12 characters.
            hints: alloc::vec![(&b"K2"[..], &b"HOLD: CANCEL"[..])],
        })
    }

    /// Hands the display the panel for what the menu shows now, or the voice command's overlay, or none.
    fn show_overlay<B: Board>(&mut self, board: &mut B) {
        let now = board.now_ms();
        if let Some(panel) = self.transfer_panel() {
            return self.display.set_panel(board, &scene!(self, now), Some(panel));
        }
        let panel = match self.menu.view() {
            Some(view) => Some(self.menu_panel(view, now)),
            None => self.voice.panel(now).map(|mut panel| {
                let waiting: Option<&[u8]> = match self.voice_held.map(|held| held.fallback().unwrap_or(held)) {
                    Some(Occasion::Failed) => Some(b"AN AGENT FAILED"),
                    Some(Occasion::InputRequired) => Some(b"AN AGENT NEEDS YOU"),
                    _ => None,
                };
                if let Some(waiting) = waiting {
                    panel.lines.push((waiting.to_vec(), Vec::new(), Tone::Warn));
                }
                panel
            }),
        };
        self.display.set_panel(board, &scene!(self, now), panel);
    }

    fn write_voice<B: Board>(board: &mut B, out: impl IntoIterator<Item = VoiceOut>) {
        for out in out {
            match out {
                VoiceOut::Line(line) => board.write(line.as_bytes()),
                VoiceOut::Data(line) => board.write_stream(line.as_bytes()),
            }
        }
    }

    /// `voice.available` (with why voice is off, if the computer says), a new link or a lost one.
    fn set_voice_available<B: Board>(&mut self, board: &mut B, on: bool, reason: Option<&str>, message: Option<&str>) {
        let out = self.voice.offer(on, reason, message, board.now_ms());
        self.display.set_voice_offered(self.voice.available());
        Self::write_voice(board, out);
        self.stop_voice_mic(board);
        if !on {
            self.stop_reply(board);
        }
        self.show_overlay(board);
    }

    /// K0 went down where a long press would start a voice command: the microphone starts now, so the turn has
    /// what was said before the long press fires. The samples wait on the board until then. A short press only
    /// runs the microphone while K0 is down; any sound playing goes on.
    fn start_pre_roll<B: Board>(&mut self, board: &mut B) {
        if self.voice.available() && !self.voice.listening() && !self.transfer.active() && !self.menu.is_open() {
            self.pre_roll = self.start_voice_mic(board);
        }
    }

    /// The microphone at voice gain, unless the diagnostic has it; false where it can't start.
    fn start_voice_mic<B: Board>(&mut self, board: &mut B) -> bool {
        // A box without the ES8311 (the NS4168 variant) has no gain to set; its microphone, if any, is untested.
        let _ = mic::set_es8311_mic_gain(&mut BoardI2c { board: &mut *board, address: ES8311_ADDRESS }, voice_command::GAIN_DB);
        self.voice_mic = matches!(self.mic, MicState::Idle) && board.voice_start().is_ok();
        self.voice_waiting.clear();
        self.voice_mic
    }

    /// K0 held while voice is offered: the microphone at voice gain (running since K0 went down, if it could),
    /// any sound stopped so the box doesn't hear itself (a spoken reply too: a new command interrupts the last
    /// one's answer), and a new turn.
    fn start_recording<B: Board>(&mut self, board: &mut B, now: u32, pre_rolled: bool) {
        self.voice.cancel();
        self.stop_reply(board);
        self.stop_brief(board);
        let started = pre_rolled || {
            self.stop_voice_mic(board);
            self.start_voice_mic(board)
        };
        if started {
            board.stop_audio();
            self.voice_fed = (now, 0);
            let start = self.voice.start(now);
            Self::write_voice(board, [start]);
            self.reply_turn = Some(self.voice.turn());
        } else {
            self.voice.no_microphone(now);
        }
        self.show_overlay(board);
    }

    /// What the board has, handed to the turn: all of it at the end, otherwise two lines' worth at once and then
    /// no faster than `CATCH_UP` times real time, so the second heard before the long press doesn't go out in
    /// one burst the network buffers would drop.
    fn take_voice_samples<B: Board>(&mut self, board: &mut B, now: u32, all: bool) {
        board.voice_take(&mut self.voice_waiting);
        let (since, fed) = &mut self.voice_fed;
        let allowed = 2 * voice_command::SAMPLES_PER_LINE as u32 + now.wrapping_sub(*since) * (voice_command::SAMPLE_RATE / 1000) * voice_command::CATCH_UP;
        let count = if all { self.voice_waiting.len() } else { (allowed.saturating_sub(*fed) as usize).min(self.voice_waiting.len()) };
        *fed += count as u32;
        let samples: Vec<i16> = self.voice_waiting.drain(..count).collect();
        let out = self.voice.push(&samples);
        Self::write_voice(board, out);
    }

    /// K0 let go, or the 30 s are up: the last samples, then `VOICE END` (or `VOICE CANCEL` if it was short).
    fn end_recording<B: Board>(&mut self, board: &mut B, now: u32) {
        self.take_voice_samples(board, now, true);
        let out = self.voice.release(now);
        Self::write_voice(board, out);
        self.stop_voice_mic(board);
        self.show_overlay(board);
    }

    /// K2, or something that needs the user: the overlay closes, and a recording is given up.
    fn close_voice<B: Board>(&mut self, board: &mut B) {
        let out = self.voice.cancel();
        Self::write_voice(board, out);
        self.stop_voice_mic(board);
        self.stop_reply(board);
        self.show_overlay(board);
        self.release_held(board);
    }

    /// Stops the turn's spoken replies, and ignores the rest of its audio.
    fn stop_reply<B: Board>(&mut self, board: &mut B) {
        if self.reply_turn.take().is_some() {
            board.reply_audio(ReplyAudio::Stop);
        }
    }

    /// `voice.audio`: a chunk of a spoken reply's MP3, or its end, for the turn being played. While muted the
    /// replies are only shown. A chunk that doesn't decode is a chunk lost: the next one's `seq` gives it away.
    fn on_voice_audio<B: Board>(&mut self, board: &mut B, fields: &BTreeMap<alloc::string::String, Value>) {
        let field = |key| number(fields, key).filter(|value| *value >= 0.0).map(|value| value as u32);
        let (Some(turn), Some(reply), Some(seq)) = (field("turn"), field("reply"), field("seq")) else { return };
        if self.reply_turn != Some(turn) {
            return;
        }
        if fields.get("end") == Some(&Value::Bool(true)) {
            // Synthesis failed or was cut short: what came plays, and the log says it isn't the whole reply.
            if fields.get("error").is_some() {
                let line = text!(48, "VOICE AUDIO CUT SHORT {} {}\n", turn, reply);
                board.write(line.as_bytes());
            }
        }
        if !self.muted {
            Self::play_piece(board, fields, reply, seq);
        }
    }

    /// Hands the player one `voice.audio` or `brief.audio`: the next bytes, or the end.
    fn play_piece<B: Board>(board: &mut B, fields: &BTreeMap<alloc::string::String, Value>, reply: u32, seq: u32) {
        if fields.get("end") == Some(&Value::Bool(true)) {
            return board.reply_audio(ReplyAudio::End { reply, seq });
        }
        let Some(data) = string(fields, "data") else { return };
        let mut bytes = alloc::vec![0u8; data.len() / 4 * 3 + 3];
        let Some(count) = decode_base64(data.as_bytes(), &mut bytes) else { return };
        bytes.truncate(count);
        board.reply_audio(ReplyAudio::Chunk { reply, seq, data: bytes });
    }

    /// `brief.audio`: a piece of a spoken brief (docs/briefs.md). The player holds it until the line before it is
    /// over. The box plays it in every mode, as it does the line, but not while muted, during a voice command (its
    /// line is held back too) or while a transfer or a voice pack comes in.
    fn on_brief_audio<B: Board>(&mut self, board: &mut B, fields: &BTreeMap<alloc::string::String, Value>) {
        let field = |key| number(fields, key).filter(|value| *value >= 0.0).map(|value| value as u32);
        let (Some(brief), Some(seq)) = (field("brief"), field("seq")) else { return };
        if self.brief.is_none_or(|(newest, _)| newest != brief) {
            let busy = self.voice.is_open() || self.transfer.active() || self.pending_voice_begin.is_some() || self.voices.writing();
            let plays = self.audio_ready && !self.muted && !busy;
            self.brief = Some((brief, plays));
            let line = text!(32, "BRIEF {} {}\n", if plays { "PLAYS" } else { "DROPPED" }, brief);
            board.write(line.as_bytes());
        }
        if matches!(self.brief, Some((_, true))) {
            Self::play_piece(board, fields, brief, seq);
        }
    }

    /// Stops the brief being spoken and any waiting, and ignores what is still to come of the newest.
    fn stop_brief<B: Board>(&mut self, board: &mut B) {
        if let Some((_, plays @ true)) = &mut self.brief {
            *plays = false;
            board.reply_audio(ReplyAudio::Stop);
        }
    }

    fn stop_voice_mic<B: Board>(&mut self, board: &mut B) {
        if self.voice_mic && !self.voice.listening() && !self.pre_roll {
            board.voice_stop();
            self.voice_mic = false;
            self.voice_waiting = Vec::new();
        }
    }

    /// Each pass: stream what the microphone has, end the recording at 30 s, move the meter, and close the
    /// overlay when its time is up.
    fn tend_voice<B: Board>(&mut self, board: &mut B, now: u32) {
        if self.voice.listening() {
            self.take_voice_samples(board, now, false);
            if self.voice.due(now) {
                self.end_recording(board, now);
            }
            self.show_overlay(board);
        } else if self.voice.waiting() && self.menu.view().is_none() {
            self.show_overlay(board);
        }
        // The text stays up while a reply is still being spoken; when it goes, so does what is left to say.
        if !board.reply_speaking() && self.voice.expire(now) {
            self.stop_reply(board);
            self.show_overlay(board);
        }
        // However the overlay went (expired, K2, a lost link, voice withdrawn), what was held back is said now.
        self.release_held(board);
        self.stop_voice_mic(board);
    }

    /// `voice.heard`, `voice.reply`, `voice.done` and `voice.error` for a turn; `message` is the envelope's.
    fn on_voice_turn<B: Board>(&mut self, board: &mut B, fields: &BTreeMap<alloc::string::String, Value>, event: &str, message: Option<&str>) {
        let Some(turn) = number(fields, "turn").filter(|turn| *turn >= 0.0) else { return };
        let text = if event == "voice.error" { message } else { string(fields, "text") };
        let now = board.now_ms();
        if self.voice.event(event, turn as u32, text, string(fields, "reason"), now) {
            self.stop_voice_mic(board);
            self.show_overlay(board);
        }
    }

    /// What the menu draws for a view.
    pub fn menu_panel(&self, view: View, now: u32) -> Panel {
        let line = |label: &[u8], value: &[u8], tone| (label.to_vec(), value.to_vec(), tone);
        match view {
            View::List => {
                let context = self.menu_context(now);
                let rows = Menu::rows(context);
                let selected = self.menu.selected(context);
                let volume = text!(4, "{}", self.volume % 1000);
                let paired = text!(4, "{}", context.paired % 100);
                let lines = rows
                    .iter()
                    .map(|row| match row {
                        Row::StopPhase if self.pomodoro.view(now).phase == Phase::Break => line(b"END BREAK", b"", Tone::Plain),
                        Row::StopPhase => line(b"STOP FOCUS", b"", Tone::Plain),
                        Row::Volume => line(b"VOLUME", volume.as_bytes(), Tone::Accent),
                        Row::Mute => line(b"MUTE", if self.muted { b"ON" } else { b"OFF" }, Tone::Accent),
                        Row::Computers => line(b"COMPUTERS", paired.as_bytes(), Tone::Dim),
                        Row::Network => line(b"NETWORK", b"OPEN", Tone::Dim),
                        Row::Status => line(b"STATUS", b"OPEN", Tone::Dim),
                    })
                    .collect();
                let verb: &'static [u8] = match rows[selected] {
                    Row::StopPhase => b"STOP",
                    Row::Volume => b"CHANGE",
                    Row::Mute => b"TOGGLE",
                    Row::Computers => b"OPEN",
                    Row::Network | Row::Status => b"OPEN",
                };
                Panel {
                    kind: PanelKind::List,
                    title: b"MENU".to_vec(),
                    lines,
                    selected: Some(selected),
                    hints: alloc::vec![(b"K1", b"NEXT"), (b"K0", verb), (b"K2", b"CLOSE")],
                }
            }
            View::Computers => {
                let context = self.menu_context(now);
                let rows = Menu::computers_rows(context);
                let selected = self.menu.computers_selected(context);
                let paired = text!(4, "{}", context.paired % 100);
                let lines = rows
                    .iter()
                    .map(|row| match row {
                        ComputersRow::ForgetAll => line(b"FORGET ALL", paired.as_bytes(), Tone::Accent),
                        ComputersRow::NewIdentity => line(b"NEW ID", b"", Tone::Plain),
                        ComputersRow::Back => line(b"BACK", b"", Tone::Dim),
                    })
                    .collect();
                let verb: &'static [u8] = match rows[selected] {
                    ComputersRow::Back => b"BACK",
                    _ => b"OPEN",
                };
                Panel {
                    kind: PanelKind::List,
                    title: b"COMPUTERS".to_vec(),
                    lines,
                    selected: Some(selected),
                    hints: alloc::vec![(b"K1", b"NEXT"), (b"K0", verb), (b"K2", b"CLOSE")],
                }
            }
            // What a new identity costs, then a second ask (#122). The look, voice and settings stay.
            View::NewIdentity => Panel {
                kind: PanelKind::Facts,
                title: b"NEW IDENTITY?".to_vec(),
                lines: alloc::vec![
                    line(b"COMPUTERS", b"PAIR AGAIN", Tone::Plain),
                    line(b"WIFI", b"SET AGAIN", Tone::Plain),
                    line(b"KEPT", b"LOOK VOICE", Tone::Dim),
                ],
                selected: None,
                hints: alloc::vec![(b"K0", b"NEXT"), (b"K1", b"BACK"), (b"K2", b"CLOSE")],
            },
            View::Sure => Panel {
                kind: PanelKind::Facts,
                title: b"SURE?".to_vec(),
                lines: alloc::vec![line(b"THE BOX GETS", b"A NEW KEY", Tone::Warn), line(b"THEN", b"RESTARTS", Tone::Plain)],
                selected: None,
                hints: alloc::vec![(b"K0", b"RESET"), (b"K1", b"BACK"), (b"K2", b"CLOSE")],
            },
            // The names are the computers' own and may not fit the 5x7 ASCII font, so only the count shows.
            View::Forget => {
                let paired = text!(4, "{}", self.menu_context(now).paired % 100);
                Panel {
                    kind: PanelKind::Facts,
                    title: b"FORGET ALL?".to_vec(),
                    lines: alloc::vec![
                        line(b"COMPUTERS", paired.as_bytes(), Tone::Plain),
                        line(b"TO PAIR AGAIN", b"PLUG IN", Tone::Dim),
                    ],
                    selected: None,
                    hints: alloc::vec![(b"K0", b"FORGET"), (b"K1", b"BACK"), (b"K2", b"CLOSE")],
                }
            }
            // Dimmed is what isn't working: no link, a network not joined, a Relay not connected.
            View::Network => {
                // The first network is the one joined last, so the one joined now while joined.
                let wifi = match self.wifi().first() {
                    None => line(b"WIFI", b"OFF", Tone::Dim),
                    Some(wifi) => line(b"WIFI", wifi.ssid.as_bytes(), if self.wifi_joined { Tone::Plain } else { Tone::Dim }),
                };
                let relay = if self.wifi().is_empty() {
                    line(b"RELAY", b"OFF", Tone::Dim)
                } else if self.relay_up {
                    line(b"RELAY", self.relay_name(), Tone::Plain)
                } else {
                    let mut down = self.relay_name().to_vec();
                    down.extend_from_slice(b" DOWN");
                    line(b"RELAY", &down, Tone::Dim)
                };
                Panel {
                    kind: PanelKind::Facts,
                    title: b"NETWORK".to_vec(),
                    lines: alloc::vec![self.link_line(now), wifi, relay],
                    selected: None,
                    hints: alloc::vec![(b"K0", b"BACK"), (b"K2", b"CLOSE")],
                }
            }
            View::Status => {
                let build_line = |label: &[u8], build: &[u8], tone| line(label, menu::short_build(build).as_bytes(), tone);
                let voice = self.voices.current_id().to_ascii_uppercase();
                let tally = self.pomodoro.tally();
                let minutes = tally.focus_s / 60;
                let today = if minutes >= 60 {
                    text!(24, "{} FOCUS {}H{:02}", tally.completed % 1000, minutes / 60 % 100, minutes % 60)
                } else {
                    text!(24, "{} FOCUS {}M", tally.completed % 1000, minutes)
                };
                Panel {
                    kind: PanelKind::Facts,
                    title: b"STATUS".to_vec(),
                    lines: alloc::vec![
                        build_line(b"FIRMWARE", &self.build, Tone::Plain),
                        build_line(b"APP", &self.daemon_build, if self.link_lost { Tone::Dim } else { Tone::Plain }),
                        self.link_line(now),
                        line(b"VOICE", voice.as_bytes(), Tone::Plain),
                        line(b"TODAY", today.as_bytes(), Tone::Plain),
                        line(b"TOUCH", self.touch_chip().as_bytes(), Tone::Plain),
                    ],
                    selected: None,
                    hints: alloc::vec![(b"K0", b"BACK"), (b"K2", b"CLOSE")],
                }
            }
        }
    }

    /// `LINK`: the way to the computer, or NO LINK.
    fn link_line(&self, now: u32) -> (Vec<u8>, Vec<u8>, Tone) {
        match self.link_path(now) {
            Some(path) => (b"LINK".to_vec(), path.label().to_vec(), Tone::Plain),
            None => (b"LINK".to_vec(), b"NO LINK".to_vec(), Tone::Dim),
        }
    }

    /// A phase end is an edge consumed once: play the voice once and bring the pomodoro to the
    /// front, since this is exactly when the user should glance at it. The next phase waits to
    /// start until the user presses K0.
    fn handle_pomodoro_transition<B: Board>(&mut self, board: &mut B, transition: Transition) {
        let focus_ended = match transition {
            Transition::Nothing => return,
            Transition::FocusEnded => true,
            Transition::BreakEnded => false,
        };
        Self::report_pomodoro(board, if focus_ended { "FOCUS END" } else { "BREAK END" });
        // The alarm waits for K0, which the menu would take.
        self.close_overlays(board);
        if focus_ended {
            self.save_tally(board);
        }
        if focus_ended {
            self.announce(board, Occasion::FocusDone);
        } else {
            self.announce(board, Occasion::BreakDone);
        }
        let now = board.now_ms();
        self.display.pomodoro_ended(&scene!(self, now));
        self.show_pomodoro(board);
    }

    /// Boredom accumulates on state, not on messages: agents at work, a running pomodoro or a
    /// lost link are not idle. After duty has been idle long enough, go to leisure; come back
    /// the moment something happens. In pomodoro mode, a still 25:00 waiting to start is as dull
    /// as idle duty and leaves after five minutes; a pause is the user stopping there on
    /// purpose, so only after half an hour is the user assumed gone. Either way it returns to
    /// duty first and then drifts into leisure naturally.
    fn tend_leisure<B: Board>(&mut self, board: &mut B) {
        let now = board.now_ms();
        let pomodoro = self.pomodoro.view(now);
        if !self.display.agent_idle() || pomodoro.run == Run::Running || self.link_lost || self.menu.is_open() || self.voice.is_open() {
            self.leisure.note_activity(now);
        }

        let mode = self.display.mode();
        let changed = self.leisure.tick(now);
        let leisure = self.leisure.view(now);
        // Report the level by difference, not by "did it change this time": the wake path advances the director elsewhere first.
        if leisure.tier != self.reported_tier {
            self.reported_tier = leisure.tier;
            Self::write_value_line(board, "LEISURE ", leisure.tier.name().as_bytes());
        } else if changed && mode == Mode::Leisure {
            Self::write_value_line(board, "LEISURE SKIT ", leisure.skit.name().as_bytes());
        }
        if leisure.lights_out != self.reported_lights_out {
            self.reported_lights_out = leisure.lights_out;
            Self::write_literal(board, if leisure.lights_out { "LEISURE LIGHTS OUT\n" } else { "LEISURE LIGHTS ON\n" });
        }

        if mode == Mode::Duty && leisure.tier != Tier::Alert {
            self.set_mode(board, Mode::Leisure);
        } else if mode == Mode::Leisure && leisure.tier == Tier::Alert {
            self.set_mode(board, Mode::Duty);
        } else if mode == Mode::Pomodoro {
            let pending = pomodoro.run == Run::Pending;
            if leisure.tier == Tier::Sleepy || (pending && leisure.tier == Tier::Bored) {
                self.set_mode(board, Mode::Duty);
            }
        }
    }

    /// Today's stats come with every state event, and the idle screen rotates through them.
    ///
    /// Taking them only from `agent.idle` isn't enough: after `task.done` the device returns to
    /// idle on its own, and that is exactly when the user glances over, so the cached stats
    /// must already include the task just finished.
    fn parse_stats(&mut self, fields: &BTreeMap<alloc::string::String, Value>) {
        let Some(Value::Array(items)) = fields.get("stats") else {
            return;
        };
        let lines: Vec<&str> = items.iter().filter_map(Value::as_str).take(MAX_STATS).collect();
        let bytes: Vec<&[u8]> = lines.iter().map(|line| line.as_bytes()).collect();
        self.display.set_stats(&bytes);
        // The number in the "7 DONE" line: in leisure it decides whether the buddy is tired or bored.
        let done = lines.iter().find(|line| line.contains("DONE")).map(|line| leading_number(line)).unwrap_or(0);
        self.leisure.set_done_count(done);
    }

    fn show_event<B: Board>(&mut self, board: &mut B, fields: &BTreeMap<alloc::string::String, Value>, event: &str, title: Option<&str>) {
        let task_items: Vec<&Map<alloc::string::String, Value>> = match fields.get("tasks") {
            Some(Value::Array(items)) => items.iter().filter_map(Value::as_object).collect(),
            _ => Vec::new(),
        };
        let mut tasks: Vec<TaskInput> = Vec::new();
        for item in task_items {
            if tasks.len() == MAX_TASKS {
                break;
            }
            let (Some(task_title), Some(status)) = (string(item, "title"), string(item, "status")) else {
                continue;
            };
            tasks.push(TaskInput {
                title: Some(task_title.as_bytes()),
                state: task_state(status),
                elapsed_s: number(item, "elapsed_s").map(|value| value as i32).unwrap_or(0),
                project: string(item, "project").map(str::as_bytes),
                // Only a short id of letters and digits goes back out in a JSON line as is.
                id: string(item, "id").filter(|id| id.len() <= 16 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())).map(str::as_bytes),
                icon: string(item, "agent").and_then(AgentIcon::for_agent),
            });
        }

        let now = board.now_ms();
        let (state, state_label, mut occasion) = match event {
            "task.start" => (State::Working, "WORKING", None),
            "agent.idle" => (State::Idle, "READY", None),
            "agent.input_required" => (State::InputRequired, "INPUT REQUIRED", Some(Occasion::InputRequired)),
            "task.done" => (State::Done, "DONE", Some(Occasion::Done)),
            "task.error" | "agent.blocked" => (State::Failed, "FAILED", Some(Occasion::Failed)),
            _ => return,
        };
        self.ready_deadline = if event == "task.done" { Some(now.wrapping_add(DONE_TO_IDLE_MS)) } else { None };

        if fields.get("suppress_audio") == Some(&Value::Bool(true)) {
            occasion = None;
        }
        match string(fields, "announcement") {
            Some("done") => occasion = Some(Occasion::Done),
            Some("failed") => occasion = Some(Occasion::Failed),
            _ => {}
        }
        // A special occasion only changes which pool the line comes from, and only for the ordinary
        // occasion it is a rarer reading of: a "first_done" on a needs-input event is ignored.
        if let Some(special) = string(fields, "occasion").and_then(Occasion::from_name)
            && special.fallback().is_some()
            && special.fallback() == occasion
        {
            occasion = Some(special);
        }

        let talking = self.voice.is_open();
        if matches!(state, State::InputRequired | State::Failed) && !self.display.shows(state, title.map(str::as_bytes)) {
            if talking {
                self.close_menu(board);
            } else {
                self.close_overlays(board);
            }
        }
        let shown = self.display.show_tasks(board, &scene!(self, now), state, title.map(str::as_bytes), &tasks, number(fields, "tasks_total").map_or(0, |total| total as usize));
        if shown.is_err() {
            Self::write_literal(board, "DISPLAY ERROR\n");
        } else {
            Self::write_value_line(board, "DISPLAY STATE ", state_label.as_bytes());
        }
        if let Some(occasion) = occasion {
            if talking {
                self.hold_for_voice(board, occasion);
            } else if self.end_speaks(occasion, now) {
                self.announce(board, occasion);
            } else {
                Self::write_value_line(board, "AUDIO MERGED ", occasion_label(occasion).as_bytes());
            }
        }
    }

    /// Needs input blocks the user, so it always speaks. A task end within the merge window of one already
    /// spoken stays on screen only, unless it is a failure following a done: the worse news still gets said.
    fn end_speaks(&mut self, occasion: Occasion, now: u32) -> bool {
        let failed = match occasion.fallback().unwrap_or(occasion) {
            Occasion::Done => false,
            Occasion::Failed => true,
            _ => return true,
        };
        let merged = self
            .last_end_spoken
            .is_some_and(|(spoken_failed, at)| now.wrapping_sub(at) < MERGE_WINDOW_MS && (spoken_failed || !failed));
        if !merged {
            self.last_end_spoken = Some((failed, now));
        }
        !merged
    }

    fn handle_line<B: Board>(&mut self, board: &mut B, line: &[u8]) {
        if line.is_empty() {
            return;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            Self::write_literal(board, "ERROR invalid_json\n");
            return;
        };
        // title may be absent, but if present it must be a string; the protocol envelope checks the rest.
        let title_ok = match value.get("title") {
            None => true,
            Some(title) => title.is_string(),
        };
        let parsed = if value.is_object() && title_ok { serde_json::from_value::<Event>(value).ok() } else { None };
        let Some(message) = parsed else {
            Self::write_literal(board, "ERROR invalid_message\n");
            return;
        };
        match message.validate() {
            Ok(()) => {}
            Err(ProtocolError::UnsupportedVersion(_)) => {
                Self::write_literal(board, "ERROR unsupported_version\n");
                return;
            }
            Err(_) => {
                Self::write_literal(board, "ERROR invalid_message\n");
                return;
            }
        }
        debug_assert_eq!(message.version, VERSION);
        let event = message.event.as_str();
        let fields = &message.extra;
        let now = board.now_ms();

        match event {
            // The heartbeat only proves the link is alive; it isn't shown or echoed, since a diagnostic
            // line every 5 seconds would drown the log. It also carries the Mac's build stamp: the
            // device may restart at any time, and a one-off handshake would be lost.
            "device.heartbeat" => {
                if let Some(build) = string(fields, "build") {
                    self.daemon_build = crate::text::truncated(build.as_bytes(), 47);
                }
                // The local hour also comes with the heartbeat: the device has no clock, so day and night are whatever the Mac says.
                if let Some(hour) = number(fields, "hour").map(|hour| hour as i32)
                    && hour != self.reported_hour
                {
                    self.reported_hour = hour;
                    self.leisure.set_hour(hour);
                    let line = text!(24, "CLOCK HOUR {}\n", hour % 100);
                    board.write(line.as_bytes());
                }
                // The local date also comes with the heartbeat: the pomodoro's daily record resets on it.
                if let Some(day) = number(fields, "day")
                    && day > 0.0
                    && self.pomodoro.set_day(day as u32)
                {
                    self.save_tally(board);
                    self.refresh(board);
                }
            }
            // A screenshot is a debugging action: it isn't agent activity and doesn't wake leisure.
            // Over the network the frame is copied and sent a line at a time from `poll` instead.
            "device.screenshot" if self.remote => {
                let now = board.now_ms();
                self.snapshot = Some((self.display.snapshot(board.frame()), now));
            }
            "device.screenshot" => {
                let display = &self.display;
                board.with_frame_and_output(&mut |frame, output| {
                    display.dump(frame, &mut |line| {
                        output(line);
                        output(b"\n");
                    });
                });
            }
            // The Mac asks when it first connects: mode, firmware build and voice are only reported
            // at boot or on change, and the daemon restarts more often than the device, so without
            // asking it would never know.
            // A new link starts with voice commands off; the computer offers them after this if it can.
            "device.hello" => {
                self.set_voice_available(board, false, None, None);
                // A daemon that restarted counts its briefs from 1 again.
                self.stop_brief(board);
                self.brief = None;
                self.announce_state(board);
            }
            // The daily greeting or a welcome back: a line and nothing else. It isn't agent activity,
            // so it neither changes the screen nor wakes leisure, and only those may be said this way.
            "buddy.say" => {
                let greeting = string(fields, "occasion")
                    .and_then(Occasion::from_name)
                    .filter(|occasion| occasion.builtin().is_none());
                if let Some(occasion) = greeting {
                    self.announce(board, occasion);
                }
            }
            // Blink-to-identify and voice pack writes are the app operating the device itself, so they aren't agent activity either.
            "device.identify" => {
                self.display.identify(now);
                Self::write_literal(board, "IDENTIFY\n");
            }
            // Volume: the app's slider lands here, goes to the codec and is saved; without a
            // level it is just a query. The preview goes through announce, so it is silent when
            // muted, same rule as every other announcement.
            "device.volume" => {
                match number(fields, "level") {
                    Some(level) => self.set_volume_level(board, if level < 0.0 { 0 } else { level as u32 }),
                    None => self.announce_volume(board),
                }
                // The app's slider can move while the menu shows the volume.
                self.show_overlay(board);
                if fields.get("preview") == Some(&Value::Bool(true)) {
                    self.announce(board, Occasion::Done);
                }
            }
            // Which screens the box draws, robot or korekore (ADR-0021); without a style it is just a query.
            "device.screens" => self.set_screens(board, string(fields, "style"), now),
            // The decoration over the screens, off, thanksgiving or christmas (ADR-0022); without a name it is just a query.
            "device.decoration" => self.set_decoration(board, string(fields, "name"), now),
            // Voice commands (docs/protocol.md): the computer offers them, then answers each turn.
            "voice.available" => {
                let on = fields.get("on") == Some(&Value::Bool(true));
                // `message` is the envelope's own field, not one of the extra ones.
                self.set_voice_available(board, on, string(fields, "reason"), message.message.as_deref());
            }
            "voice.heard" | "voice.reply" | "voice.done" | "voice.error" => self.on_voice_turn(board, fields, event, message.message.as_deref()),
            "voice.audio" => self.on_voice_audio(board, fields),
            "brief.audio" => self.on_brief_audio(board, fields),
            _ if event.starts_with("voice.") => self.handle_voice_event(board, fields, event),
            _ if event.starts_with("xfer.") => self.handle_transfer(board, fields, event),
            // Pairing is the computer at the other end of the cable telling the box who it is (ADR-0012).
            // Only over the cable: whoever is at the box decides who may link and which network it joins.
            "device.pair" | "device.unpair" | "device.pairs" | "device.wifi.set" | "device.wifi.forget" | "device.wifi.scan" | "device.relay.set" | "device.baud"
                if self.remote =>
            {
                Self::write_literal(board, "ERROR cable_only\n");
            }
            "device.pair" | "device.unpair" | "device.pairs" => self.handle_pairing(board, fields, event),
            "device.wifi.set" | "device.wifi.forget" => self.handle_wifi(board, fields, event),
            // Which Relay follows the computer on the cable, so a development build and a release reach the
            // same Relay as their box (docs/relay-protocol.md, "Which Relay").
            "device.relay.set" => self.handle_relay(board, fields),
            // The radio belongs to the device layer, which reports what it hears as `WIFI SEEN` lines.
            "device.wifi.scan" => self.scan_requested = true,
            // The UART bridge's speed (docs/protocol.md, "Link speed on the UART bridge"). The check only has to
            // arrive whole at the new rate, which the device layer sees; it is not agent activity.
            "device.baud" => {
                if let Some(rate) = number(fields, "rate").filter(|rate| *rate > 0.0) {
                    board.set_uart_rate(rate as u32);
                }
            }
            "device.baud.check" => {}
            // Microphone bring-up (docs/firmware-bringup.md): a diagnostic like the screenshot, so not agent
            // activity. Over the cable only: a recording is hundreds of lines.
            "device.edition" | "device.edition.preview" | "device.edition.restore" if self.edition.is_none() => {
                Self::write_literal(board, "ERROR no_edition\n");
            }
            "device.edition" => self.edition_card(board),
            "device.edition.preview" => {
                let pick = self.edition_voices.as_ref().and_then(|voices| voices.pick(Occasion::Done, &mut self.picker));
                self.play_announcement(board, Occasion::Done, pick);
            }
            "device.edition.restore" => self.start_restore(board),
            "device.mic.record" if self.remote => Self::write_literal(board, "ERROR cable_only\n"),
            "device.mic.record" => self.start_mic(board, fields),
            // Link self-test: send the received string's length and CRC back to the Mac to check for corrupted serial bytes.
            "device.echo" => {
                if let Some(data) = string(fields, "data") {
                    let reply = text!(96, "{{\"version\":1,\"event\":\"echo\",\"length\":{},\"crc\":{}}}\n", data.len(), crc32(0, data.as_bytes()));
                    board.write(reply.as_bytes());
                    // Echo the line back verbatim; the Mac compares byte by byte to see what the port actually received.
                    Self::write_value_line(board, "ECHO ", data.as_bytes());
                }
            }
            _ => {
                // As soon as an agent does something, the buddy comes straight back to duty.
                self.leisure.note_activity(now);
                if self.display.mode() == Mode::Leisure {
                    self.leisure.tick(now);
                    self.set_mode(board, Mode::Duty);
                }
                self.parse_stats(fields);
                Self::write_value_line(board, "EVENT ", event.as_bytes());
                if let Some(title) = &message.title {
                    Self::write_value_line(board, "TITLE ", title.as_bytes());
                }
                self.show_event(board, fields, event, message.title.as_deref());
            }
        }
    }

    /// Opens the link partition, making the box's key if this is its first boot with one. A box
    /// without the partition (the single-slot layout) has no key and can't be paired; it says nothing,
    /// and the missing `BOX KEY` line tells the computer so.
    fn load_link<B: Board>(&mut self, board: &mut B) {
        let Some(region) = find_partition(board.flash(), "link") else { return };
        match LinkStore::open(board.flash(), region) {
            Ok((store, Some(link))) => self.link = Some((store, link)),
            Ok((mut store, None)) => {
                let link = Link::new(self.entropy);
                if store.save(board.flash(), &link).is_err() {
                    return Self::write_literal(board, "LINK SAVE ERROR\n");
                }
                self.link = Some((store, link));
            }
            Err(_) => Self::write_literal(board, "LINK LOAD ERROR\n"),
        }
    }

    /// `BOX KEY`: the box's public key. Its presence also tells the computer this firmware can pair. `LINK NOISE`
    /// comes just before it: off the cable this firmware links only through a Noise session (ADR-0015), and a
    /// computer that has seen it never falls back to the clear for this box.
    fn announce_key<B: Board>(&self, board: &mut B) {
        if let Some((_, link)) = &self.link {
            Self::write_literal(board, "LINK NOISE\n");
            Self::write_value_line(board, "BOX KEY ", link::encode_key(&link.public_key()).as_bytes());
            if !link.wifi.is_empty() {
                self.report_wifi(board);
                if let Some(address) = &self.wifi_address {
                    Self::write_value_line(board, "WIFI ADDRESS ", address.as_bytes());
                }
            }
            Self::write_value_line(board, "RELAY URL ", self.relay_url().as_bytes());
        }
    }

    /// The networks the box knows, by name only: the passwords never leave the box. `WIFI NETWORKS <count>`
    /// starts the list and a `WIFI KNOWN <ssid>` follows for each, most recently joined first; then
    /// `WIFI NETWORK <ssid>` names the first, as firmware before several networks did (ADR-0023).
    fn report_wifi<B: Board>(&self, board: &mut B) {
        let networks = self.wifi();
        let Some(first) = networks.first() else {
            return Self::write_literal(board, "WIFI FORGOTTEN\n");
        };
        Self::write_value_line(board, "WIFI NETWORKS ", alloc::format!("{}", networks.len()).as_bytes());
        for wifi in networks {
            Self::write_value_line(board, "WIFI KNOWN ", wifi.ssid.as_bytes());
        }
        Self::write_value_line(board, "WIFI NETWORK ", first.ssid.as_bytes());
    }

    fn handle_pairing<B: Board>(&mut self, board: &mut B, fields: &BTreeMap<alloc::string::String, Value>, event: &str) {
        let Some((_, link)) = &self.link else {
            return Self::write_literal(board, "PAIR UNAVAILABLE\n");
        };
        if event == "device.pairs" {
            let line = text!(16, "PAIRS {}\n", link.paired.len());
            board.write(line.as_bytes());
            for paired in &link.paired {
                let mut line = alloc::format!("PAIR {} ", link::encode_key(&paired.key));
                line.push_str(&paired.name);
                Self::write_value_line(board, "", line.as_bytes());
            }
            return;
        }
        let Some(key) = string(fields, "key").and_then(link::decode_key) else {
            return Self::write_literal(board, "PAIR INVALID\n");
        };
        if event == "device.pair" {
            self.cable_key = Some(key);
        }
        let Some((store, link)) = self.link.as_mut() else { return };
        let changed = if event == "device.pair" {
            match link.pair(key, string(fields, "name").unwrap_or("")) {
                Ok(changed) => changed,
                Err(PairError::Full) => return Self::write_literal(board, "PAIR FULL\n"),
            }
        } else {
            link.unpair(&key)
        };
        if changed && store.save(board.flash(), link).is_err() {
            return Self::write_literal(board, "LINK SAVE ERROR\n");
        }
        let label = if event == "device.pair" { "PAIRED " } else { "UNPAIRED " };
        Self::write_value_line(board, label, link::encode_key(&key).as_bytes());
        if event == "device.unpair" {
            let outputs = self.lan.unpaired(&key, board.now_ms());
            self.apply_lan(board, outputs);
        }
    }

    fn handle_wifi<B: Board>(&mut self, board: &mut B, fields: &BTreeMap<alloc::string::String, Value>, event: &str) {
        let Some((store, link)) = self.link.as_mut() else {
            return Self::write_literal(board, "WIFI UNAVAILABLE\n");
        };
        let first = link.wifi.first().cloned();
        if event == "device.wifi.set" {
            // A new network, or a new password for a known one: it goes first and is joined now.
            let ssid = string(fields, "ssid").unwrap_or("");
            let password = string(fields, "password").unwrap_or("");
            if ssid.is_empty() || ssid.len() > link::MAX_SSID_BYTES || password.len() > link::MAX_PASSWORD_BYTES {
                return Self::write_literal(board, "WIFI INVALID\n");
            }
            link.remember_wifi(ssid, password);
        } else if let Some(ssid) = string(fields, "ssid") {
            link.forget_wifi(ssid);
        } else {
            // Without a name, as an App from before several networks sends it: every network goes.
            link.wifi.clear();
        }
        if store.save(board.flash(), link).is_err() {
            return Self::write_literal(board, "LINK SAVE ERROR\n");
        }
        // The box joins again only if the network it should be on changed: forgetting another one leaves it be.
        self.wifi_changed |= event == "device.wifi.set" || link.wifi.first() != first.as_ref();
        self.report_wifi(board);
    }

    /// `device.relay.set {"url": "wss://host"}`. The computer sends it on every link over the cable, so
    /// the record is saved only when the Relay really changes.
    fn handle_relay<B: Board>(&mut self, board: &mut B, fields: &BTreeMap<alloc::string::String, Value>) {
        let Some(url) = string(fields, "url").filter(|url| relay_box::url_host(url).is_some()) else {
            return Self::write_literal(board, "RELAY INVALID\n");
        };
        let url = url.trim_end_matches('/');
        if url != self.relay_url() {
            let Some((store, link)) = self.link.as_mut() else {
                return Self::write_literal(board, "RELAY UNAVAILABLE\n");
            };
            link.relay = (url != relay_box::DEFAULT_URL).then(|| url.into());
            if store.save(board.flash(), link).is_err() {
                return Self::write_literal(board, "LINK SAVE ERROR\n");
            }
            self.relay_changed = true;
        }
        Self::write_value_line(board, "RELAY URL ", self.relay_url().as_bytes());
    }

    /// From the box's menu: forget every paired computer, for a box changing hands. Each pairs
    /// again the next time it is plugged in.
    fn forget_computers<B: Board>(&mut self, board: &mut B) {
        let Some((store, link)) = self.link.as_mut() else { return };
        link.paired.clear();
        if store.save(board.flash(), link).is_err() {
            return Self::write_literal(board, "LINK SAVE ERROR\n");
        }
        Self::write_literal(board, "UNPAIRED ALL\n");
        if let Some(key) = self.lan.linked_key() {
            let outputs = self.lan.unpaired(&key, board.now_ms());
            self.apply_lan(board, outputs);
        }
    }

    /// From the box's menu (#122): a new key from hardware randomness, and nothing that trusted the old one.
    /// Paired computers, the Wi-Fi network and the Relay go; the look, voice, volume and tally stay, being
    /// kept elsewhere. Then the box restarts, so the network and the Relay start again under the new key.
    fn new_identity<B: Board>(&mut self, board: &mut B) {
        let Some(seed) = board.random() else {
            return Self::write_literal(board, "IDENTITY UNAVAILABLE\n");
        };
        let Some((store, link)) = self.link.as_mut() else {
            return Self::write_literal(board, "IDENTITY UNAVAILABLE\n");
        };
        *link = Link::new(seed);
        if store.save(board.flash(), link).is_err() {
            return Self::write_literal(board, "LINK SAVE ERROR\n");
        }
        Self::write_value_line(board, "NEW IDENTITY ", link::encode_key(&link.public_key()).as_bytes());
        board.restart();
    }

    /// `TRANSFER 1`: this firmware takes firmware images over any link (ADR-0016). `FIRMWARE ROLLED BACK`: the last
    /// image sent that way didn't confirm itself, and the bootloader went back to this one; it stays until the next.
    fn announce_updates<B: Board>(board: &mut B) {
        let Some(otadata) = find_partition(board.flash(), "otadata") else { return };
        Self::write_literal(board, "TRANSFER 1\n");
        if ota::rolled_back(board.flash(), otadata).unwrap_or(false) {
            Self::write_literal(board, "FIRMWARE ROLLED BACK\n");
        }
    }

    /// `BRIEFS 1`: this firmware plays spoken briefs (docs/briefs.md).
    fn announce_briefs<B: Board>(board: &mut B) {
        Self::write_literal(board, "BRIEFS 1\n");
    }

    /// `xfer.ready` or `xfer.ack` with the offset to send from, `xfer.done`, or `xfer.error` with its code; JSON lines,
    /// since the computer's window is driven by them.
    fn transfer_reply<B: Board>(board: &mut B, event: &str, offset: Option<u32>) {
        let line = match offset {
            Some(offset) => text!(80, "{{\"version\":1,\"event\":\"{}\",\"offset\":{}}}\n", event, offset),
            None => text!(80, "{{\"version\":1,\"event\":\"{}\"}}\n", event),
        };
        board.write(line.as_bytes());
    }

    fn transfer_error<B: Board>(board: &mut B, failure: transfer::Error) {
        let line = text!(80, "{{\"version\":1,\"event\":\"xfer.error\",\"code\":\"{}\"}}\n", failure.code());
        board.write(line.as_bytes());
    }

    /// `xfer.*`: a firmware image or a Character pack over any link, in chunks, resumable (ADR-0016, [`crate::transfer`]).
    fn handle_transfer<B: Board>(&mut self, board: &mut B, fields: &BTreeMap<alloc::string::String, Value>, event: &str) {
        if self.restore.is_some() {
            return Self::transfer_error(board, transfer::Error::Sequence);
        }
        self.transfer_heard = board.now_ms();
        match event {
            "xfer.begin" => {
                let kind = string(fields, "kind").and_then(transfer::Kind::parse);
                let sha256 = string(fields, "sha256").and_then(decode_hex::<32>);
                let (Some(size), Some(sha256)) = (number(fields, "size"), sha256) else {
                    return Self::transfer_error(board, transfer::Error::BadMessage);
                };
                let Some(kind) = kind else {
                    return Self::transfer_error(board, transfer::Error::Unsupported);
                };
                match self.transfer.begin(board.flash(), kind, size as u32, sha256) {
                    Ok(Some(offset)) => Self::transfer_reply(board, "xfer.ready", Some(offset)),
                    // Erasing first; poll answers once it is done.
                    Ok(None) => {
                        if kind == transfer::Kind::Character && self.pack_set_aside.is_none() {
                            board.stop_audio();
                            self.voices.set_aside();
                            self.pack_set_aside = Some(board.now_ms());
                            self.load_look(board);
                        }
                    }
                    Err(failure) => Self::transfer_error(board, failure),
                }
            }
            "xfer.chunk" => {
                let (Some(offset), Some(crc), Some(data)) = (number(fields, "offset"), number(fields, "crc"), string(fields, "data")) else {
                    self.transfer.cancel();
                    Self::transfer_error(board, transfer::Error::BadMessage);
                    return self.after_transfer(board);
                };
                let mut bytes = alloc::vec![0u8; transfer::CHUNK_BYTES + 3];
                // Base64 the UART bridge damaged decodes to nothing, and the chunk is asked for again.
                let length = crate::voice_pack::decode_base64(data.as_bytes(), &mut bytes).unwrap_or(0);
                match self.transfer.chunk(board.flash(), offset as u32, &bytes[..length], crc as u32) {
                    // The computer's round goes back with the answer: it tells answers to chunks sent again apart.
                    Ok(next) => match number(fields, "round") {
                        Some(round) => {
                            let line = text!(96, "{{\"version\":1,\"event\":\"xfer.ack\",\"offset\":{},\"round\":{}}}\n", next, round as u64);
                            board.write(line.as_bytes());
                        }
                        None => Self::transfer_reply(board, "xfer.ack", Some(next)),
                    },
                    Err(failure) => Self::transfer_error(board, failure),
                }
            }
            "xfer.end" => match self.transfer.end(board.flash()) {
                Ok(transfer::Kind::Firmware) => {
                    Self::transfer_reply(board, "xfer.done", None);
                    // The new image boots once and confirms itself, or the bootloader goes back (ADR-0013).
                    board.restart();
                }
                Ok(transfer::Kind::Character) => {
                    self.after_transfer(board);
                    let id = alloc::string::String::from(self.voices.current_id());
                    let quoted = serde_json::to_string(&id).unwrap_or_default();
                    Self::write_value_line(board, "", alloc::format!(r#"{{"version":1,"event":"xfer.done","voice":{quoted}}}"#).as_bytes());
                    self.pack_in(board);
                }
                Err(failure) => Self::transfer_error(board, failure),
            },
            "xfer.cancel" => {
                self.transfer.cancel();
                Self::transfer_error(board, transfer::Error::Cancelled);
            }
            _ => Self::transfer_error(board, transfer::Error::BadMessage),
        }
        self.after_transfer(board);
        self.show_overlay(board);
    }

    /// A new pack is in voices: say which, and let it say it is in, as after voice.end.
    fn pack_in<B: Board>(&mut self, board: &mut B) {
        let id = alloc::string::String::from(self.voices.current_id());
        Self::write_value_line(board, "VOICES ", id.as_bytes());
        self.announce(board, Occasion::Done);
    }

    /// `device.edition`: the company Character's card for the App (ADR-0026). Over the cable it goes at once; over the
    /// network or the Relay a line at a time, as a screenshot does.
    fn edition_card<B: Board>(&mut self, board: &mut B) {
        let Some(edition) = self.edition else { return };
        let mut lines = alloc::vec![
            alloc::format!("CARD BEGIN {}", edition.id()),
            alloc::format!("CARD NAME {}", edition.name()),
            alloc::format!("CARD SUMMARY {}", edition.summary()),
        ];
        if let Some((offset, length)) = self.edition_voices.as_ref().and_then(|voices| voices.look()) {
            let mut look = alloc::vec![0u8; (length as usize).div_ceil(4) * 4];
            if board.flash().read(offset, &mut look).is_ok() {
                look.truncate(length as usize);
                lines.extend(look.chunks(CARD_LOOK_BYTES).map(|piece| alloc::format!("CARD LOOK {}", mic::encode_base64(piece))));
            }
        }
        lines.push(alloc::string::String::from("CARD END"));
        if self.remote {
            self.card = Some((lines.into_iter(), board.now_ms()));
        } else {
            for mut line in lines {
                line.push('\n');
                board.write(line.as_bytes());
            }
        }
    }

    fn send_card<B: Board>(&mut self, board: &mut B, now: u32) {
        let Some((lines, due)) = &mut self.card else { return };
        if (now.wrapping_sub(*due) as i32) < 0 || !board.peer_can_take(CARD_LINE_BYTES) {
            return;
        }
        match lines.next() {
            Some(mut line) => {
                line.push('\n');
                board.write(line.as_bytes());
                *due = now.wrapping_add(SNAPSHOT_LINE_MS);
            }
            None => self.card = None,
        }
    }

    /// `device.edition.restore`: the company Character's pack goes back into voices, copied by the box itself from the
    /// edition partition, with the same steps and checks as a Character pack that comes over the link
    /// ([`crate::transfer`]): a restore cut short leaves the built-in voice, and the next one starts again.
    fn start_restore<B: Board>(&mut self, board: &mut B) {
        let Some(pack) = self.edition.map(|edition| edition.pack()) else { return };
        if self.transfer.active() || self.pending_voice_begin.is_some() || self.voices.writing() {
            return Self::write_literal(board, "ERROR busy\n");
        }
        let Some(sha256) = Self::sha256_of(board.flash(), pack) else {
            return self.restore_failed(board, transfer::Error::Flash);
        };
        match self.transfer.begin(board.flash(), transfer::Kind::Character, pack.size, sha256) {
            Ok(next) => {
                Self::write_literal(board, "EDITION RESTORE 0\n");
                self.restore = Some((next, 0));
                self.transfer_heard = board.now_ms();
                if self.pack_set_aside.is_none() {
                    board.stop_audio();
                    self.voices.set_aside();
                    self.pack_set_aside = Some(board.now_ms());
                    self.load_look(board);
                }
            }
            Err(failure) => self.restore_failed(board, failure),
        }
    }

    fn sha256_of(flash: &mut dyn Flash, region: Region) -> Option<[u8; 32]> {
        use sha2::Digest;
        let mut hasher = sha2::Sha256::new();
        let mut block = [0u8; 1024];
        let mut offset = 0;
        while offset < region.size {
            let length = (region.size - offset).min(block.len() as u32);
            flash.read(region.offset + offset, &mut block[..(length as usize).div_ceil(4) * 4]).ok()?;
            hasher.update(&block[..length as usize]);
            offset += length;
        }
        Some(hasher.finalize().into())
    }

    /// One chunk of a restore per main-loop pass, so the box keeps answering; then the same end as a pack transfer.
    fn restore_step<B: Board>(&mut self, board: &mut B) {
        let (Some((Some(offset), reported)), Some(pack)) = (self.restore, self.edition.map(|edition| edition.pack())) else {
            return;
        };
        self.transfer_heard = board.now_ms();
        if offset < pack.size {
            let mut chunk = alloc::vec![0u8; transfer::CHUNK_BYTES];
            let length = (pack.size - offset).min(transfer::CHUNK_BYTES as u32) as usize;
            let next = board
                .flash()
                .read(pack.offset + offset, &mut chunk[..length.div_ceil(4) * 4])
                .map_err(|_| transfer::Error::Flash)
                .and_then(|()| self.transfer.chunk(board.flash(), offset, &chunk[..length], crc32(0, &chunk[..length])));
            match next {
                Ok(next) => {
                    let percent = (u64::from(next) * 100 / u64::from(pack.size)) as u8 / 10 * 10;
                    if percent > reported && percent < 100 {
                        Self::write_value_line(board, "EDITION RESTORE ", text!(4, "{}", percent).as_bytes());
                    }
                    self.restore = Some((Some(next), percent.max(reported)));
                }
                Err(failure) => self.restore_failed(board, failure),
            }
            return;
        }
        match self.transfer.end(board.flash()) {
            Ok(_) => {
                self.restore = None;
                self.after_transfer(board);
                Self::write_literal(board, "EDITION RESTORE 100\n");
                self.pack_in(board);
            }
            Err(failure) => self.restore_failed(board, failure),
        }
        self.show_overlay(board);
    }

    fn restore_failed<B: Board>(&mut self, board: &mut B, failure: transfer::Error) {
        self.restore = None;
        self.transfer.cancel();
        Self::write_value_line(board, "EDITION RESTORE FAILED ", failure.code().as_bytes());
        self.after_transfer(board);
    }

    /// A pack transfer that set the current pack aside has ended, however: load what the partition holds now (the new
    /// pack, or nothing after a failure partway, and then the built-in voice).
    fn after_transfer<B: Board>(&mut self, board: &mut B) {
        if self.pack_set_aside.is_none() || self.transfer.active() {
            return;
        }
        self.pack_set_aside = None;
        self.voices.reload(board.flash());
        self.load_look(board);
    }

    /// Draws the boot logo into the frame and presents it; false, with nothing presented, if it isn't a whole logo.
    fn draw_logo<B: Board>(board: &mut B, logo: Region) -> bool {
        let mut header = [0u8; 8];
        let Some((mut decoder, runs)) = board
            .flash()
            .read(logo.offset, &mut header)
            .ok()
            .and_then(|()| edition::LogoDecoder::new(&header))
            .zip(edition::logo_runs(logo))
        else {
            return false;
        };
        let mut block = [0u8; 1024];
        let mut offset = 0;
        while offset < runs.size {
            let length = (runs.size - offset).min(block.len() as u32) as usize;
            if board.flash().read(runs.offset + offset, &mut block[..length]).is_err() || !decoder.feed(&block[..length], board.frame()) {
                return false;
            }
            offset += length as u32;
        }
        decoder.done(board.frame()) && board.present().is_ok()
    }

    /// `EDITION <id>` on a box of a company edition, nothing on an ordinary box.
    fn announce_edition<B: Board>(&self, board: &mut B) {
        if let Some(edition) = &self.edition {
            Self::write_value_line(board, "EDITION ", edition.id().as_bytes());
        }
    }

    /// Reports the device's whole static state: firmware build and version, its key, mode, voice and volume.
    fn announce_state<B: Board>(&self, board: &mut B) {
        Self::write_value_line(board, "DISPLAY READY BUILD ", &self.build);
        Self::write_value_line(board, "FIRMWARE VERSION ", self.version.as_bytes());
        Self::announce_updates(board);
        Self::announce_briefs(board);
        self.announce_key(board);
        Self::write_value_line(board, "MODE ", self.display.mode().name().as_bytes());
        Self::write_value_line(board, "VOICES ", self.voices.current_id().as_bytes());
        self.announce_edition(board);
        self.announce_volume(board);
        self.announce_screens(board);
        self.announce_decoration(board);
        self.announce_touch(board);
    }

    fn touch_chip(&self) -> &'static str {
        self.touch.as_ref().map_or("NONE", |(chip, _, _)| chip)
    }

    fn announce_touch<B: Board>(&self, board: &mut B) {
        Self::write_value_line(board, "TOUCH ", self.touch_chip().as_bytes());
    }

    /// Voice pack write acknowledgements are all JSON lines: the Mac does stop-and-wait flow control by sequence number, which diagnostic lines can't support.
    fn voice_reply<B: Board>(board: &mut B, event: &str, seq: i64, detail: &str) {
        let line = match event {
            "voice.written" => text!(160, "{{\"version\":1,\"event\":\"voice.written\",\"voice\":\"{}\"}}\n", detail),
            "voice.error" => text!(160, "{{\"version\":1,\"event\":\"voice.error\",\"seq\":{},\"message\":\"{}\"}}\n", seq, detail),
            _ => text!(160, "{{\"version\":1,\"event\":\"{}\",\"seq\":{}}}\n", event, seq),
        };
        board.write(line.as_bytes());
    }

    fn handle_voice_event<B: Board>(&mut self, board: &mut B, fields: &BTreeMap<alloc::string::String, Value>, event: &str) {
        match event {
            "voice.begin" => {
                let Some(size) = number(fields, "size") else {
                    Self::voice_reply(board, "voice.error", -1, VoiceError::InvalidArg.name());
                    return;
                };
                // A missing partition or a wrong size is an immediate error, without interrupting the line being played.
                if let Err(error) = self.voices.check_begin(size as u32) {
                    Self::voice_reply(board, "voice.error", -1, error.name());
                    return;
                }
                // The line being played may be reading this very partition: stop playback and let DMA
                // flush to silence first, then erase. Erasing takes several seconds with the main loop
                // stalled, and DMA replays whatever is in its buffer over and over, so it must be
                // silence first. The wait continues in poll.
                board.stop_audio();
                self.stop_reply(board);
                self.stop_brief(board);
                self.pending_voice_begin = Some((size as u32, board.now_ms()));
                self.continue_voice_begin(board);
            }
            "voice.chunk" => {
                let seq = number(fields, "seq");
                let data = string(fields, "data");
                let crc = number(fields, "crc");
                let (Some(seq), Some(data), Some(crc)) = (seq, data, crc) else {
                    Self::voice_reply(board, "voice.error", -1, "invalid chunk");
                    self.voices.abort(board.flash());
                    return;
                };
                match self.voices.chunk(board.flash(), seq as u32, data.as_bytes(), crc as u32) {
                    Ok(()) => Self::voice_reply(board, "voice.ack", seq as i64, ""),
                    Err(error) => {
                        Self::voice_reply(board, "voice.error", seq as i32 as i64, error.name());
                        self.voices.abort(board.flash());
                    }
                }
            }
            "voice.end" => {
                if let Err(error) = self.voices.end(board.flash()) {
                    Self::voice_reply(board, "voice.error", -1, error.name());
                    self.voices.abort(board.flash());
                    return;
                }
                let id = alloc::string::String::from(self.voices.current_id());
                Self::voice_reply(board, "voice.written", -1, &id);
                self.load_look(board);
                Self::write_value_line(board, "VOICES ", id.as_bytes());
                // Say a line in the new voice when done: over the bridge a write takes several minutes,
                // and the user may not be watching the app for the preview button; the box speaking up
                // is the most direct "done" (on 2026-09-22 a colleague finished a write and thought
                // there was no sound).
                self.announce(board, Occasion::Done);
            }
            _ => Self::voice_reply(board, "voice.error", -1, "unknown voice event"),
        }
    }

    /// Reads the current Character's look into memory and hands it to the display; no look, or one
    /// that doesn't parse, means the robot. A change is reported as `LOOK <id>` or `LOOK ROBOT`; the
    /// robot at boot is the default and says nothing.
    fn load_look<B: Board>(&mut self, board: &mut B) {
        let look = self.voices.look().and_then(|(offset, length)| {
            let mut bytes = alloc::vec![0u8; length as usize];
            board.flash().read(offset, &mut bytes).ok()?;
            Look::parse(&bytes)
        });
        let label = if look.is_some() { self.voices.current_id() } else { "ROBOT" };
        if label != self.reported_look {
            self.reported_look = alloc::string::String::from(label);
            let line = self.reported_look.clone();
            Self::write_value_line(board, "LOOK ", line.as_bytes());
        }
        let now = board.now_ms();
        self.display.set_look(board, &scene!(self, now), look);
    }

    /// The second half of voice.begin: once playback has stopped (or we've waited long enough), erase the partition and reply voice.ready.
    fn continue_voice_begin<B: Board>(&mut self, board: &mut B) {
        let Some((size, since)) = self.pending_voice_begin else {
            return;
        };
        if board.audio_busy() && (board.now_ms().wrapping_sub(since) as i32) < AUDIO_DRAIN_MS as i32 {
            return;
        }
        self.pending_voice_begin = None;
        match self.voices.begin(board.flash(), size) {
            Ok(()) => Self::voice_reply(board, "voice.ready", -1, ""),
            Err(error) => Self::voice_reply(board, "voice.error", -1, error.name()),
        }
        // The look lived in the partition just erased: the robot stands in until the new pack is in.
        self.load_look(board);
    }
}
