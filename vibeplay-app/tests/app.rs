//! The app with QingOS's test doubles: connections in, lines, mDNS, data and the screen out. `VIBEPLAY_SHOTS=<folder>
//! cargo test --test app shots` also saves every screen, in both sets of screens, as 640 × 480 PNGs.

mod common;

use common::*;
use qapp::full::key;
use qapp::host;
use qapp::host::test::{conn_closed, mdns};
use serde_json::{Value, json};
use vibeplay_app::app::App;
use vibeplay_core::firmware::display::{Mode, Screens};
use vibeplay_core::frame::{BIG_HEIGHT, BIG_WIDTH};

#[test]
fn a_new_vibeplay_makes_its_key_and_answers_mdns() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let app = fresh();
    let saved = host::data_read("identity").expect("the key is kept");
    assert_eq!(saved.len(), 32);
    let (instance, txt) = mdns().unwrap();
    let key = app.server.identity().key();
    assert_eq!(instance, format!("VibePlay {}", &key[..8]));
    assert_eq!(txt, vec![("key".into(), key.clone()), ("name".into(), instance.clone())], "nothing says whether it has paired");
    assert_eq!(app.server.code(), None, "no code until the person asks for one");
    assert_eq!(App::new().server.identity().key(), key, "the same key the next time");
}

#[test]
fn pairing_keeps_the_computer() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let app = paired_app();
    assert_eq!(app.server.code(), None);
    let saved: Value = serde_json::from_slice(&host::data_read("computers").unwrap()).unwrap();
    assert_eq!(saved[0]["name"], "Desk Mac");
    assert_eq!(mdns().unwrap().1.len(), 2, "mDNS stays the same");
    assert_eq!(App::new().server.computers().len(), 1, "kept for the next time");
}

#[test]
fn a_computer_pairs_only_while_the_pairing_screen_is_up() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let mut app = fresh();
    steps(&mut app, 60);
    assert_eq!(Computer::pair(&mut app, 1, "123456")["reason"], "closed", "a new VibePlay on its own refuses");
    assert_eq!(app.server.code(), None, "and makes no code for it");
    press(&mut app, key::A);
    let code = app.server.code().expect("A brings up the pairing screen").to_owned();
    press(&mut app, key::B);
    assert_eq!(app.server.code(), None, "B leaves it");
    assert_eq!(Computer::pair(&mut app, 2, &code)["reason"], "closed", "its code went with it");
    press(&mut app, key::A);
    press(&mut app, key::X);
    assert!(app.menu.is_some() && app.server.code().is_none(), "the menu over it ends it too");
    press(&mut app, key::A);
    let code = app.server.code().expect("PAIR in the menu brings it up").to_owned();
    assert_eq!(Computer::pair(&mut app, 3, &code)["event"], "vibeplay.paired");
    assert_eq!(app.server.code(), None, "then the screen goes back");
}

#[test]
fn off_the_screen_the_pairing_screen_goes_away() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let mut app = fresh();
    press(&mut app, key::A);
    steps(&mut app, 600);
    assert!(app.server.code().is_some(), "in front it stays");
    app.front(false);
    assert_eq!(app.server.code(), None, "behind another app, or with the lid shut, the code is gone");
    press(&mut app, key::A);
    assert_eq!(app.server.code(), None, "and no key brings it back until the app is in front again");
    app.front(true);
    press(&mut app, key::A);
    assert!(app.server.code().is_some());
    qapp::full::native::set_front(false);
    let mut app = fresh();
    press(&mut app, key::A);
    qapp::full::native::set_front(true);
    assert_eq!(app.server.code(), None, "started behind: QingOS says so at once");
}

#[test]
fn a_paired_computer_links_with_the_pairing_screen_down_or_up() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let mut app = paired_app();
    assert_eq!(app.server.code(), None);
    let mut computer = Computer::link(&mut app, 2);
    computer.send(&mut app, 2, working());
    assert!(app.link_alive());
    app.conn_close(2);
    press(&mut app, key::X);
    press(&mut app, key::A);
    assert!(app.server.code().is_some());
    Computer::link(&mut app, 3);
    assert_eq!(app.server.linked(), Some("Desk Mac"));
}

#[test]
fn a_sends_k2_and_a_picked_card_sends_focus() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let mut app = paired_app();
    let mut computer = Computer::link(&mut app, 2);
    computer.send(&mut app, 2, working());
    press(&mut app, key::A);
    assert_eq!(computer.open(&sent()[0]), json!({"version":1,"event":"button","button":"K2","action":"press"}));
    press(&mut app, key::DOWN);
    press(&mut app, key::DOWN);
    assert_eq!(app.buddy.picked().as_deref(), Some("t2"));
    press(&mut app, key::A);
    assert_eq!(computer.open(&sent()[0]), json!({"version":1,"event":"focus","task":"t2"}));
    assert_eq!(app.buddy.picked(), None);
}

#[test]
fn fifteen_seconds_without_a_line_is_no_link() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let mut app = paired_app();
    let mut computer = Computer::link(&mut app, 2);
    computer.send(&mut app, 2, working());
    assert!(app.link_alive());
    for _ in 0..(14 * 60) {
        app.step(0);
    }
    assert!(app.link_alive());
    for _ in 0..(60 + 1) {
        app.step(0);
    }
    assert!(!app.link_alive());
    assert_eq!(conn_closed(), vec![2], "the computer is gone, so its connection is closed");
}

#[test]
fn the_menu_picks_the_screens_mutes_and_forgets_computers_after_asking() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let mut app = paired_app();
    assert_eq!(app.buddy.screens(), Screens::Robot, "the robot's, as on the box");
    press(&mut app, key::X);
    press(&mut app, key::DOWN);
    press(&mut app, key::DOWN);
    press(&mut app, key::A);
    assert_eq!(app.buddy.screens(), Screens::Korekore);
    press(&mut app, key::DOWN);
    press(&mut app, key::A);
    assert!(app.muted);
    assert_eq!(serde_json::from_slice::<Value>(&host::data_read("settings").unwrap()).unwrap(), json!({"muted": true, "screens": "korekore"}));
    assert_eq!(App::new().buddy.screens(), Screens::Korekore, "kept for the next time");
    press(&mut app, key::UP);
    press(&mut app, key::UP);
    press(&mut app, key::A);
    assert!(app.menu.unwrap().confirm, "it asks first");
    press(&mut app, key::B);
    assert!(!app.menu.unwrap().confirm);
    press(&mut app, key::A);
    press(&mut app, key::A);
    assert!(app.server.computers().is_empty() && app.server.code().is_none() && app.menu.is_none());
}

#[test]
fn start_runs_the_pomodoro_and_select_switches_screens() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let mut app = paired_app();
    let mut computer = Computer::link(&mut app, 2);
    computer.send(&mut app, 2, working());
    press(&mut app, key::SELECT);
    assert_eq!(app.buddy.mode(), Mode::Pomodoro);
    press(&mut app, key::SELECT);
    assert_eq!(app.buddy.mode(), Mode::Duty);
    press(&mut app, key::START);
    assert_eq!(app.buddy.mode(), Mode::Pomodoro, "a phase that starts shows the Pomodoro");
    for _ in 0..50 {
        app.step(key::START);
    }
    app.step(0);
    assert!(app.buddy.pomodoro(app.now() as u32).is_idle(), "held, it gives up");
}

#[test]
fn a_frame_goes_to_qingos_only_when_it_changed() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let mut app = paired_app();
    let mut computer = Computer::link(&mut app, 2);
    computer.send(&mut app, 2, json!({"version":1,"event":"task.start","tasks":[{"id":"a","title":"One","status":"working"}]}));
    app.step(0);
    assert_eq!(app.picture().map(<[u8]>::len), Some(BIG_WIDTH * BIG_HEIGHT * 2));
    assert_eq!(app.picture(), None, "nothing changed");
    computer.send(&mut app, 2, json!({"version":1,"event":"agent.idle","tasks":[]}));
    assert!(app.picture().is_some());
}

fn steps(app: &mut App, frames: u32) {
    for _ in 0..frames {
        app.step(0);
    }
}

/// Every screen, in both sets of screens. Drawn always, so a screen that panics fails the test; saved only with
/// `VIBEPLAY_SHOTS`.
#[test]
fn shots() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let folder = std::env::var_os("VIBEPLAY_SHOTS").map(std::path::PathBuf::from);
    if let Some(folder) = &folder {
        std::fs::create_dir_all(folder).unwrap();
    }
    for (screens, suffix) in [(Screens::Robot, "robot"), (Screens::Korekore, "korekore")] {
        let shoot = |app: &mut App, name: &str| {
            let big = app.shot().to_vec();
            if let Some(folder) = &folder {
                save_png(&big, &folder.join(format!("{name}-{suffix}.png")));
            }
        };
        let set = |app: &mut App| {
            let now = app.now() as u32;
            app.buddy.set_screens(screens, now);
        };
        let mut app = fresh();
        set(&mut app);
        steps(&mut app, 20);
        shoot(&mut app, "01-not-paired");
        press(&mut app, key::A);
        steps(&mut app, 20);
        shoot(&mut app, "01-pairing");
        let mut app = paired_app();
        set(&mut app);
        steps(&mut app, 40);
        shoot(&mut app, "02-looking");
        let mut computer = Computer::link(&mut app, 2);
        computer.send(&mut app, 2, working());
        steps(&mut app, 20);
        shoot(&mut app, "03-duty-working");
        press(&mut app, key::DOWN);
        press(&mut app, key::DOWN);
        shoot(&mut app, "04-duty-picked");
        press(&mut app, key::B);
        let mut waiting = working();
        waiting["event"] = json!("agent.input_required");
        waiting["title"] = json!("CX:Fix voice reply playback");
        waiting["tasks"][1]["status"] = json!("input_required");
        computer.send(&mut app, 2, waiting);
        shoot(&mut app, "05-needs-input");
        computer.send(&mut app, 2, json!({"version":1,"event":"task.done","title":"CC:Release notes","tasks":[{"id":"t9","agent":"claude-code","title":"CC:Release notes","status":"done","project":"website","elapsed_s":1500}],"stats":["8 DONE","3 ASKS","4H 20M BUSY"]}));
        shoot(&mut app, "06-done");
        computer.send(&mut app, 2, json!({"version":1,"event":"task.error","title":"CI:App tests","tasks":[{"id":"t3","agent":"github-actions","title":"CI:App tests","status":"failed","project":"vibebuddy","elapsed_s":200}],"stats":["8 DONE","3 ASKS","4H 20M BUSY"]}));
        shoot(&mut app, "07-failed");
        computer.send(&mut app, 2, json!({"version":1,"event":"agent.idle","tasks":[],"stats":["8 DONE","3 ASKS","4H 40M BUSY"]}));
        shoot(&mut app, "08-duty-ready");
        computer.send(&mut app, 2, working());
        steps(&mut app, 16 * 60);
        shoot(&mut app, "09-no-link");
        let mut app = paired_app();
        set(&mut app);
        let mut computer = Computer::link(&mut app, 2);
        computer.send(&mut app, 2, working());
        press(&mut app, key::START);
        for second in 0..83 {
            if second % 5 == 0 {
                computer.send(&mut app, 2, json!({"version":1,"event":"device.heartbeat"}));
            }
            steps(&mut app, 60);
        }
        shoot(&mut app, "10-pomodoro");
        press(&mut app, key::X);
        shoot(&mut app, "11-menu");
        press(&mut app, key::DOWN);
        press(&mut app, key::A);
        shoot(&mut app, "12-menu-forget");
        press(&mut app, key::B);
        press(&mut app, key::B);
        press(&mut app, key::X);
        press(&mut app, key::A);
        shoot(&mut app, "13-pair-another");
    }
}
